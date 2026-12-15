use super::*;
use crate::store::normalize;
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;
static EXCLUDED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(?i)staatsanwaltschaft|generalbundesanwalt|justizvollzug|gerichtsvollzieher|justizbeitreibung|gerichtskasse|bundesamt|führungsaufsicht|ministerium|anstalt|kompetenzzentrum").unwrap()
});
static COURT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(?i)gericht|gerichtshof|finanzhof").unwrap());
static DISSOLVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^aufgelöst-\s*").unwrap());
static UNIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z]\d{4}$").unwrap());
static DEPT_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s-\s|,\s|\s-[^\s]").unwrap());
fn insert(db: &Connection, code: &str, raw: &str, source: &str, observed: &str) -> Result<()> {
    let name = DISSOLVED.replace(raw, "");
    let name = name.trim();
    let prefix = code.get(..1).unwrap_or("");
    let id = format!("court:de:{code}");
    let identity = &REF["identity"];
    let federal = identity["federal_courts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["xjustiz"] == code);
    let level = if federal.is_some()
        || matches!(prefix, "A" | "Z")
        || name.to_lowercase().starts_with("bundes")
    {
        "federal"
    } else {
        "land"
    };
    let federal = federal.unwrap_or(&Value::Null);
    let kind = federal["kind"]
        .as_str()
        .unwrap_or_else(|| super::justice::kind(name, true));
    let ecli = !s(federal, "ecli").is_empty();
    let args = [
        json!(id),
        json!(code),
        json!(name),
        json!(normalize(name)),
        json!(kind),
        json!(level),
        if level == "land" {
            identity["xjustiz_land_prefix"][prefix].clone()
        } else {
            Value::Null
        },
        json!(if raw.to_lowercase().starts_with("aufgelöst") {
            "dissolved"
        } else {
            "active"
        }),
        json!(if UNIT.is_match(code) {
            "court"
        } else {
            "department"
        }),
        federal["ecli"].clone(),
        if ecli {
            federal["ecli_basis"].clone()
        } else {
            Value::Null
        },
        if ecli {
            identity["federal_ecli_source_url"].clone()
        } else {
            Value::Null
        },
        json!(source),
        json!(observed),
    ];
    exec(
        db,
        "INSERT OR IGNORE INTO court (court_id,jurisdiction,xjustiz_id,official_name,name_norm,kind,level,land_code,status,unit_type,parent_court_id,ecli_court_code,ecli_basis,ecli_source_url,source,observed_on) VALUES (?,'DE',?,?,?,?,?,?,?,?,NULL,?,?,?,?,?)",
        &args,
    )?;
    if let Some(short) = federal["short"].as_str().filter(|s| !s.is_empty()) {
        for ty in ["short", "rii_gertyp"] {
            db.prepare_cached(
                "INSERT OR IGNORE INTO court_alias VALUES (?,?,?,?,'court_identity.yaml')",
            )?
            .execute(params![id, short, normalize(short), ty])?;
        }
    }
    Ok(())
}
pub(super) fn load(db: &Connection, path: Option<&Path>) -> Result<()> {
    let mut entries = BTreeMap::new();
    if let Some(dir) = path.filter(|p| p.join("gerichte.jsonl").is_file()) {
        stream(&dir.join("gerichte.jsonl"), |v| {
            let code = s(&v, "code");
            let label = s(&v, "wert");
            if !code.is_empty() && !label.is_empty() {
                entries.insert(code.to_owned(), label.to_owned());
            }
            Ok(())
        })?;
        for (code, name) in entries {
            let clean = DISSOLVED.replace(&name, "");
            if !EXCLUDED.is_match(&clean) && COURT.is_match(&clean) {
                insert(db, &code, &name, "xrepository:gds.gerichte", day(dir)?)?
            }
        }
    }
    let mut stmt=db.prepare("SELECT e.value,MIN(a.name),MIN(a.fetched_at) FROM authority_external_id e JOIN authority a ON a.id=e.authority_id WHERE e.scheme='xjustiz' AND a.kind NOT IN ('staatsanwaltschaft','generalstaatsanwaltschaft') GROUP BY e.value")?;
    for record in stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })? {
        let (code, name, observed) = record?;
        if !db
            .prepare_cached("SELECT 1 FROM court WHERE xjustiz_id=?")?
            .exists([&code])?
        {
            insert(
                db,
                &code,
                &name,
                "justizadressen",
                &observed.unwrap_or_else(|| Utc::now().to_rfc3339()),
            )?
        }
    }
    db.execute_batch("UPDATE court SET parent_court_id=(SELECT p.court_id FROM court p WHERE p.xjustiz_id=substr(court.xjustiz_id,1,5) AND p.unit_type='court') WHERE unit_type='department' AND jurisdiction='DE'")?;
    let mut stmt=db.prepare("SELECT a.id,e.value,a.name FROM authority_external_id e JOIN authority a ON a.id=e.authority_id WHERE e.scheme='xjustiz'")?;
    for record in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (aid, code, name) = record?;
        let row: Option<(String, String)> = db
            .prepare_cached("SELECT court_id,name_norm FROM court WHERE xjustiz_id=?")?
            .query_row([&code], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((id, norm)) = row {
            let role = if normalize(&name) == norm || !DEPT_NAME.is_match(&name) {
                "main"
            } else {
                "department"
            };
            db.prepare_cached("INSERT OR IGNORE INTO court_authority VALUES (?,?,?,'xjustiz_id')")?
                .execute(params![id, aid, role])?;
            db.prepare_cached(
                "INSERT OR IGNORE INTO court_alias VALUES (?,?,?,'register_name','justizadressen')",
            )?
            .execute(params![id, name, normalize(&name)])?;
        }
    }
    for eu in REF["identity"]["eu_courts"].as_array().unwrap() {
        let hit:Option<(i64,String,String)>=db.prepare_cached("SELECT a.id,a.name,a.fetched_at FROM authority_external_id e JOIN authority a ON a.id=e.authority_id WHERE e.scheme='eu_official' AND e.value=?")?.query_row([s(eu,"eu_official")],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((aid, name, date)) = hit {
            let ecli = s(eu, "ecli");
            let id = format!("court:eu:{ecli}");
            db.prepare_cached("INSERT OR IGNORE INTO court VALUES (?,'EU',NULL,?,?,'eu_court','eu',NULL,'active','court',NULL,?,'curated_eu_ecli_prefix',NULL,'eu_curated',?)")?.execute(params![id,name,normalize(&name),ecli,date])?;
            db.prepare_cached(
                "INSERT OR IGNORE INTO court_authority VALUES (?,?,'main','eu_official_id')",
            )?
            .execute(params![id, aid])?;
            if let Some(short) = eu["short"].as_str() {
                db.prepare_cached("INSERT OR IGNORE INTO court_alias VALUES (?,?,?,'short','court_identity.yaml')")?.execute(params![id,short,normalize(short)])?;
            }
        }
    }
    Ok(())
}
pub(super) fn evidence(db: &Connection) -> Result<()> {
    for e in REF["evidence"]["entries"].as_array().into_iter().flatten() {
        let territory = &e["territory"];
        let url = s(e, "source_url");
        if !url.starts_with("https://")
            || s(e, "citation").is_empty()
            || s(e, "observed_on").is_empty()
        {
            bail!("invalid curated assignment evidence")
        }
        let mut params = vec![
            e["evidence_kind"].clone(),
            e["subject"].clone(),
            e["matter"].clone(),
            territory["level"].clone(),
            territory["key"].clone(),
        ];
        for k in [
            "court_id",
            "norm_id",
            "citation",
            "passage",
            "source_url",
            "observed_on",
            "valid_from",
            "valid_until_exclusive",
        ] {
            params.push(e[k].clone())
        }
        params.extend([
            json!(e["derived_by"].as_str().unwrap_or("user")),
            json!(e["legal_effect_verified"] == true),
            e["note"].clone(),
        ]);
        exec(
            db,
            "INSERT INTO assignment_evidence (evidence_kind,subject,matter,territory_level,territory_key,court_id,norm_id,citation,passage,source_url,observed_on,valid_from,valid_until_exclusive,derived_by,legal_effect_verified,note) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            &params,
        )?;
    }
    Ok(())
}
