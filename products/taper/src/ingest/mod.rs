mod ba;
mod ba_directory;
mod bayern;
pub(crate) mod bayern_asyl;
mod bodies;
mod benefits;
mod competent_bodies;
pub(crate) use competent_bodies::{TRADE_METHOD, trade_review};
mod districts;
mod wohngeld;
mod eu;
mod geo;
mod identity;
mod immigration;
pub(crate) mod jobcenter_routes;
mod justice;
mod local_offices;
pub(crate) mod local_reviews;
mod one_house;
mod overrides;
mod pvog;
pub mod pvog_local;
pub use pvog::{excludes_jobcenter, excludes_local_unit, jobcenter_service};
mod refresh;
mod registry;
mod service_reviews;
mod territory;
mod tidy;
pub(crate) use tidy::post_box;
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
        // a collector at work has its staging directory here
        if path.is_dir() && !day(&path)?.starts_with('.') {
            dates.push(path)
        }
    }
    Ok(dates.into_iter().max())
}
#[test]
fn an_unfinished_snapshot_is_not_the_latest() {
    let root = tempfile::tempdir().unwrap();
    let days = root.path().join("pvog");
    for name in ["2026-06-10", "2026-12-23", ".tmpA1b2C3"] {
        fs::create_dir_all(days.join(name)).unwrap();
    }
    assert_eq!(latest(root.path(), "pvog").unwrap(), Some(days.join("2026-12-23")));
    fs::create_dir_all(root.path().join("bamf-navi/.tmpZ9")).unwrap();
    assert_eq!(latest(root.path(), "bamf-navi").unwrap(), None);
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
/// A snapshot whose files still are what its receipt says.
pub(super) fn verified(path: &Path, source: &str, files: &[&str]) -> Result<Value> {
    use sha2::{Digest, Sha256};
    let receipt: Value = serde_json::from_slice(&fs::read(path.join("source-receipt.json"))?)?;
    anyhow::ensure!(receipt["source"] == source, "not a snapshot of {source}");
    for name in files {
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut File::open(path.join(name))?, &mut hash)?;
        let file = &receipt["files"][name];
        anyhow::ensure!(
            file["bytes"] == size && file["sha256"] == format!("{:x}", hash.finalize()),
            "invalid {source} snapshot digest for {name}"
        );
    }
    Ok(receipt)
}
#[cfg(test)]
pub(super) fn write_receipt(path: &Path, source: &str) {
    use sha2::{Digest, Sha256};
    let mut files = serde_json::Map::new();
    for file in fs::read_dir(path).unwrap().map(|f| f.unwrap().path()) {
        let data = fs::read(&file).unwrap();
        files.insert(file.file_name().unwrap().to_str().unwrap().into(), json!({"bytes":data.len(),"sha256":format!("{:x}",Sha256::digest(&data))}));
    }
    fs::write(path.join("source-receipt.json"), json!({"source":source,"files":files}).to_string()).unwrap();
}
/// Served text carries no em or en dash (owner's rule for site copy). Register texts (office names,
/// opening hours) and caveats are rewritten at build time: " — x" starts a new sentence, " – "
/// becomes " - ", a dash in a range ("8–12 Uhr", "§§ 1–4") becomes a hyphen. The portal's escapes
/// for "&" and the hard space become the characters.
pub fn dashless_text(s: &str) -> String {
    static EM: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+—\s+(\w)").unwrap());
    let s = EM.replace_all(s, |c: &regex::Captures| format!(". {}", c[1].to_uppercase()));
    s.replace(" – ", " - ").replace(['—', '–'], "-").replace("&#xa0;", " ").replace("&nbsp;", " ").replace("&amp;", "&")
}
fn dashless(db: &Connection) -> Result<()> {
    for (table, key, cols) in [
        ("authority", "id", &["name", "street", "postal_address", "phone", "fax", "hours", "erv_note", "city"][..]),
        ("authority_body", "authority_id", &["body", "source_name"][..]),
        ("authority_kind", "kind", &["label_de"][..]),
        ("caveat", "id", &["text_de"][..]),
        ("benefit_basis", "key", &["items"][..]),
        ("benefit_route", "rule_id", &["text_de", "legal_basis"][..]),
        ("benefit_kind", "kind", &["place_rule"][..]),
    ] {
        for col in cols {
            let rows: Vec<(String, String)> = db
                .prepare(&format!("SELECT CAST({key} AS TEXT), {col} FROM {table} WHERE {col} LIKE '%—%' OR {col} LIKE '%–%' OR {col} LIKE '%&%;%'"))?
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
    let destatis = latest(snapshots, "destatis")?;
    geo::load(&tx, &geo, destatis.as_deref())?;
    sources["openplz"] = json!(day(&geo)?);
    if let Some(d) = &destatis {
        sources["destatis"] = json!(day(d)?);
    }
    if let Some(j) = latest(snapshots, "justiz")? {
        justice::load(&tx, &j)?;
        sources["justiz"] = json!(day(&j)?)
    }
    if let Some(p) = latest(snapshots, "pvog")? {
        pvog::load(&tx, &p)?;
        sources["pvog"] = json!(day(&p)?);
    }
    let remaining_providers = if let Some(b) = latest(snapshots, "ba")? {
        sources["ba"] = json!(day(&b)?);
        ba::load(&tx, &b)?
    } else {
        Vec::new()
    };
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
    // Keep source card numbers stable and remove unrelated service hits
    // *before* any SGB or AsylbLG assignment can inherit their geography.
    let above = pvog::remove_unrelated_services(&tx, &stamp)?;
    // last: benefit kinds only add rows and new cards, so earlier authority ids stay stable
    let sgb2_bases = benefits::load(&tx, &stamp)?;
    pvog::retire_unused(&tx, &above, &stamp)?;
    // after the benefit cards, so the ids of the cards published in round 1 stay as they are
    if let Some(d) = latest(snapshots, "districts")? {
        districts::load(&tx, &d)?;
        sources["districts"] = json!(day(&d)?);
    }
    if let Some(w) = latest(snapshots, "pvog-wohngeld")? {
        wohngeld::load(&tx, &w, destatis.is_some())?;
        sources["pvog-wohngeld"] = json!(day(&w)?);
    }
    // Resolve gaps only after all register offices and overrides are known. Append new
    // provider cards here so a missing branch cannot renumber existing public cards.
    ba::complete(&tx, remaining_providers, &sgb2_bases)?;
    if sources.get("pvog").is_some() && &stamp[..10] >= local_offices::REVIEWED {
        local_offices::complete(&tx)?;
        sources["local_offices"] = json!(local_offices::REVIEWED);
    }
    if let Some(dir) = latest(snapshots, "pvog-identity")? {
        anyhow::ensure!(day(&dir)? <= &stamp[..10], "identity snapshot dated after the register build");
        identity::load(&tx, &dir)?;
        sources["pvog-identity"] = json!(day(&dir)?);
    }
    if let Some(dir) = latest(snapshots, "pvog-local")? {
        anyhow::ensure!(day(&dir)? <= &stamp[..10], "local office snapshot dated after the register build");
        pvog_local::load(&tx, &dir, &["gewerbeamt", "sozialamt"], false)?;
        sources["pvog-local"] = json!(day(&dir)?);
        local_offices::social(&tx)?;
    }
    if let Some(dir) = latest(snapshots, "bamf-navi")? {
        anyhow::ensure!(day(&dir)? <= &stamp[..10], "BAMF-NAvI snapshot dated after the register build");
        immigration::load(&tx, &dir, &stamp)?;
        sources["bamf-navi"] = json!(day(&dir)?);
    }
    if sources.get("districts").is_some() {
        districts::sozialamt(&tx, &stamp)?;
        districts::offices(&tx, &stamp, "gewerbeamt")?;
    }
    if sources.get("pvog").is_some() {
        pvog::remove_doubtful_hits(&tx, &stamp)?;
    }
    if sources.get("districts").is_some() {
        districts::offices(&tx, &stamp, "standesamt")?;
        districts::offices(&tx, &stamp, "jugendamt")?;
    }
    if let Some(dir) = latest(snapshots, "pvog-local")? {
        pvog_local::load(&tx, &dir, &["asylblg_behoerde", "standesamt", "jugendamt", "buergeramt"], true)?;
    }
    if let Some(dir) = latest(snapshots, "destatis-addresses")? {
        anyhow::ensure!(day(&dir)? <= &stamp[..10], "address directory dated after the register build");
        competent_bodies::load(&tx, &dir)?;
        sources["destatis-addresses"] = json!(day(&dir)?);
    }
    // Last of all: the sources above name municipalities by the keys of their own day.
    if let Some(dir) = destatis.as_deref().filter(|d| d.join(territory::CHANGES).exists()) {
        anyhow::ensure!(day(dir)? <= &stamp[..10], "list of municipalities dated after the register build");
        territory::apply(&tx, dir, &stamp)?;
    }
    let mut withdrawn = std::collections::BTreeSet::new();
    if let Some(dir) = latest(snapshots, "pvog-contacts")? {
        let relations = latest(snapshots, "pvog-relations")?;
        anyhow::ensure!(day(&dir)? <= &stamp[..10] && relations.as_deref().map(day).transpose()?.is_none_or(|d| d <= &stamp[..10]), "PVOG was asked again after the register build");
        sources["pvog-contacts"] = json!(day(&dir)?);
        if let Some(r) = &relations {
            sources["pvog-relations"] = json!(day(r)?);
        }
        let (stats, gone) = refresh::load(&tx, &dir, relations.as_deref(), &stamp)?;
        withdrawn = gone;
        eprintln!("asked again: {stats}");
        if let Some(addresses) = latest(snapshots, "destatis-addresses")? {
            competent_bodies::load(&tx, &addresses)?;
        }
    }
    if sources["pvog"].is_string() && let Some(addresses) = latest(snapshots, "destatis-addresses")? {
        competent_bodies::trade(&tx, &addresses, &stamp)?;
    }
    tidy::contacts(&tx)?;
    if let Some(dir) = latest(snapshots, "ba-directory")? {
        anyhow::ensure!(day(&dir)? <= &stamp[..10], "directory of the Jobcenter dated after the register build");
        ba_directory::load(&tx, &dir)?;
        if !withdrawn.is_empty() {
            let count = ba_directory::replace_withdrawn(&tx, &withdrawn, &sgb2_bases, day(&dir)?, &stamp)?;
            eprintln!("municipalities with a BA provider after a withdrawn Jobcenter: {count}");
        }
        sources["ba-directory"] = json!(day(&dir)?);
    }
    if let Some(dir) = latest(snapshots, "destatis-addresses")? {
        bodies::load(&tx, &dir, &sources)?;
        one_house::choose(&tx, &stamp)?;
    }
    bayern_asyl::apply(&tx, &sources, &stamp)?;
    local_reviews::apply(&tx, &sources, &withdrawn, &stamp)?;
    bodies::published::contacts(&tx, &sources)?;
    pvog::prune_asyl_edges(&tx, &stamp)?;
    dashless(&tx)?;
    service_reviews::apply(&tx, &sources, &withdrawn, &stamp)?;
    pvog::asyl_caveats(&tx)?;
    // A source-specific build can be inspected independently of a full institutional release.
    // The public version ID hashes these exact build_info values, including JSON layout.
    let names = [
        "openplz",
        "destatis",
        "justiz",
        "pvog",
        "ba",
        "bayernportal",
        "eu_curated",
        "xrepository",
        "districts",
        "pvog-wohngeld",
        "local_offices",
        "pvog-identity",
        "pvog-local",
        "bamf-navi",
        "destatis-addresses",
        "pvog-contacts",
        "pvog-relations",
        "ba-directory",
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
