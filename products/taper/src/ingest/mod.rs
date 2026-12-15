mod ba;
mod bayern;
mod benefits;
mod districts;
mod wohngeld;
mod eu;
mod geo;
mod justice;
mod overrides;
mod pvog;
pub use pvog::excludes_jobcenter;
mod registry;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tempfile::NamedTempFile;
pub(super) static REF: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("reference.json")).unwrap());
pub(super) fn string(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
pub(super) fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    string(&v[k])
}
pub(super) fn sqlv(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::String(s) => SqlValue::Text(s.clone()),
        Value::Number(n) => n
            .as_i64()
            .map(SqlValue::Integer)
            .unwrap_or_else(|| SqlValue::Real(n.as_f64().unwrap())),
        Value::Bool(v) => SqlValue::Integer(*v as i64),
        _ => SqlValue::Text(v.to_string()),
    }
}
pub(super) fn exec(db: &Connection, sql: &str, args: &[Value]) -> Result<usize> {
    Ok(db
        .prepare_cached(sql)?
        .execute(params_from_iter(args.iter().map(sqlv)))?)
}
pub(super) fn stream(path: &Path, mut callback: impl FnMut(Value) -> Result<()>) -> Result<()> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    for (index, row) in BufReader::new(file).lines().enumerate() {
        let row = row?;
        if !row.trim().is_empty() {
            let v = serde_json::from_str(&row)
                .with_context(|| format!("invalid JSON at {}:{}", path.display(), index + 1))?;
            callback(v).with_context(|| format!("{}:{}", path.display(), index + 1))?
        }
    }
    Ok(())
}
fn latest(root: &Path, name: &str) -> Result<Option<PathBuf>> {
    let dir = root.join(name);
    if !dir.exists() {
        return Ok(None);
    }
    let mut dates = vec![];
    for path in fs::read_dir(dir)? {
        let path = path?.path();
        if path.is_dir() {
            dates.push(path)
        }
    }
    Ok(dates.into_iter().max())
}
pub(super) fn day(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|p| p.to_str())
        .context("snapshot directory has no UTF-8 date")
}
pub(super) fn pieces(dir: &Path, prefix: &str) -> Result<Vec<PathBuf>> {
    let mut paths = vec![];
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with(prefix) && s.ends_with(".jsonl"))
        {
            paths.push(path)
        }
    }
    paths.sort();
    Ok(paths)
}
/// Served text carries no em or en dash (owner's rule for site copy). Register texts (office names,
/// opening hours) and caveats are rewritten at build time: " — x" starts a new sentence, " – "
/// becomes " - ", a dash in a range ("8–12 Uhr", "§§ 1–4") becomes a hyphen.
pub fn dashless_text(s: &str) -> String {
    static EM: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+—\s+(\w)").unwrap());
    let s = EM.replace_all(s, |c: &regex::Captures| format!(". {}", c[1].to_uppercase()));
    s.replace(" – ", " - ").replace(['—', '–'], "-")
}
fn dashless(db: &Connection) -> Result<()> {
    for (table, key, cols) in [
        ("authority", "id", &["name", "street", "postal_address", "phone", "fax", "hours", "erv_note", "city"][..]),
        ("authority_kind", "kind", &["label_de"][..]),
        ("caveat", "id", &["text_de"][..]),
        ("benefit_basis", "key", &["items"][..]),
        ("benefit_route", "rule_id", &["text_de", "legal_basis"][..]),
        ("benefit_kind", "kind", &["place_rule"][..]),
    ] {
        for col in cols {
            let rows: Vec<(String, String)> = db
                .prepare(&format!("SELECT CAST({key} AS TEXT), {col} FROM {table} WHERE {col} LIKE '%—%' OR {col} LIKE '%–%'"))?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (k, v) in rows {
                db.execute(&format!("UPDATE {table} SET {col}=? WHERE CAST({key} AS TEXT)=?"), rusqlite::params![dashless_text(&v), k])?;
            }
        }
    }
    Ok(())
}
pub fn build(output: &Path, snapshots: &Path, at: Option<&str>) -> Result<Value> {
    let stamp = match at {
        Some(s) => chrono::DateTime::parse_from_rfc3339(s)?
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        None => Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
    };
    if !snapshots.is_dir() {
        bail!("snapshot directory is absent")
    }
    let parent = output
        .parent()
        .filter(|v| !v.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temporary = NamedTempFile::new_in(parent)?;
    let mut db = Connection::open(temporary.path())?;
    db.execute_batch(include_str!("schema.sql"))?;
    let tx = db.transaction()?;
    let mut sources = json!({});
    let geo = latest(snapshots, "openplz")?
        .context("OpenPLZ snapshot is required for geographic tables")?;
    geo::load(&tx, &geo, latest(snapshots, "destatis")?.as_deref())?;
    sources["openplz"] = json!(day(&geo)?);
    if let Some(j) = latest(snapshots, "justiz")? {
        justice::load(&tx, &j)?;
        sources["justiz"] = json!(day(&j)?)
    }
    if let Some(p) = latest(snapshots, "pvog")? {
        pvog::load(&tx, &p)?;
        sources["pvog"] = json!(day(&p)?);
    }
    if let Some(b) = latest(snapshots, "ba")? {
        ba::load(&tx, &b)?;
        sources["ba"] = json!(day(&b)?);
    }
    if let Some(b) = latest(snapshots, "bayernportal")? {
        bayern::load(&tx, &b, &stamp)?;
        sources["bayernportal"] = json!(day(&b)?);
    }
    sources["eu_curated"] = json!(eu::load(&tx)?);
    overrides::apply(&tx, &stamp)?;
    let xrepo = latest(snapshots, "xrepository")?;
    registry::load(&tx, xrepo.as_deref())?;
    if let Some(codes) = xrepo {
        sources["xrepository"] = json!(day(&codes)?);
    }
    registry::evidence(&tx)?;
    // last: benefit kinds only add rows and new cards, so earlier authority ids stay stable
    benefits::load(&tx, &stamp)?;
    // after the benefit cards, so the ids of the cards published in round 1 stay as they are
    if let Some(d) = latest(snapshots, "districts")? {
        districts::load(&tx, &d)?;
        sources["districts"] = json!(day(&d)?);
    }
    if let Some(w) = latest(snapshots, "pvog-wohngeld")? {
        wohngeld::load(&tx, &w)?;
        sources["pvog-wohngeld"] = json!(day(&w)?);
    }
    dashless(&tx)?;
    // A source-specific build can be inspected independently of a full institutional release.
    // The public version ID hashes these exact build_info values, including JSON layout.
    let names = [
        "openplz",
        "justiz",
        "pvog",
        "ba",
        "bayernportal",
        "eu_curated",
        "xrepository",
        "districts",
        "pvog-wohngeld",
    ];
    let ordered = names
        .into_iter()
        .filter_map(|name| {
            sources
                .get(name)
                .map(|day| format!("{}: {}", json!(name), day))
        })
        .collect::<Vec<_>>()
        .join(", ");
    for (k, v) in [
        ("schema_version", "2".to_owned()),
        ("built_at", stamp.to_owned()),
        ("snapshots", format!("{{{ordered}}}")),
    ] {
        tx.execute("INSERT INTO build_info VALUES (?,?)", [k, &v])?;
    }
    let ok: String = tx.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if ok != "ok" {
        bail!("SQLite integrity check failed: {ok}")
    }
    if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
        bail!("dangling reference in rebuilt register")
    }
    let failures = tx
        .prepare(include_str!("validate.sql"))?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !failures.is_empty() {
        bail!("source validation failed: {}", failures.join(", "))
    }
    tx.commit()?;
    db.close().map_err(|(_, e)| e)?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(output)?;
    Ok(json!({"sources":sources,"size":fs::metadata(output)?.len()}))
}
