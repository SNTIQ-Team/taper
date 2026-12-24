//! What the PVOG says today about offices it named months ago (acquire/refresh.rs). An office it no longer names for
//! its task gives way to the one it names, unless that one fits the task less. A field of a card is renewed only
//! where it still reads as the portal had it then: what was corrected since stays.
use super::{day, exec, pvog, pvog_local as local, s, stream, verified};
use crate::store::normalize;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

type Records = BTreeMap<String, Value>;

fn records(path: &Path) -> Result<Records> {
    let mut all = Records::new();
    stream(&path.join("units.jsonl"), |mut r| {
        let oe = s(&r, "oe_id").to_owned();
        let detail = r.get_mut("detail").context("missing PVOG detail")?.take();
        // A missing property is not the explicit null written after a 404.
        // A title-only fallback in a relations snapshot has no detail id.
        ensure!(!oe.trim().is_empty() && (detail.is_null() || detail.is_object())
            && detail.get("id").is_none_or(|id| id == &oe),
            "invalid PVOG record for {oe}");
        ensure!(all.insert(oe.clone(), detail).is_none(), "duplicate PVOG unit {oe}");
        Ok(())
    })?;
    Ok(all)
}
/// An office found by the search of June, or by the search for Wohngeld: not by the exact service of today.
const EARLIER: &str = "c.source='pvog' AND c.rank=0 AND c.level='gemeinde' AND coalesce(c.derivation,'') NOT LIKE '%pvog_local_service%' AND coalesce(c.derivation,'') NOT LIKE '%pvog_domestic_id%'";

fn check_place(db: &Connection, ags: &str, ars: &str) -> Result<()> {
    super::geo::check_region(ags, ars)?;
    ensure!(db.prepare_cached("SELECT 1 FROM gemeinde WHERE ags=? AND ars=?")?.exists([ags, ars])?,
        "PVOG regional key {ars} disagrees with the register for {ags}");
    Ok(())
}

/// A new service can name an existing office. The new date belongs to that
/// service and that municipality only. A matching title proves neither.
fn renew(db: &Connection, ags: &str, ars: &str, kind: &str, unit: &Value, date: &str) -> Result<()> {
    let (oe, service) = (s(unit, "oe"), s(unit, "service"));
    let old = db.prepare_cached(&format!(
        "SELECT c.authority_id,coalesce(c.source_ref,'') FROM competence c
         JOIN authority_external_id e ON e.authority_id=c.authority_id AND e.scheme='pvog_oe'
         JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
         WHERE {EARLIER} AND c.area=? AND c.kind=? AND e.value=? ORDER BY 1"
    ))?.query_map([ags, kind, oe], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, previous) in old {
        db.prepare_cached(
            "UPDATE competence SET observed_on=?6,source_ref=?7,source_url=?8,
             derivation=?9 || CASE WHEN instr(derivation,'office_identity_merged_by_name')>0 THEN ';office_identity_merged_by_name' ELSE '' END
                           || CASE WHEN kind=?3 THEN '' ELSE ';benefit_kind_from_register_office' END
             WHERE authority_id=?1 AND level='gemeinde' AND area=?2 AND rank=0 AND source='pvog'
             AND (kind=?3 OR (kind GLOB ?5 AND coalesce(source_ref,'')=?4 AND derivation LIKE '%benefit_kind_from_register_office%'))",
        )?.execute(params![id, ags, kind, previous, super::benefits::derived_kinds(kind), date,
            format!("{service}@{ars}"), local::titles_url(ars, service), local::METHOD])?;
    }
    Ok(())
}

/// For example, in Cham one local department and two state reception units share
/// the same service. A generic Sozialwesen search hit from a different service
/// of the same Landratsamt does not outweigh its uniquely named local unit.
fn exact_bavarian_service(kind: &str, name: &str, old: &str, units: &[Value]) -> bool {
    let Some(body) = name.strip_suffix(" - Sozialwesen") else { return false };
    if kind != "asylblg_behoerde" || !body.starts_with("Landratsamt ")
        || !old.starts_with("L100042.LB.") || old.starts_with("L100042.LB.26624@")
    {
        return false;
    }
    let mut offices = units.iter().filter(|u| local::responsible(kind, u));
    let Some(one) = offices.next() else { return false };
    one["service"] == "L100042.LB.26624" && one["leika"] == "99107029017000"
        && s(one, "title").split_once(" - ").is_some_and(|(root, _)| root == body)
        && offices.next().is_none()
}

