use super::*;
use crate::store::normalize;
use rusqlite::{OptionalExtension, params};
pub(super) fn apply(db: &Connection, stamp: &str) -> Result<()> {
    let overrides: Value = serde_json::from_str(include_str!("overrides.json"))?;
    for entry in overrides.as_array().context("invalid overrides list")? {
        let name = string(&entry[0]);
        let o = &entry[1];
        let action = s(o, "action");
        if action == "add_authority" {
            let a = &o["authority"];
            let date = o["date"].as_str().unwrap_or(stamp);
            let mut args = vec![
                a["kind"].clone(),
                a["name"].clone(),
                json!(normalize(s(a, "name"))),
            ];
            for k in [
                "street", "plz", "city", "phone", "fax", "email", "web", "hours",
            ] {
                args.push(a[k].clone())
            }
            args.extend([o["source"].clone(), json!(date)]);
            exec(
                db,
                "INSERT INTO authority(kind,name,name_norm,street,plz,city,phone,fax,email,web,hours,source,source_url,fetched_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,'override',?,?)",
                &args,
            )?;
            let id = db.last_insert_rowid();
            // a reviewed card that could not be confirmed from an official page carries its own
            // caveat, scoped to this authority, so every answer naming it shows the reservation
            for c in o["caveats"].as_array().into_iter().flatten() {
                exec(
                    db,
                    "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,?,?,?,?)",
                    &[json!(id.to_string()), c["matter"].clone(), c["severity"].clone(), c["text_de"].clone(), c["source"].clone()],
                )?;
            }
            for c in o["competences"].as_array().into_iter().flatten() {
                let args = [
                    json!(id),
                    c["kind"].clone(),
                    c["level"].clone(),
                    c["area"].clone(),
                    json!(c["rank"].as_i64().unwrap_or(0)),
                    json!(date),
                    json!(format!("override:{name}")),
                    o["source"].clone(),
                    o["expires"].clone(),
                ];
                exec(
                    db,
                    "INSERT OR IGNORE INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,derivation,review_due) VALUES (?,?,?,?,?,'override',?,?,?,NULL,?)",
                    &args,
                )?;
            }
            continue;
        }
        let m = &o["match"];
        let want = &m["external_id"];
        let id: Option<i64> = if want.is_object() {
            db.query_row(
                "SELECT authority_id FROM authority_external_id WHERE scheme=? AND value=?",
                [s(want, "scheme"), s(want, "value")],
                |r| r.get(0),
            )
            .optional()?
        } else if let Some(name) = m["name"].as_str() {
            if let Some(k) = m["kind"].as_str() {
                db.query_row(
                    "SELECT id FROM authority WHERE name=? AND valid_to IS NULL AND kind=?",
                    [name, k],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                db.query_row(
                    "SELECT id FROM authority WHERE name=? AND valid_to IS NULL",
                    [name],
                    |r| r.get(0),
                )
                .optional()?
            }
        } else {
            None
        };
        let Some(id) = id else { continue };
        if action == "remove_competence" {
            let c = &o["competence"];
            let mut sql = "DELETE FROM competence WHERE authority_id=? AND kind=?".to_string();
            let mut args = vec![json!(id), c["kind"].clone()];
            if !s(c, "level").is_empty() {
                sql += " AND level=?";
                args.push(c["level"].clone())
            }
            if !c["area_prefix"].is_null() {
                sql += " AND area LIKE ?||'%'";
                args.push(c["area_prefix"].clone())
            }
            exec(db, &sql, &args)?;
            db.execute("UPDATE authority SET valid_to=? WHERE id=? AND NOT EXISTS(SELECT 1 FROM competence WHERE authority_id=?) AND NOT EXISTS(SELECT 1 FROM court_chain WHERE authority_id=?)",params![stamp,id,id,id])?;
            continue;
        }
        for (name, value) in o["set"]
            .as_object()
            .context("invalid authority override fields")?
        {
            if !matches!(
                name.as_str(),
                "name"
                    | "name_norm"
                    | "kind"
                    | "street"
                    | "plz"
                    | "city"
                    | "postal_address"
                    | "phone"
                    | "fax"
                    | "email"
                    | "web"
                    | "hours"
                    | "legal_form"
            ) {
                bail!("invalid authority field")
            }
            exec(
                db,
                &format!("UPDATE authority SET {name}=?,source='override' WHERE id=?"),
                &[value.clone(), json!(id)],
            )?;
        }
    }
    flag_specialised(db)?;
    db.execute_batch("DELETE FROM authority_edge WHERE from_authority=to_authority")?;
    classify_landratsamt(db)
}
/// A card that names a Landratsamt and no unit of it is the Landratsamt.
pub(super) fn classify_landratsamt(db: &Connection) -> Result<()> {
    db.execute_batch("UPDATE authority AS a SET kind='landratsamt' WHERE a.valid_to IS NULL AND a.kind='sonstige' AND a.name GLOB 'Landratsamt *' AND instr(a.name,' - ')=0 AND NOT EXISTS(SELECT 1 FROM authority_edge e WHERE e.from_authority=a.id AND e.relation='parent')")?;
    Ok(())
}
/// A register office whose name gives it only part of a kind's work (skilled workers, students,
/// employment, business immigration, welcome centre) stays in the answer as observed, but carries a
/// caveat: it is not the general office of the place. Reviewed entries replace it where the general
/// office is known (Hannover, Magdeburg, Berlin).
fn flag_specialised(db: &Connection) -> Result<()> {
    for rule in REF["specialised_units"].as_array().into_iter().flatten() {
        let kind = s(rule, "kind");
        let pattern = regex::Regex::new(&format!("(?i){}", s(rule, "pattern")))?;
        let rows = db
            .prepare("SELECT DISTINCT a.id,a.name FROM authority a JOIN competence c ON c.authority_id=a.id WHERE a.valid_to IS NULL AND c.kind=? AND c.rank=0 ORDER BY a.id")?
            .query_map([kind], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, name) in rows {
            if pattern.is_match(&name) {
                exec(
                    db,
                    "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,?,'warn',?,'sntiq:specialised_unit')",
                    &[json!(id.to_string()), json!(kind), json!(s(rule, "text_de").replace("{name}", &name))],
                )?;
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use serde_json::Value;
    use std::collections::BTreeMap;

    /// Reviewed supervisory assignments (rank > 0) for immigration offices: each names the
    /// norm it rests on, has a dated official source and a review date, carries a postal card,
    /// and no area is covered twice, so `resolve/authority` shows exactly one supervisor.
    /// Cards not confirmed from an official page carry a machine-readable caveat on the authority.
    #[test]
    fn unconfirmed_supervisor_cards_carry_a_caveat() {
        let all: Value = serde_json::from_str(include_str!("overrides.json")).unwrap();
        let flagged: Vec<&str> = all
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e[1]["caveats"].as_array().is_some_and(|c| !c.is_empty()))
            .map(|e| e[0].as_str().unwrap())
            .collect();
        // ST: only a general basis; MV: allocation after the 2026 change of government not confirmed
        for slug in ["mv-innenministerium", "st-landesverwaltungsamt"] {
            assert!(flagged.iter().any(|n| n.contains(slug)), "{slug} has no caveat");
        }
        // confirmed from official pages on 2026-12-02: no caveat
        for slug in ["sl-mibs", "th-landesverwaltungsamt", "nw-detmold", "hb-senatorin-inneres", "hh-bis"] {
            assert!(!flagged.iter().any(|n| n.contains(slug)), "{slug} still carries a caveat");
        }
        for e in all.as_array().unwrap() {
            for c in e[1]["caveats"].as_array().into_iter().flatten() {
                assert!(matches!(c["severity"].as_str(), Some("info" | "warn")), "{}", e[0]);
                assert!(c["source"].as_str().is_some_and(|s| s.starts_with("override:")), "{}", e[0]);
                assert!(c["text_de"].as_str().is_some_and(|t| t.contains("vor dem Versand prüfen")), "{}", e[0]);
            }
        }
    }

    #[test]
    fn immigration_supervisors_are_sourced_complete_and_disjoint() {
        let all: Value = serde_json::from_str(include_str!("overrides.json")).unwrap();
        let mut areas: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut lands = std::collections::BTreeSet::new();
        for entry in all.as_array().unwrap() {
            let name = entry[0].as_str().unwrap();
            let o = &entry[1];
            let supervising = o["competences"].as_array().into_iter().flatten().any(|c| {
                c["kind"] == "auslaenderbehoerde" && c["rank"].as_i64().unwrap_or(0) > 0
            });
            if !supervising {
                continue;
            }
            assert_eq!(o["action"], "add_authority", "{name}");
            for k in ["reason", "source", "date", "expires"] {
                assert!(o[k].as_str().is_some_and(|v| !v.trim().is_empty()), "{name}: {k}");
            }
            assert!(o["source"].as_str().unwrap().starts_with("https://"), "{name}");
            assert!(o["date"].as_str().unwrap() < o["expires"].as_str().unwrap(), "{name}");
            let reason = o["reason"].as_str().unwrap();
            assert!(reason.contains('§') || reason.contains("Art."), "{name}: the reason names no norm");
            let a = &o["authority"];
            for k in ["name", "street", "plz", "city"] {
                assert!(a[k].as_str().is_some_and(|v| !v.is_empty()), "{name}: card {k}");
            }
            assert!(a["plz"].as_str().unwrap().len() == 5, "{name}: plz");
            assert!(
                a["street"].as_str().unwrap().chars().any(|c| c.is_ascii_digit()),
                "{name}: street without house number"
            );
            assert!(matches!(a["kind"].as_str(), Some("aufsichtsbehoerde" | "ministerium")), "{name}");
            for c in o["competences"].as_array().unwrap() {
                let kind = c["kind"].as_str().unwrap().to_owned();
                assert!(matches!(kind.as_str(), "auslaenderbehoerde" | "sozialamt"), "{name}");
                assert_eq!(c["rank"], 1, "{name}");
                let area = c["area"].as_str().unwrap().to_owned();
                let len = match c["level"].as_str().unwrap() {
                    "land" => 2,
                    "kreis" => 5,
                    other => panic!("{name}: level {other} would count as a parallel primary office"),
                };
                assert!(area.len() == len && area.chars().all(|d| d.is_ascii_digit()), "{name}: {area}");
                if kind == "auslaenderbehoerde" {
                    lands.insert(area[..2].to_owned());
                }
                if let Some(prev) = areas.insert((kind.clone(), area.clone()), name.to_owned()) {
                    panic!("{kind} {area} is covered by {prev} and {name}");
                }
            }
        }
        // a Land covered as a whole must not also be covered per Kreis
        for ((kind, area), name) in &areas {
            if area.len() == 5 {
                assert!(!areas.contains_key(&(kind.clone(), area[..2].to_owned())), "{area} ({name}) overlaps its Land");
            }
        }
        // every Land
        let expected: Vec<String> = ["01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13", "14", "15", "16"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(lands.into_iter().collect::<Vec<_>>(), expected);
    }
}
