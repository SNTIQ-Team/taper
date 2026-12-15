//! Wohngeld offices from the `pvog-wohngeld` snapshot (acquire/wohngeld.rs): for every Gemeinde the
//! units the PVOG relates to the exact Wohngeld service (LeiKa 99107023037000, Berlin also
//! 11107023037900) with role 01 (zuständige Stelle und Ansprechpunkt) or 02 (zuständige Stelle).
//! Role 03 alone (Ansprechpunkt) never makes an office competent. Units titled only as BAföG /
//! Ausbildungsförderung are left out (the research run found Erfurt's relation pointing to one).
//! Gemeinden already covered by an earlier wohngeldstelle row (BayernPortal) keep that answer;
//! Berlin and Hamburg are answered by the district model (address → Bezirk).
use super::*;
use crate::store::normalize;
use rusqlite::OptionalExtension;
use std::collections::HashMap;
pub(super) fn load(db: &Connection, path: &Path) -> Result<Value> {
    let date = day(path)?.to_owned();
    let mut units: HashMap<String, Value> = HashMap::new();
    stream(&path.join("units.jsonl"), |u| {
        units.insert(s(&u, "oe_id").to_owned(), u["detail"].clone());
        Ok(())
    })?;
    let unrelated = regex::Regex::new(r"(?i)bafög|ausbildungsförderung")?;
    let (mut rows, mut gemeinden, mut contact_only, mut covered) = (0, 0, 0, 0);
    stream(&path.join("wohngeld.jsonl"), |r| {
        let ags = s(&r, "ags").to_owned();
        // Berlin and Hamburg: the district offices come from the reviewed district model (benefits)
        if ags == "11000000" || ags == "02000000" {
            return Ok(());
        }
        let kreis = &ags[..5];
        let existing: i64 = db.query_row(
            "SELECT count(*) FROM competence WHERE kind='wohngeldstelle' AND ((level='gemeinde' AND area=?1) OR (level='kreis' AND area=?2))",
            [&ags, kreis], |x| x.get(0))?;
        if existing > 0 {
            covered += 1;
            return Ok(());
        }
        let mut any = false;
        let mut only_contact = false;
        for rel in r["relations"].as_array().into_iter().flatten() {
            let role = rel["role"]["code"].as_str().unwrap_or("");
            if role == "03" {
                only_contact = true;
                continue;
            }
            if !matches!(role, "01" | "02") {
                continue;
            }
            let oe = s(rel, "oe_id");
            let Some(d) = units.get(oe).filter(|d| !d.is_null()) else { continue };
            let title = d["title"].as_str().unwrap_or("");
            if unrelated.is_match(title) && !title.to_lowercase().contains("wohngeld") {
                continue;
            }
            let id: i64 = match db
                .query_row("SELECT authority_id FROM authority_external_id WHERE scheme='pvog_oe' AND value=?", [oe], |x| x.get(0))
                .optional()?
            {
                Some(id) => id,
                None => {
                    let a = d["location"]["addresses"].as_array().and_then(|l| l.iter().find(|x| x["type"] == "Hausanschrift").or(l.first())).cloned().unwrap_or(Value::Null);
                    let comm = |code: &str| d["location"]["communications"].as_array().into_iter().flatten().chain(d["communicationSystems"].as_array().into_iter().flatten())
                        .find(|c| c["code"] == code).and_then(|c| c["value"].as_str()).map(str::to_owned);
                    exec(db, "INSERT INTO authority(kind,name,name_norm,street,plz,city,phone,email,source,source_url,fetched_at,source_updated_at) VALUES ('wohngeldstelle',?,?,?,?,?,?,?,'pvog',?,?,?)",
                         &[json!(title), json!(normalize(title)), a["street"].clone(), a["zip"].clone(), a["city"].clone(), json!(comm("02")), json!(comm("01")),
                           json!(format!("https://pvog.fitko.net/suchdienst/api/v5/organisationunits/detail?q={oe}")), json!(date), d["lastUpdate"].clone()])?;
                    let id = db.last_insert_rowid();
                    exec(db, "INSERT OR IGNORE INTO authority_external_id VALUES (?,'pvog_oe',?)", &[json!(id), json!(oe)])?;
                    id
                }
            };
            exec(db, "INSERT OR IGNORE INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,derivation,review_due) VALUES (?,'wohngeldstelle','gemeinde',?,0,'pvog',?,?,?,NULL,NULL)",
                 &[json!(id), json!(ags), json!(date), json!(format!("pvog-wohngeld:{}:{}", s(rel, "lb_id"), oe)),
                   json!(format!("https://pvog.fitko.net/suchdienst/api/v2/organisationunits/titles?ars={}&lbId={}", s(&r, "ars"), s(rel, "lb_id")))])?;
            rows += 1;
            any = true;
        }
        if any {
            gemeinden += 1;
        } else if only_contact {
            contact_only += 1;
        }
        Ok(())
    })?;
    Ok(json!({"rows":rows,"gemeinden":gemeinden,"contact_only":contact_only,"kept_earlier_rows":covered}))
}