/// A PVOG detail can point to the very department in the BayernPortal organigram.
/// Keep its public card, but do not conflate branches sharing a parent URL.
fn bavarian_card(db: &Connection, kind: &str, ags: &str, oe: &str, record: &Value) -> Result<Option<i64>> {
    if kind != "asylblg_behoerde" || !ags.starts_with("09") || !oe.starts_with("L100042.OE.")
        || oe.contains('_') || record["id"] != oe {
        return Ok(None);
    }
    let location = &record["location"];
    let links = location["communications"].as_array().into_iter().flatten()
        .filter(|c| c["code"] == "07")
        .filter_map(|c| s(c,"value").strip_prefix("https://www.bayernportal.de/dokumente/behoerde/"))
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .collect::<BTreeSet<_>>();
    if links.len() != 1 { return Ok(None); }
    let matches = db.prepare_cached(
        "SELECT a.id,a.plz FROM authority a JOIN authority_external_id e ON e.authority_id=a.id
         JOIN competence c ON c.authority_id=a.id AND c.level='kreis' AND c.rank=0 AND c.source='bayernportal'
         WHERE e.scheme='bayernportal_oe' AND e.value=? AND a.source='bayernportal' AND a.valid_to IS NULL
         AND a.name=? AND a.plz IS NOT NULL AND c.area=? AND c.kind=?
         AND NOT EXISTS (SELECT 1 FROM authority_external_id x WHERE x.authority_id=a.id AND x.scheme='pvog_oe')"
    )?.query_map(params![links.first(), pvog::title(record), &ags[..5], kind],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let [(id, zip)] = matches.as_slice() else { return Ok(None) };
    if zip.len() != 5 || !location["addresses"].as_array().into_iter().flatten().any(|a| a["zip"] == *zip) {
        return Ok(None);
    }
    db.execute("INSERT INTO authority_external_id VALUES (?,'pvog_oe',?)", params![id,oe])?;
    Ok(Some(*id))
}

/// A current service observation for one municipality says nothing about its
/// neighbours. Only supersede the district's name-based classification if the
/// same department has a direct service observation in *every* inhabited town.
fn supersede_classification(db: &Connection, date: &str) -> Result<usize> {
    Ok(db.execute(
        "WITH covered(area,kind) AS MATERIALIZED (
           SELECT d.area,d.kind
           FROM competence d JOIN authority a ON a.id=d.authority_id AND a.valid_to IS NULL
           JOIN gemeinde g ON g.kreis_ags=d.area AND coalesce(g.kind,'') NOT LIKE '%(unbewohnt)%'
           LEFT JOIN competence c ON c.level='gemeinde' AND c.area=g.ags AND c.authority_id=d.authority_id
             AND c.kind=d.kind AND c.rank=0 AND c.conditions IS NULL AND c.source='pvog' AND c.observed_on=?1
             AND c.source_ref='L100042.LB.26624@'||g.ars AND c.derivation LIKE 'pvog_local_service%'
           WHERE d.level='kreis' AND d.area LIKE '09%' AND d.rank=0 AND d.conditions IS NULL AND d.source='bayernportal'
             AND d.kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog')
             AND d.derivation LIKE 'bayernportal_department_name_classification%'
           GROUP BY d.area,d.kind,d.authority_id HAVING count(c.authority_id)=count(*)
         )
         DELETE FROM competence WHERE level='kreis' AND rank=0 AND conditions IS NULL AND source='bayernportal'
         AND derivation LIKE 'bayernportal_department_name_classification%'
         AND (area,kind) IN (SELECT area,kind FROM covered)", [date])?)
}

// A retired unit can return in a local service query even though it was
// outside the active-office contact refresh. Only the exact department may
// regain its number. A title-only fallback cannot establish that identity.
fn existing_card(
    db: &Connection,
    unit: &Value,
    details: &Records,
    observed: &Records,
    returning: &mut Records,
) -> Result<Option<i64>> {
    let oe = s(unit, "oe");
    let matches = db
        .prepare_cached(
            "SELECT a.id,a.valid_to IS NULL,a.name,a.source FROM authority a
             JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='pvog_oe'
             WHERE e.value=? ORDER BY a.valid_to IS NULL DESC,a.id DESC LIMIT 2",
        )?
        .query_map([oe], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some((id, true, ..)) = matches.first() {
        return Ok(Some(*id));
    }
    let [(id, false, prior, source)] = matches.as_slice() else {
        return Ok(None);
    };
    let Some(detail) = observed.get(oe).or_else(|| details.get(oe)) else {
        return Ok(None);
    };
    let title = pvog::title(detail);
    if source != "pvog"
        || detail["id"] != oe
        || title == "?"
        || title != s(unit, "title")
        || !(prior == title || prior.ends_with(&format!(" - {title}")))
    {
        return Ok(None);
    }
    db.execute("UPDATE authority SET valid_to=NULL WHERE id=?", [id])?;
    if !observed.contains_key(oe) {
        returning.insert(oe.to_owned(), detail.clone());
    }
    Ok(Some(*id))
}

/// Number of reassigned tasks and changed contacts outside the active-office refresh.
fn relations(db: &Connection, path: &Path, observed: &Records, stamp: &str) -> Result<(usize, usize)> {
    let date = day(path)?;
    verified(path, "pvog-relations", &["local.jsonl", "confirmed.jsonl", "units.jsonl", "http-requests.jsonl"])?;
    let details = records(path)?;
    stream(&path.join("confirmed.jsonl"), |r| {
        // Earlier collectors only recorded that a number occurred somewhere
        // in a reply. Keep the original evidence until the archive is replayed.
        if r.get("unit").is_none() && r.get("service").is_none() && r.get("ars").is_none() {
            return Ok(());
        }
        let (ags, ars, kind) = (s(&r, "ags"), s(&r, "ars"), s(&r, "kind"));
        let (service, unit) = (&r["service"], &r["unit"]);
        check_place(db, ags, ars)?;
        local::check_service(kind, ars, service)?;
        ensure!(local::responsible(kind, unit) && unit["oe"] == r["oe"] && !s(service,"id").is_empty()
            && unit["service"] == service["id"] && unit["leika"] == service["leika"],
            "invalid PVOG confirmation for {kind} in {ags}");
        renew(db, ags, ars, kind, unit, date)
    })?;
    let mut cards = HashMap::<String, i64>::new();
    let mut returning = Records::new();
    let mut new = BTreeMap::<i64, BTreeSet<String>>::new();
    let mut left = BTreeSet::new();
    let mut moved = 0;
    let mut places = BTreeSet::new();
    stream(&path.join("local.jsonl"), |row| {
        let (ags, ars, kind) = (s(&row, "ags"), s(&row, "ars"), s(&row, "kind"));
        ensure!(!local::services(kind).is_empty() && places.insert((kind.to_owned(), ags.to_owned())),
            "unknown or duplicate PVOG task for {kind} in {ags}");
        check_place(db, ags, ars)?;
        let services = row["services"].as_array().context("missing services")?;
        for service in services {
            local::check_service(kind, ars, service)?;
        }
        let units = row["units"].as_array().context("missing units")?;
        for unit in units {
            ensure!(!s(unit, "service").is_empty() && services.iter().any(|d|
                d["id"] == unit["service"] && d["leika"] == unit["leika"]),
                "unit without its service for {kind} in {ags}");
            if local::responsible(kind, unit) {
                renew(db, ags, ars, kind, unit, date)?;
            }
        }
        let offices: Vec<(i64, String, String, String)> = db
            .prepare_cached(&format!(
                "SELECT c.authority_id,e.value,a.name,coalesce(c.source_ref,'') FROM competence c JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
                 JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='pvog_oe' WHERE {EARLIER} AND c.area=? AND c.kind=? ORDER BY 1"
            ))?
            .query_map([ags, kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let chosen = local::offices(kind, units);
        let fit = chosen.first().map(|u| local::fit(kind, s(u, "title")));
        let mut changed = false;
        for (id, oe, name, reference) in &offices {
            let gone = observed.get(oe).is_some_and(Value::is_null);
            let better = fit.is_some_and(|f| f <= local::fit(kind, name)
                || exact_bavarian_service(kind, name, reference, units));
            if units.iter().any(|u| s(u, "oe") == oe) || !gone && !better {
                continue;
            }
            db.prepare_cached(
                "DELETE FROM competence WHERE authority_id=?1 AND level='gemeinde' AND area=?2 AND rank=0 AND source='pvog'
                 AND (kind=?3 OR (kind GLOB ?5 AND coalesce(source_ref,'')=?4 AND derivation LIKE '%benefit_kind_from_register_office%'))",
            )?
            .execute(params![id, ags, kind, reference, super::benefits::derived_kinds(kind)])?;
            left.insert(*id);
            changed = true;
        }
        if !changed {
            return Ok(());
        }
        moved += 1;
        if let Some(text) = local::note(kind, &chosen, units) {
            exec(db, "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('gemeinde',?,?,'info',?,'pvog')", &[json!(ags), json!(kind), json!(text)])?;
        }
        for unit in chosen {
            let (oe, service) = (s(unit, "oe"), s(unit, "service"));
            // A newer public card of this unit may serve other towns. Keep this town's
            // own card if it already has the assignment, even after a cache hit elsewhere.
            if db.prepare_cached(
                "SELECT 1 FROM competence c JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
                 JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='pvog_oe'
                 WHERE c.level='gemeinde' AND c.rank=0 AND c.area=? AND c.kind=? AND e.value=?",
            )?.exists([ags, kind, oe])? {
                continue;
            }
            let id = match cards.get(oe) {
                Some(id) => *id,
                None => {
                    let id = match existing_card(db, unit, &details, observed, &mut returning)? {
                        Some(id) => id,
                        None => {
                            let detail = details.get(oe).with_context(|| format!("no record of {oe}"))?;
                            if let Some(id) = bavarian_card(db, kind, ags, oe, detail)? {
                                id
                            } else {
                                let id = pvog::card(db, oe, detail, date)?;
                                new.insert(id, BTreeSet::new());
                                id
                            }
                        }
                    };
                    cards.insert(oe.to_owned(), id);
                    id
                }
            };
            if let Some(kinds) = new.get_mut(&id) {
                kinds.insert(kind.to_owned());
            }
            pvog::add_assignment(db, id, kind, "gemeinde", ags, 0, local::evidence(&format!("{service}@{ars}"), &local::titles_url(ars, service), date))?;
        }
        Ok(())
    })?;
    for (id, kinds) in new.iter().filter(|(_, kinds)| kinds.len() == 1) {
        exec(db, "UPDATE authority SET kind=? WHERE id=?", &[json!(kinds.first()), json!(id)])?;
    }
    super::benefits::derive(db, Some(local::METHOD))?;
    supersede_classification(db, date)?;
    pvog::retire_unused(db, &left.into_iter().collect::<Vec<_>>(), stamp)?;
    let (renewed, _) = contacts(db, path, &returning)?;
    Ok((moved, renewed))
}

/// Returns how many cards changed and how many units are gone but still answer for a place.
fn contacts(db: &Connection, path: &Path, records: &Records) -> Result<(usize, usize)> {
    let date = day(path)?;
    let (mut changed, mut gone) = (0, 0);
    let names = pvog::CONTACTS.join(",");
    for (oe, record) in records {
        let cards: Vec<i64> = db
            .prepare_cached("SELECT a.id FROM authority a JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='pvog_oe' AND e.value=? JOIN temp.pvog_read t ON t.id=a.id WHERE a.valid_to IS NULL ORDER BY 1")?
            .query_map([oe], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in cards {
            if record.is_null() {
                gone += 1;
                let shown = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")?.format("%d.%m.%Y");
                exec(db, "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,NULL,'warn',?,'https://pvog.fitko.net/')",
                    &[json!(id.to_string()), json!(format!("Das Verwaltungsportal führt diese Stelle nicht mehr (abgefragt am {shown}). Name, Anschrift und Kontakt können veraltet sein. Bitte vor dem Versand prüfen."))])?;
                continue;
            }
            let read = |table: &str| -> Result<Vec<rusqlite::types::Value>> {
                Ok(db.prepare_cached(&format!("SELECT name,{names} FROM {table} WHERE id=?"))?.query_row([id], |r| (0..=pvog::CONTACTS.len()).map(|i| r.get(i)).collect())?)
            };
            let (then, now) = (read("temp.pvog_read")?, read("main.authority")?);
            let today = pvog::contact_fields(record);
            // A record without any contact or address says nothing against the one we have.
            let silent = |group: &[&str]| pvog::CONTACTS.iter().zip(&today).filter(|(c, _)| group.contains(c)).all(|(_, v)| v.is_null() || v == "");
            let kept: Vec<&str> = [&["street", "plz", "city"][..], &["phone", "fax", "email"], &["postal_address"], &["web"], &["hours"], &["lat", "lon"]].into_iter().filter(|g| silent(g)).flatten().copied().collect();
            let mut touched = false;
            for (i, column) in pvog::CONTACTS.iter().enumerate() {
                let value = super::sqlv(&today[i]);
                if now[i + 1] == then[i + 1] && now[i + 1] != value && !kept.contains(column) {
                    // PVOG sends coordinates as strings. Compare with the column's SQLite
                    // affinity so an unchanged REAL is counted only if its value changes.
                    touched |= db.prepare_cached(&format!("UPDATE authority SET {column}=?1 WHERE id=?2 AND {column} IS NOT ?1"))?
                        .execute(params![value, id])? != 0;
                }
            }
            let title = pvog::title(record);
            if let (rusqlite::types::Value::Text(then), true) = (&then[0], now[0] == then[0]) {
                // Some portals have only dropped the body before the name of the unit.
                if then != title && title != "?" && !normalize(&then.replace(',', " ")).ends_with(&normalize(&title.replace(',', " "))) {
                    db.prepare_cached("UPDATE authority SET name=?,name_norm=? WHERE id=?")?.execute(params![title, normalize(title), id])?;
                    touched = true;
                }
            }
            exec(db, "UPDATE authority SET fetched_at=?,source_updated_at=? WHERE id=?", &[json!(date), record["lastUpdate"].clone(), json!(id)])?;
            changed += usize::from(touched);
        }
    }
    Ok((changed, gone))
}
pub(super) fn load(db: &Connection, contacts_dir: &Path, relations_dir: Option<&Path>, stamp: &str) -> Result<(Value, BTreeSet<String>)> {
    verified(contacts_dir, "pvog-contacts", &["units.jsonl", "http-requests.jsonl"])?;
    let today = records(contacts_dir)?;
    let moved = relations_dir.map(|dir| relations(db, dir, &today, stamp)).transpose()?;
    let (changed, gone) = contacts(db, contacts_dir, &today)?;
    let changed = changed + moved.map_or(0, |(_, renewed)| renewed);
    let moved = moved.map(|(count, _)| count);
    let withdrawn = today.into_iter().filter_map(|(oe, record)| record.is_null().then_some(oe)).collect();
    Ok((json!({"moved":moved,"cards_changed":changed,"units_gone":gone}), withdrawn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::write_receipt;
    use rusqlite::OptionalExtension;
    use std::fs;

    fn record(title: &str, street: &str, phone: &str, mail: &str) -> Value {
        json!({"title":title,"lastUpdate":"2026-12-23","location":{"addresses":[{"type":"Hausanschrift","street":street,"houseNumber":"1","zip":"27798","city":"Hude"}],
            "communications":[{"code":"02","value":phone},{"code":"01","value":mail}]}})
    }
    fn write(dir: &Path, files: &[(&str, Vec<Value>)], source: &str) {
        fs::create_dir_all(dir).unwrap();
        for (name, rows) in files {
            fs::write(dir.join(name), rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
        }
        fs::write(dir.join("http-requests.jsonl"), "").unwrap();
        write_receipt(dir, source);
    }

    #[test]
    fn a_bavarian_service_takes_precedence_over_a_broad_search_only_in_its_own_office() {
        let unit = json!({"title":"Landratsamt Cham - Ausländerwesen","oe":"L100042.OE.53347",
            "service":"L100042.LB.26624","leika":"99107029017000","role":"01","public":true,"conditions":0});
        let broad = "L100042.LB.26493@093720112112";
        let earlier = "Landratsamt Cham - Sozialwesen";
        let replaces = |old, name, rows: &[Value]| {
            exact_bavarian_service("asylblg_behoerde", name, old, rows)
        };
        assert!(replaces(broad, earlier, std::slice::from_ref(&unit)));
        assert!(!replaces(broad, "Landratsamt Hof - Sozialwesen", std::slice::from_ref(&unit)));
        assert!(!replaces(broad, "Landratsamt Cham - Asylbewerberleistungen", std::slice::from_ref(&unit)));
        assert!(!replaces("L100042.LB.26624@093720112112", earlier, std::slice::from_ref(&unit)));
        let mut other = unit.clone();
        other["oe"] = json!("L100042.OE.2");
        assert!(!replaces(broad, earlier, &[unit,other.clone()]));
        other["role"] = json!("03");
        assert!(!replaces(broad, earlier, &[other]));
    }

    #[test]
    fn a_portal_link_requires_a_unique_unclaimed_department_in_the_same_district() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at,plz)
              VALUES(1,'asylblg_behoerde','Landratsamt Neustadt - Asylbewerberleistungen','x','bayernportal','2026-06-11','91413');
            INSERT INTO authority_external_id VALUES (1,'bayernportal_oe','499968500679');
            INSERT INTO competence(authority_id,kind,level,area,rank,source,derivation) VALUES
              (1,'asylblg_behoerde','kreis','09575',0,'bayernportal','bayernportal_department_name_classification');").unwrap();
        let detail = json!({"id":"L100042.OE.40399","title":"Landratsamt Neustadt - Asylbewerberleistungen",
            "location":{"addresses":[{"zip":"91413"}],"communications":[{"code":"07","value":"https://www.bayernportal.de/dokumente/behoerde/499968500679"}]}});
        let find = |ags, oe, d: &Value| bavarian_card(&db, "asylblg_behoerde", ags, oe, d).unwrap();
        let (place, oe) = ("09575112", "L100042.OE.40399");
        assert_eq!(find("09573111",oe,&detail), None);
        let mut changed = detail.clone();
        changed["location"]["addresses"][0]["zip"] = json!("99999");
        assert_eq!(find(place,oe,&changed), None);
        changed = detail.clone();
        changed["title"] = json!("Andere Dienststelle");
        assert_eq!(find(place,oe,&changed), None);
        changed = detail.clone();
        changed["location"]["communications"][0]["value"] = json!("https://example.org/dokumente/behoerde/499968500679");
        assert_eq!(find(place,oe,&changed), None);
        assert_eq!(find(place,oe,&detail), Some(1));
        changed = detail;
        changed["id"] = json!("L100042.OE.2");
        assert_eq!(find(place,"L100042.OE.2",&changed), None);
    }

    #[test]
    fn a_partial_district_or_a_conditional_route_does_not_replace_the_organigram() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
                ('09779111','097795722111','09779','a','a','a'),('09779112','097795722112','09779','b','b','b');
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES
                (1,'asylblg_behoerde','Team 503','a','bayernportal','2026-06-11'),
                (2,'asylblg_behoerde','Team 210','b','bayernportal','2026-06-11');
            INSERT INTO competence(authority_id,kind,level,area,rank,source,derivation) VALUES
                (1,'asylblg_behoerde','kreis','09779',0,'bayernportal','bayernportal_department_name_classification'),
                (2,'asylblg_behoerde','kreis','09779',0,'bayernportal','bayernportal_department_name_classification'),
                (2,'asylblg_aufnahme','kreis','09779',0,'override','state_reception');").unwrap();
        let date = "2026-12-23";
        let add = |ags: &str, ars: &str| {
            pvog::add_assignment(&db, 1, "asylblg_behoerde", "gemeinde", ags, 0,
                local::evidence(&format!("L100042.LB.26624@{ars}"), "https://pvog.fitko.net/", date)).unwrap()
        };
        add("09779111", "097795722111");
        assert_eq!(supersede_classification(&db, date).unwrap(), 0);
        add("09779112", "097795722112");
        db.execute("UPDATE competence SET conditions='{}' WHERE area='09779112'", []).unwrap();
        assert_eq!(supersede_classification(&db, date).unwrap(), 0);
        db.execute("UPDATE competence SET conditions=NULL WHERE area='09779112'", []).unwrap();
        assert_eq!(supersede_classification(&db, "2026-12-24").unwrap(), 0);
        assert_eq!(supersede_classification(&db, date).unwrap(), 2);
        assert_eq!(db.query_row("SELECT count(*) FROM competence WHERE kind='asylblg_aufnahme'", [], |r| r.get::<_,i64>(0)).unwrap(),1);
    }

    #[test]
    fn a_bad_contact_cannot_silently_change_or_retire_another_unit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-12-23");
        let good = json!({"oe_id":"L1.OE.1","detail":{"id":"L1.OE.1","title":"Stadt X"}});
        for rows in [
            vec![json!({"oe_id":"L1.OE.1","detail":{"id":"L1.OE.2"}})],
            vec![json!({"oe_id":"L1.OE.1"})],
            vec![json!({"oe_id":"L1.OE.1","detail":false})],
            vec![json!({"oe_id":"","detail":null})],
            vec![good.clone(),json!({"oe_id":"L1.OE.1","detail":null})],
        ] {
            write(&path, &[("units.jsonl", rows)], "pvog-contacts");
            assert!(records(&path).is_err());
        }
        write(&path, &[("units.jsonl", vec![good,json!({"oe_id":"L1.OE.2","detail":null})])], "pvog-contacts");
        assert_eq!(records(&path).unwrap().len(), 2);
    }

    #[test]
    fn a_recheck_renews_only_the_observed_mandate_and_the_benefits_it_supports() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
                ('06633020','066330020020','06633','x','x','x'),('06633021','066330021021','06633','y','y','y');").unwrap();
        pvog::card(&db, "L1.OE.1", &json!({"title":"Soziales"}), "2026-06-10").unwrap();
        db.execute_batch("INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,observed_on,derivation) VALUES
            (1,'asylblg_behoerde','gemeinde','06633020',0,'pvog','old@1','2026-06-10','asylblg_title_filter'),
            (1,'asylblg_behoerde','gemeinde','06633021',0,'pvog','old@2','2026-06-10','asylblg_title_filter'),
            (1,'sozialamt','gemeinde','06633020',0,'pvog','old@1','2026-06-10',NULL);").unwrap();
        crate::ingest::benefits::derive(&db, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-12-23");
        let proof = json!({"ags":"06633020","ars":"066330020020","kind":"asylblg_behoerde","oe":"L1.OE.1",
            "service":{"id":"L1.LB.9","leika":"99107029017000","queried_ars":"066330020020","statewide":false},
            "unit":{"oe":"L1.OE.1","title":"Soziales","role":"02","public":true,
                "conditions":0,"service":"L1.LB.9","leika":"99107029017000"}});
        let check = |rows| {
            write(&path, &[("local.jsonl",vec![]), ("confirmed.jsonl",rows), ("units.jsonl",vec![])], "pvog-relations");
            relations(&db, &path, &Records::new(), "2026-12-23")
        };
        let legacy = json!({"ags":"06633021","kind":"asylblg_behoerde","oe":"L1.OE.1"});
        check(vec![proof.clone(), legacy]).unwrap();
        let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM competence WHERE observed_on='2026-12-23' AND source_ref='L1.LB.9@066330020020'
            AND source_url LIKE '%?ars=066330020020&lbId=L1.LB.9' AND kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog')"), 3);
        assert_eq!(count("SELECT count(*) FROM competence WHERE observed_on='2026-12-23'"), 3);
        for (field, invalid) in [("role",json!("03")),("public",json!(false)),("conditions",json!(1)),
                                 ("oe",json!("L1.OE.2")),("service",json!("L1.LB.8")),("leika",json!("99115005104000"))] {
            let mut bad = proof.clone();
            bad["unit"][field] = invalid;
            assert!(check(vec![bad]).is_err(), "{field}");
        }
        let mut other_place = proof;
        other_place["ars"] = json!("066335001020");
        other_place["service"]["queried_ars"] = other_place["ars"].clone();
        assert!(check(vec![other_place]).is_err());
        let row = json!({"ags":"06633020","ars":"066330020020","kind":"asylblg_behoerde","services":[],"units":[]});
        for rows in [
            vec![row.clone(), row],
            vec![json!({"ags":"06633020","ars":"066330020020","kind":"unknown","services":[],"units":[]})],
        ] {
            write(&path, &[("local.jsonl",rows), ("confirmed.jsonl",vec![]), ("units.jsonl",vec![])], "pvog-relations");
            assert!(relations(&db, &path, &Records::new(), "2026-12-23").is_err());
        }
    }

    #[test]
    fn a_returning_department_needs_current_identity_and_its_own_contact_fields() {
        for (prior, full_id, one_only, same) in [
            ("Stadt X - Standesamt", true, true, true),
            ("Stadt X - Standesamt", false, true, false),
            ("Stadt X - Gewerbeamt", true, true, false),
            ("Stadt X - Standesamt", true, false, false),
        ] {
            let db = Connection::open_in_memory().unwrap();
            db.execute_batch(include_str!("schema.sql")).unwrap();
            db.execute_batch("PRAGMA foreign_keys=OFF;
                INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
                    ('03458013','034580013013','03458','x','x','x');").unwrap();
            let old = record(prior, "Alt", "0123 456", "old@example.org");
            pvog::card(&db, "L1.OE.1", &old, "2026-06-10").unwrap();
            if !one_only {
                pvog::card(&db, "L1.OE.1", &old, "2026-06-10").unwrap();
            }
            db.execute_batch("UPDATE authority SET valid_to='2026-12-01',phone='0123 789'").unwrap();
            let gone = pvog::card(&db, "L1.OE.2", &json!({"title":"Kämmerei"}), "2026-06-10").unwrap();
            db.execute("INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref)
                 VALUES(?,'standesamt','gemeinde','03458013',0,'pvog','old')", [gone]).unwrap();
            let mut current = record("Standesamt", "Neu", "0123 888", "new@example.org");
            if full_id {
                current["id"] = json!("L1.OE.1");
            }
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("relations/2026-12-23");
            let c = dir.path().join("contacts/2026-12-23");
            let row = json!({"ags":"03458013","ars":"034580013013","kind":"standesamt",
                "services":[{"id":"L1.LB.1","leika":"99059001104000","queried_ars":"034580013013","statewide":false}],
                "units":[{"oe":"L1.OE.1","title":"Standesamt","role":"02","public":true,
                    "conditions":0,"service":"L1.LB.1","leika":"99059001104000"}]});
            write(&c, &[("units.jsonl",vec![json!({"oe_id":"L1.OE.2","detail":null})])], "pvog-contacts");
            write(&p, &[("local.jsonl",vec![row]), ("confirmed.jsonl",vec![]),
                ("units.jsonl",vec![json!({"oe_id":"L1.OE.1","detail":current})])], "pvog-relations");
            load(&db, &c, Some(&p), "2026-12-23T16:50:00Z").unwrap();
            let result = db.query_row("SELECT id,street,phone,email,fetched_at FROM authority a
                 JOIN competence c ON c.authority_id=a.id WHERE c.rank=0 AND a.valid_to IS NULL", [],
                 |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
                        r.get::<_,String>(3)?,r.get::<_,String>(4)?))).unwrap();
            assert_eq!(result.0, if same {1} else {gone+1});
            assert_eq!(result.1, "Neu 1");
            assert_eq!(result.2, if same {"0123 789"} else {"0123 888"});
            assert_eq!(result.3, "new@example.org");
            assert_eq!(result.4, "2026-12-23");
        }
    }

    #[test]
    fn coordinates_read_as_strings_do_not_count_as_edits_at_every_refresh() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        let mut detail = record("Standesamt", "Markt", "0441 20", "office@example.org");
        detail["location"]["addresses"][0]["geo"] = json!({"latitude":"53.1100","longitude":"8.45"});
        pvog::card(&db, "L1.OE.1", &detail, "2026-06-10").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-12-23");
        let refresh = |lat: &str| {
            let mut r = detail.clone();
            r["location"]["addresses"][0]["geo"]["latitude"] = json!(lat);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("units.jsonl"), json!({"oe_id":"L1.OE.1","detail":r}).to_string()).unwrap();
            contacts(&db, &path, &records(&path).unwrap()).unwrap()
        };
        assert_eq!(refresh("53.11"), (0, 0));
        assert_eq!(db.query_row("SELECT fetched_at FROM authority", [], |r| r.get::<_, String>(0)).unwrap(), "2026-12-23");
        assert_eq!(refresh("53.12"), (1, 0));
        assert_eq!(db.query_row("SELECT lat FROM authority", [], |r| r.get::<_, f64>(0)).unwrap(), 53.12);
    }

    // Two public cards for the same PVOG unit can serve different places. In Alterkülz the
    // exact service kept unit 22.2 and dropped 31.1. It must not import 22.2 a second time.
    #[test]
    fn a_replacement_already_in_the_town_keeps_its_local_card_and_benefits() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        for (oe, name) in [
            ("L1.OE.1", "Kreisverwaltung Rhein-Hunsrück-Kreis - 22.2 - Asylbewerberleistungen"),
            ("L1.OE.2", "31.1 - Asyl"),
            ("L1.OE.1", "22.2 - Asylbewerberleistungen"),
        ] {
            pvog::card(&db, oe, &json!({"title":name}), "2026-06-10").unwrap();
        }
        db.execute_batch("INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
            ('07140001','071405003001','07140','x','x','x'),('07140002','071405003002','07140','y','y','y');").unwrap();
        db.execute_batch("INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,derivation) VALUES
            (1,'asylblg_behoerde','gemeinde','07140001',0,'pvog','L1.LB.1@071405003001','asylblg_title_filter'),
            (2,'asylblg_behoerde','gemeinde','07140001',0,'pvog','L1.LB.2@071405003001','asylblg_title_filter'),
            (2,'sozialamt','gemeinde','07140001',0,'pvog','L1.LB.2@071405003001',NULL),
            (3,'asylblg_behoerde','gemeinde','07140002',0,'pvog','L1.LB.1@071405003002','pvog_local_service');").unwrap();
        crate::ingest::benefits::derive(&db, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-12-23");
        let row = json!({"ags":"07140001","ars":"071405003001","kind":"asylblg_behoerde",
            "services":[{"id":"L1.LB.1","leika":"99107029017000","queried_ars":"071405003001","statewide":false}],
            "units":[{"oe":"L1.OE.1","title":"22.2 - Asylbewerberleistungen","role":"02","public":true,
                "conditions":0,"service":"L1.LB.1","leika":"99107029017000"}]});
        write(&path, &[("local.jsonl",vec![row]), ("confirmed.jsonl",vec![]), ("units.jsonl",vec![])], "pvog-relations");
        relations(&db, &path, &Records::new(), "2026-12-23").unwrap();
        for kind in ["asylblg_behoerde", "asylblg_grund", "asylblg_analog"] {
            let rows = db.prepare("SELECT area,authority_id FROM competence WHERE kind=? ORDER BY 1,2").unwrap()
                .query_map([kind], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).unwrap()
                .collect::<rusqlite::Result<Vec<_>>>().unwrap();
            assert_eq!(rows, [("07140001".into(), 1), ("07140002".into(), 3)], "{kind}");
        }
        // The June keyword search can have used the same reference for two different tasks.
        assert_eq!(db.query_row("SELECT authority_id FROM competence WHERE kind='sgb12_kap4'", [], |r| r.get::<_, i64>(0)).optional().unwrap(), Some(2));
    }

    /// 1 Kämmerei as Standesamt, handed on. 2 Bürgerbüro with a new mail and a phone we corrected. 3 dissolved without
    /// a successor. 4 "Stadt X - Standesamt" is only "Standesamt" now. 5 a Standesamt whose service names a lesser unit.
    /// 6 the Hochbau as Sozialamt, whose benefits go with it.
    #[test]
    fn the_register_follows_the_portal_and_keeps_what_was_corrected() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        let old = [
            ("L1.OE.1", record("Kämmerei", "Alt", "1", "k@example.org")), ("L1.OE.2", record("Bürgerbüro", "Alt", "2", "alt@example.org")), ("L1.OE.3", record("Einwohnermeldeamt", "Alt", "3", "e@example.org")),
            ("L1.OE.4", record("Stadt X - Standesamt", "Alt", "4", "s@example.org")), ("L1.OE.5", record("Standesamt Hude", "Alt", "5", "h@example.org")), ("L1.OE.6", record("Fachdienst Hochbau", "Alt", "6", "b@example.org")),
        ];
        for (oe, r) in &old {
            pvog::card(&db, oe, r, "2026-06-10").unwrap();
        }
        db.execute_batch("UPDATE authority SET phone='0441 1' WHERE id=2;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
                ('03458010','034580010010','03458','a','a','a'),('03458011','034580011011','03458','b','b','b'),
                ('03458013','034580013013','03458','c','c','c'),('03458014','034580014014','03458','d','d','d'),
                ('05966028','059660028028','05966','e','e','e');
            INSERT INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,derivation) VALUES
                (1,'standesamt','gemeinde','03458013',0,'pvog','2026-06-10','L1.LB.1@034580013013',NULL),(2,'buergeramt','gemeinde','03458010',0,'pvog','2026-06-10','L1.LB.2@1',NULL),(3,'buergeramt','gemeinde','03458011',0,'pvog','2026-06-10','L1.LB.2@1',NULL),
                (4,'standesamt','gemeinde','03458014',0,'pvog','2026-06-10','L1.LB.1@1',NULL),(5,'standesamt','gemeinde','03458010',0,'pvog','2026-06-10','L1.LB.1@1',NULL),
                (6,'sozialamt','gemeinde','05966028',0,'pvog','2026-06-10','L1.LB.6@059660028028',NULL),(6,'sgb12_kap4','gemeinde','05966028',0,'pvog','2026-06-10','L1.LB.6@059660028028','benefit_kind_from_register_office'),
                (6,'sozialamt','gemeinde','05966099',0,'override','2026-06-10','x',NULL);").unwrap();
        let unit = |oe: &str, title: &str, key: &str| json!({"oe":oe,"title":title,"role":"02","public":true,"conditions":0,"service":"L1.LB.1","leika":key});
        let row = |ags: &str, ars: &str, kind: &str, key: &str, units: Vec<Value>| json!({"ags":ags,"ars":ars,"kind":kind,"services":[{"id":"L1.LB.1","leika":key,"queried_ars":ars,"statewide":false}],"units":units});
        let dir = tempfile::tempdir().unwrap();
        let (contacts_dir, relations_dir) = (dir.path().join("c/2026-12-23"), dir.path().join("r/2026-12-23"));
        let today = |oe: &str, r: Value| json!({"oe_id":oe,"detail":r});
        write(&contacts_dir, &[("units.jsonl", vec![
            today("L1.OE.1", old[0].1.clone()), today("L1.OE.2", record("Bürgerservice", "Neu", "22", "neu@example.org")), today("L1.OE.3", Value::Null),
            today("L1.OE.4", record("Standesamt", "Alt", "4", "s@example.org")), today("L1.OE.5", json!({"title":"Standesamt Hude","location":{}})), today("L1.OE.6", old[5].1.clone()),
        ])], "pvog-contacts");
        let (marriage, welfare, registration) = ("99059001104000", "99107012017000", "99115005104000");
        write(&relations_dir, &[
            ("confirmed.jsonl", vec![json!({"oe":"L1.OE.4","kind":"standesamt","ags":"03458014","ars":"034580014014",
                "service":{"id":"L1.LB.1","leika":marriage,"queried_ars":"034580014014","statewide":false},
                "unit":unit("L1.OE.4","Standesamt",marriage)})]),
            ("local.jsonl", vec![
                row("03458013", "034580013013", "standesamt", marriage, vec![unit("L1.OE.7", "Standesamt", marriage)]),
                row("03458010", "034580010010", "standesamt", marriage, vec![unit("L1.OE.8", "Fachbereich Bürgerdienste", marriage)]),
                row("03458011", "034580011011", "buergeramt", registration, vec![]),
                row("05966028", "059660028028", "sozialamt", welfare, vec![unit("L1.OE.9", "Fachdienst Soziales", welfare)]),
            ]),
            ("units.jsonl", vec![today("L1.OE.7", record("Standesamt", "Neu", "7", "n@example.org")), today("L1.OE.8", record("x", "x", "8", "x")), today("L1.OE.9", record("Fachdienst Soziales", "Neu", "9", "z@example.org"))]),
        ], "pvog-relations");
        load(&db, &contacts_dir, Some(&relations_dir), "2026-12-23T15:00:00+01:00").unwrap();

        let list = |sql: &str| db.prepare(sql).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        // The Bürgeramt of 03458011 is gone and nobody follows: a gap, for the law of the Land to fill.
        assert_eq!(list("SELECT kind||' '||area||' '||authority_id FROM competence WHERE kind IN ('standesamt','buergeramt','sozialamt') ORDER BY 1"),
            ["buergeramt 03458010 2", "sozialamt 05966028 8", "sozialamt 05966099 6", "standesamt 03458010 5", "standesamt 03458013 7", "standesamt 03458014 4"]);
        assert!(!list("SELECT kind||authority_id FROM competence WHERE area='05966028'").contains(&"sgb12_kap46".to_owned()));
        assert_eq!(list("SELECT id||' '||name||' '||street||' '||phone||' '||email FROM authority WHERE valid_to IS NULL ORDER BY id"), [
            "2 Bürgerservice Neu 1 0441 1 neu@example.org", "4 Stadt X - Standesamt Alt 1 4 s@example.org", "5 Standesamt Hude Alt 1 5 h@example.org", "6 Fachdienst Hochbau Alt 1 6 b@example.org", "7 Standesamt Neu 1 7 n@example.org", "8 Fachdienst Soziales Neu 1 9 z@example.org"]);
        assert_eq!(list("SELECT observed_on FROM competence WHERE authority_id=4"), ["2026-12-23"]);
        assert_eq!(list("SELECT fetched_at FROM authority WHERE id IN (2,4)"), ["2026-12-23", "2026-12-23"]);
    }
}
