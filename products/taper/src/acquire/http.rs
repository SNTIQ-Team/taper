use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use url::Url;

pub struct Http {
    agent: ureq::Agent,
    archive: PathBuf,
    offline: bool,
    pause: Duration,
    previous: Option<Instant>,
    records: super::Rows,
}

pub struct Body {
    pub data: Vec<u8>,
    pub status: u16,
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn persist(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(fs::read(path)? == data, "conflicting archive object");
            Ok(())
        }
        Err(e) => Err(e.error.into()),
    }
}

impl Http {
    pub fn new(archive: PathBuf, offline: bool, delay_ms: u64, out: &Path) -> Result<Self> {
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(90)))
                .build()
                .into(),
            archive,
            offline,
            pause: Duration::from_millis(delay_ms),
            previous: None,
            records: super::Rows::new(out, "http-requests")?,
        })
    }
    pub fn finish(self) -> Result<usize> {
        self.records.finish()
    }
    pub fn get(&mut self, url: &str, params: &[(&str, &str)]) -> Result<Body> {
        let mut url = Url::parse(url)?;
        if !params.is_empty() {
            url.query_pairs_mut().extend_pairs(params.iter().copied());
        }
        let key = digest(url.as_str().as_bytes());
        let idx = self.archive.join("requests").join(format!("{key}.json"));
        if idx.exists() {
            let rec: Value = serde_json::from_slice(&fs::read(&idx)?)?;
            ensure!(
                rec["url"].as_str() == Some(url.as_str()),
                "request identity differs"
            );
            let hash = rec["sha256"].as_str().context("missing SHA")?;
            ensure!(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid object SHA"
            );
            let data = fs::read(self.archive.join("objects").join(hash))?;
            ensure!(digest(&data) == hash, "request object hash differs");
            self.records.push(&rec)?;
            return Ok(Body {
                data,
                status: u16::try_from(rec["status"].as_u64().context("missing status")?)?,
            });
        }
        ensure!(!self.offline, "offline archive misses {url}");
        for attempt in 1..=3 {
            if let Some(start) = self.previous {
                std::thread::sleep(self.pause.saturating_sub(start.elapsed()));
            }
            self.previous = Some(Instant::now());
            let reply = self
                .agent
                .get(url.as_str())
                .header(
                    "User-Agent",
                    "SNTIQ Taper/1.0 (public register acquisition; https://sntiq.com)",
                )
                .header(
                    "Accept",
                    "application/json, application/xml, text/html, */*",
                )
                .call();
            let mut response = match reply {
                Err(e) if attempt < 3 => {
                    eprintln!(
                        "{}: {e}; retry {attempt}",
                        url.host_str().unwrap_or_default()
                    );
                    std::thread::sleep(Duration::from_secs(2 * attempt));
                    continue;
                }
                Err(e) => return Err(e.into()),
                Ok(r) => r,
            };
            let status = response.status().as_u16();
            if matches!(status, 429 | 502 | 503 | 504) && attempt < 3 {
                let seconds = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|h| h.to_str().ok())
                    .map(|raw| {
                        raw.parse::<u64>().ok().or_else(|| {
                            chrono::DateTime::parse_from_rfc2822(raw).ok().map(|d| {
                                (d.timestamp() - chrono::Utc::now().timestamp()).max(0) as u64
                            })
                        })
                    });
                let wait = seconds.flatten().unwrap_or(5 * attempt);
                ensure!(
                    wait <= 120,
                    "upstream returned {status} and requested a longer wait"
                );
                std::thread::sleep(Duration::from_secs(wait));
                continue;
            }
            ensure!(
                status == 200 || status == 404,
                "{url} returned HTTP {status}"
            );
            let mut data = Vec::new();
            let cap = 64 * 1024 * 1024;
            let received = response
                .body_mut()
                .as_reader()
                .take(cap + 1)
                .read_to_end(&mut data);
            if let Err(error) = received {
                if attempt == 3 {
                    return Err(error.into());
                }
                std::thread::sleep(Duration::from_secs(2 * attempt));
                continue;
            }
            ensure!(data.len() <= cap as usize, "response exceeds 64 MiB");
            let hash = digest(&data);
            persist(&self.archive.join("objects").join(&hash), &data)?;
            let receipt = json!({"url":url.as_str(),"status":status,"sha256":hash,"bytes":data.len(),"observed_at":chrono::Utc::now().to_rfc3339()});
            persist(&idx, &serde_json::to_vec(&receipt)?)?;
            self.records.push(&receipt)?;
            return Ok(Body { data, status });
        }
        bail!("no response for {url}")
    }
    pub fn bytes(&mut self, url: &str, params: &[(&str, &str)]) -> Result<Vec<u8>> {
        let r = self.get(url, params)?;
        ensure!(r.status == 200, "{url} returned {}", r.status);
        Ok(r.data)
    }
    pub fn json(&mut self, url: &str, params: &[(&str, &str)]) -> Result<Value> {
        Ok(serde_json::from_slice(&self.bytes(url, params)?)?)
    }
}
