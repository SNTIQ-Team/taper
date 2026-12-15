use super::*;
use crate::store::normalize;
use rusqlite::params;
use std::collections::{HashMap, HashSet};
use url::Url;
fn official(s: &str) -> Result<&str> {
    let parsed = Url::parse(s)?;
    let host = parsed.host_str().unwrap_or("");
    if parsed.scheme() != "https" || !(host == "europa.eu" || host.ends_with(".europa.eu")) {
        bail!("expected official EU HTTPS source")
    }
    Ok(s)
}
pub(super) fn load(db: &Connection) -> Result<String> {
    let overlay: Value = serde_json::from_str(include_str!("eu.json"))?;
    let auth = overlay["authorities"]
        .as_array()
        .context("missing EU authorities")?;
    if auth.len() < 11 {
        bail!("incomplete EU overlay")
    }
    let date = s(&overlay["meta"], "verified_at");
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
    let mut ids = HashMap::new();
    let mut ext_ids = HashSet::new();
    let mut seen = HashSet::new();
    for v in auth {
        let key = s(v, "key").trim();
        let ext = s(v, "external_id").trim();
        let kind = s(v, "kind").trim();
        let name = s(v, "name").trim();
        if key.is_empty()
            || ids.contains_key(key)
            || ext.is_empty()
            || !ext_ids.insert(ext)
            || name.is_empty()
            || !matches!(kind, "eu_institution" | "eu_body" | "eu_court")
        {
            bail!("invalid EU authority {key}")
        }
        let mut args = vec![json!(kind), json!(name), json!(normalize(name))];
        for k in [
            "street",
            "plz",
            "city",
            "postal_address",
            "phone",
            "fax",
            "email",
        ] {
            args.push(v[k].clone())
        }
        args.extend([
            json!(official(s(v, "web"))?),
            json!(official(s(v, "source_url"))?),
            json!(date),
            json!(date),
        ]);
        exec(
            db,
            "INSERT INTO authority(kind,name,name_norm,street,plz,city,postal_address,phone,fax,email,web,source,source_url,fetched_at,source_updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,'eu_curated',?,?,?)",
            &args,
        )?;
        let id = db.last_insert_rowid();
        ids.insert(key, id);
        db.prepare_cached("INSERT INTO authority_external_id VALUES (?,'eu_official',?)")?
            .execute(params![id, ext])?;
        for msg in ["EU-Kanten bilden", "Zugang, Zuständigkeit"] {
            if msg == "Zugang, Zuständigkeit" && kind != "eu_court" {
                continue;
            }
            db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,NULL,'info',?,'eu_curated')")?.execute(params![id.to_string(),string(&REF["caveat_texts"][msg])])?;
        }
    }
    for v in overlay["edges"].as_array().context("missing EU edges")? {
        let (from, to, rel) = (s(v, "from"), s(v, "to"), s(v, "relation"));
        let a = ids.get(from).context("unregistered source authority")?;
        let b = ids.get(to).context("unregistered target authority")?;
        if a == b
            || !seen.insert((a, b, rel))
            || !matches!(
                rel,
                "appeal"
                    | "institutional_part"
                    | "political_accountability"
                    | "judicial_review"
                    | "cooperation"
                    | "co_legislation"
                    | "reporting_accountability"
                    | "financial_audit"
                    | "maladministration_review"
                    | "sectoral_oversight"
            )
        {
            bail!("invalid EU relation")
        }
        let note = s(v, "note")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let lower = note.to_lowercase();
        if note.is_empty()
            || (matches!(rel, "judicial_review" | "political_accountability")
                && !lower.contains("keine"))
            || (rel == "sectoral_oversight"
                && !lower.contains("keine zuständigkeit für deutsche behörden"))
        {
            bail!("missing relation scope")
        }
        let delta = v["delta"].as_f64().context("missing relation strength")?;
        let trust = v["trust"].as_f64().context("missing confidence")?;
        if !(0.0..=1.0).contains(&delta)
            || !(0.0..=1.0).contains(&trust)
            || (matches!(rel, "cooperation" | "co_legislation") && delta != 0.0)
        {
            bail!("invalid EU relation strength")
        }
        db.prepare_cached("INSERT INTO authority_edge(from_authority,to_authority,relation,matter,note,delta,trust,source,source_url) VALUES (?,?,?,NULL,?,?,?,'eu_curated',?)")?.execute(params![a,b,rel,note,delta,trust,official(s(v,"source_url"))?])?;
    }
    Ok(date.into())
}
