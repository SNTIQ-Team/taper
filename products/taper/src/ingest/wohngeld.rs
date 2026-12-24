//! Wohngeld offices from the `pvog-wohngeld` snapshot (acquire/wohngeld.rs): for every Gemeinde the
//! units the PVOG relates to the exact Wohngeld service (LeiKa 99107023037000, Berlin also
//! 11107023037900) with role 01 (zuständige Stelle und Ansprechpunkt) or 02 (zuständige Stelle).
//! Role 03 alone (Ansprechpunkt) never makes an office competent. Units titled only as BAföG /
//! Ausbildungsförderung are left out (the research run found Erfurt's relation pointing to one).
//! Gemeinden already covered by an earlier wohngeldstelle row (BayernPortal) keep that answer;
//! Berlin and Hamburg are answered by the district model (address → Bezirk).
use super::*;
use rusqlite::OptionalExtension;
use std::collections::HashMap;
pub(super) fn load(db: &Connection, path: &Path, has_destatis: bool) -> Result<Value> {
    let date = day(path)?.to_owned();
    let mut units: HashMap<String, Value> = HashMap::new();
    stream(&path.join("units.jsonl"), |u| {
        units.insert(s(&u, "oe_id").to_owned(), u["detail"].clone());
        Ok(())
    })?;
    let unrelated = regex::Regex::new(r"(?i)bafög|ausbildungsförderung")?;
    let (mut rows, mut gemeinden, mut contact_only, mut covered) = (0, 0, 0, 0);
    let mut seen = std::collections::HashSet::new();
    stream(&path.join("wohngeld.jsonl"), |r| {
        let ags = s(&r, "ags").to_owned();
        let ars = s(&r, "ars");
        geo::check_region(&ags, ars)?;
        anyhow::ensure!(seen.insert(ags.clone()), "duplicate Wohngeld AGS {ags}");
        // The ARS identifies the municipal association used to separate intake
        // from decision. An OpenPLZ placeholder cannot stand in for the query key.
        if has_destatis {
            let current: String = db.prepare_cached("SELECT ars FROM gemeinde WHERE ags=?")?
                .query_row([&ags], |row| row.get(0))?;
            anyhow::ensure!(current == ars, "Wohngeld ARS {ars} disagrees with register {current} for {ags}");
        } else {
            let n = db.prepare_cached("UPDATE gemeinde SET ars=? WHERE ags=?")?.execute([ars, &ags])?;
            anyhow::ensure!(n == 1, "Wohngeld AGS {ags} missing from geography");
        }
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
                Some(id) => {
                    exec(db, "UPDATE authority SET valid_to=NULL WHERE id=? AND valid_to IS NOT NULL", &[json!(id)])?;
                    id
                }
                None => {
                    let id = pvog::card(db, oe, d, &date)?;
                    exec(db, "UPDATE authority SET kind='wohngeldstelle',source_url=? WHERE id=?",
                         &[json!(format!("https://pvog.fitko.net/suchdienst/api/v5/organisationunits/detail?q={oe}")), json!(id)])?;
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
    overrides::classify_landratsamt(db)?;
    Ok(json!({"rows":rows,"gemeinden":gemeinden,"contact_only":contact_only,"kept_earlier_rows":covered}))
}

/// In June the BayernPortal took the place of fourteen Landratsämter for other matters and their cards were
/// closed. For Wohngeld they still are the office: 316 municipalities had one that nobody could see.
#[test]
fn a_card_that_was_closed_is_open_again_for_wohngeld() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES ('09176111','091760111111','09176','Adelschlag','Adelschlag','adelschlag'),('09476145','094760145145','09476','Kronach','Kronach','kronach');
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at,valid_to) VALUES (7,'sonstige','Landratsamt Eichstätt - Soziale Leistungen','x','pvog','x','2026-12-23'),(8,'sonstige','Landratsamt Kronach','x','pvog','x','2026-12-23');
        INSERT INTO authority_external_id VALUES (7,'pvog_oe','A'),(8,'pvog_oe','B');").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("2026-12-02");
    fs::create_dir(&path).unwrap();
    let unit = |oe: &str, title: &str| json!({"oe_id":oe,"detail":{"title":title}}).to_string();
    let row = |ags: &str, ars: &str, oe: &str| json!({"ags":ags,"ars":ars,"relations":[{"oe_id":oe,"lb_id":"L1.LB.1","role":{"code":"01"}}]}).to_string();
    fs::write(path.join("units.jsonl"), [unit("A", "Landratsamt Eichstätt - Soziale Leistungen"), unit("B", "Landratsamt Kronach")].join("\n")).unwrap();
    fs::write(path.join("wohngeld.jsonl"), [row("09176111", "091760111111", "A"), row("09476145", "094760145145", "B")].join("\n")).unwrap();
    load(&db, &path, true).unwrap();
    let open: Vec<(i64, String)> = db.prepare("SELECT a.id,a.kind FROM competence c JOIN authority a ON a.id=c.authority_id WHERE c.kind='wohngeldstelle' AND a.valid_to IS NULL ORDER BY 1").unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(open, [(7, "sonstige".to_owned()), (8, "landratsamt".to_owned())]);
}

/// The portal keeps the house number in a field of its own: 1,111 offices stood with the street alone, and
/// none had its fax number.
#[test]
fn the_card_keeps_house_number_and_fax() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES ('05154008','051540008008','05154','Emmerich','Emmerich','emmerich'),('01001000','010010000000','01001','Flensburg','Flensburg','flensburg');").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("2026-12-02");
    fs::create_dir(&path).unwrap();
    let unit = |oe: &str, street: &str, number: Value| json!({"oe_id":oe,"detail":{"title":oe,"location":{"addresses":[{"type":"Hausanschrift","street":street,"houseNumber":number,"zip":"46446","city":"Emmerich"}],
        "communications":[{"code":"04","name":"Fax","value":"02822 75-1"},{"code":"02","name":"Telefon Festnetz","value":"02822 75-0"}]}}}).to_string();
    let row = |ags: &str, ars: &str, oe: &str| json!({"ags":ags,"ars":ars,"relations":[{"oe_id":oe,"lb_id":"L1.LB.1","role":{"code":"02"}}]}).to_string();
    fs::write(path.join("units.jsonl"), [unit("A", "Geistmarkt", json!("1")), unit("B", "Rathausplatz 1", json!("1"))].join("\n")).unwrap();
    fs::write(path.join("wohngeld.jsonl"), [row("05154008", "051540008008", "A"), row("01001000", "010010000000", "B")].join("\n")).unwrap();
    load(&db, &path, true).unwrap();
    let streets: Vec<String> = db.prepare("SELECT street FROM authority ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(streets, ["Geistmarkt 1", "Rathausplatz 1"]);
    let contacts: (String, Option<String>, Option<String>) = db
        .query_row("SELECT kind,phone,fax FROM authority WHERE name='A'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    assert_eq!(contacts, ("wohngeldstelle".into(), Some("02822 75-0".into()), Some("02822 75-1".into())));
}
