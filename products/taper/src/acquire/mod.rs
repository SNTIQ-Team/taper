mod bavaria;
mod catalogue;
mod citizen;
mod http;
mod immigration;
mod jobcenter;
mod justice;
mod local;
mod pvog;
mod refresh;
mod spreadsheet;
mod wohngeld;
mod districts;
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use http::Http;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(about = "Collect or replay a dated Taper source snapshot")]
struct Args {
    /// A new directory for the completed snapshot. Existing snapshots are never overwritten.
    #[arg(long)]
    output: PathBuf,
    /// Raw responses for this observation. Reusing the directory replays recorded requests.
    #[arg(long)]
    archive: PathBuf,
    #[arg(long)]
    offline: bool,
    #[arg(long, default_value_t = 350)]
    delay_ms: u64,
    #[command(subcommand)]
    source: Source,
}
#[derive(Subcommand)]
enum Source {
    Xrepository,
    Pvog {
        #[arg(long, value_delimiter = ',')]
        place: Vec<String>,
        #[arg(long)]
        openplz: Option<PathBuf>,
        #[arg(long)]
        land: Option<String>,
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
    },
    Bayernportal {
        #[arg(long, value_delimiter = ',')]
        root_id: Vec<String>,
        #[arg(long)]
        limit_roots: Option<usize>,
    },
    Justiz {
        #[arg(long, value_delimiter = ',')]
        postal_code: Vec<String>,
        #[arg(long)]
        openplz: Option<PathBuf>,
        #[arg(long, value_delimiter = ',')]
        matters: Vec<String>,
    },
    Openplz {
        #[arg(long)]
        land: Option<String>,
    },
    Ba {
        #[arg(long)]
        workbooks: Option<PathBuf>,
    },
    Destatis {
        #[arg(long)]
        workbooks: Option<PathBuf>,
    },
    /// Address and mail of every administration (Destatis, Anschriftenverzeichnis)
    DestatisAddresses {
        #[arg(long)]
        workbooks: Option<PathBuf>,
    },
    /// Address -> Bezirk for Berlin and Hamburg (official address datasets)
    Districts,
    /// Domestic identity-card offices for old embassy hits, or an explicit set of AGS.
    PvogIdentity {
        #[arg(long)]
        register: PathBuf,
        #[arg(long)]
        land: Option<String>,
        #[arg(long, value_delimiter = ',')]
        place: Vec<String>,
    },
    /// The Ausländerbehörde for every municipality of a built register (BAMF-NAvI)
    BamfNavi {
        #[arg(long)]
        register: PathBuf,
        #[arg(long)]
        land: Option<String>,
    },
    /// Address and contacts of all Jobcenter (BA, Trägernummernverzeichnis SGB II)
    BaDirectory,
    /// Every PVOG unit a built register has from before a day, read again
    PvogContacts {
        #[arg(long)]
        register: PathBuf,
        #[arg(long)]
        before: String,
    },
    /// Whether the PVOG still names the offices of a built register for their task, and who has it where not
    PvogRelations {
        #[arg(long)]
        register: PathBuf,
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
    },
    /// Offices of the kinds with a known service where a built register has none
    PvogLocal {
        #[arg(long)]
        register: PathBuf,
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
        #[arg(long)]
        land: Option<String>,
        #[arg(long, value_delimiter = ',')]
        place: Vec<String>,
    },
    /// Wohngeld offices (PVOG exact LeiKa 99107023037000) for every Gemeinde of a built register
    PvogWohngeld {
        #[arg(long)]
        register: PathBuf,
        #[arg(long)]
        land: Option<String>,
        #[arg(long, value_delimiter = ',')]
        place: Vec<String>,
    },
}
pub(super) fn read_rows(dir: &Path, name: &str) -> Result<Vec<Value>> {
    BufReader::new(fs::File::open(dir.join(format!("{name}.jsonl")))?)
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect()
}
struct Rows {
    file: BufWriter<fs::File>,
    count: usize,
}
impl Rows {
    fn new(dir: &Path, name: &str) -> Result<Self> {
        Ok(Self {
            file: BufWriter::new(fs::File::create_new(dir.join(format!("{name}.jsonl")))?),
            count: 0,
        })
    }
    fn push(&mut self, value: &Value) -> Result<()> {
        serde_json::to_writer(&mut self.file, value)?;
        self.file.write_all(b"\n")?;
        self.count += 1;
        Ok(())
    }
    fn finish(mut self) -> Result<usize> {
        self.file.flush()?;
        Ok(self.count)
    }
}
pub(super) fn write_rows(
    out: &Path,
    name: &str,
    rows: impl IntoIterator<Item = Value>,
) -> Result<usize> {
    let mut file = Rows::new(out, name)?;
    for row in rows {
        file.push(&row)?;
    }
    file.finish()
}
pub fn run() -> Result<()> {
    let a = Args::parse();
    ensure!(!a.output.exists(), "the output snapshot already exists");
    let parent = a
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let out = staging.path();
    let mut http = Http::new(a.archive, a.offline, a.delay_ms, out)?;
    let (source, summary) = match a.source {
        Source::Justiz {
            postal_code,
            openplz,
            matters,
        } => (
            "justiz",
            justice::collect(&mut http, out, &postal_code, openplz.as_deref(), &matters)?,
        ),
        Source::Bayernportal {
            root_id,
            limit_roots,
        } => (
            "bayernportal",
            bavaria::collect(&mut http, out, &root_id, limit_roots)?,
        ),
        Source::Pvog {
            place,
            openplz,
            land,
            kinds,
        } => (
            "pvog",
            pvog::collect(
                &mut http,
                out,
                &place,
                openplz.as_deref(),
                land.as_deref(),
                &kinds,
            )?,
        ),
        Source::Xrepository => ("xrepository", catalogue::xrepository(&mut http, out)?),
        Source::Openplz { land } => (
            "openplz",
            catalogue::openplz(&mut http, out, land.as_deref())?,
        ),
        Source::Ba { workbooks } => ("ba", spreadsheet::ba(&mut http, out, workbooks.as_deref())?),
        Source::Destatis { workbooks } => (
            "destatis",
            spreadsheet::destatis(&mut http, out, workbooks.as_deref())?,
        ),
        Source::DestatisAddresses { workbooks } => (
            "destatis-addresses",
            spreadsheet::addresses(&mut http, out, workbooks.as_deref())?,
        ),
        Source::Districts => ("districts", districts::collect(&mut http, out)?),
        Source::PvogIdentity { register, land, place } => {
            ensure!(a.offline || a.delay_ms >= 800, "Use --delay-ms 800 or higher for PVOG identity lookups");
            ("pvog-identity", citizen::collect(&mut http, out, &register, land.as_deref(), &place)?)
        }
        Source::BamfNavi { register, land } => ("bamf-navi", immigration::collect(&mut http, out, &register, land.as_deref())?),
        Source::BaDirectory => ("ba-directory", jobcenter::collect(&mut http, out)?),
        Source::PvogContacts { register, before } => ("pvog-contacts", refresh::contacts(&mut http, out, &register, &before)?),
        Source::PvogRelations { register, kinds } => ("pvog-relations", refresh::relations(&mut http, out, &register, &kinds)?),
        Source::PvogLocal { register, kinds, land, place } => (
            "pvog-local",
            local::collect(&mut http, out, &register, &kinds, land.as_deref(), &place)?,
        ),
        Source::PvogWohngeld { register, land, place } => (
            "pvog-wohngeld",
            wohngeld::collect(&mut http, out, &register, land.as_deref(), &place)?,
        ),
    };
    let requests = http.finish()?;
    let mut files = serde_json::Map::new();
    for f in fs::read_dir(out)? {
        let f = f?;
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut fs::File::open(f.path())?, &mut hash)?;
        files.insert(
            f.file_name().to_string_lossy().into_owned(),
            json!({"bytes":size,"sha256":format!("{:x}",hash.finalize())}),
        );
    }
    let receipt = json!({"source":source,"generated_at":chrono::Utc::now().to_rfc3339(),"requests":requests,"summary":summary,"files":files,"offline_replay":a.offline});
    fs::write(
        out.join("source-receipt.json"),
        serde_json::to_vec_pretty(&receipt)?,
    )?;
    fs::rename(out, &a.output).context("could not install the completed snapshot")?;
    println!("{}", serde_json::to_string_pretty(&receipt)?);
    Ok(())
}
