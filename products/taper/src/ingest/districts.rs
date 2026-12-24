//! Address → Bezirk table for Berlin and Hamburg from the `districts` snapshot (see
//! acquire/districts.rs for sources and licences).
use super::*;
pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    stream(&path.join("districts.jsonl"), |r| {
        exec(db, "INSERT INTO address_district(city_ags,plz,street,hnr,bezirk) VALUES (?,?,?,?,?)",
             &[r["city_ags"].clone(), r["plz"].clone(), r["street"].clone(), r["hnr"].clone(), r["bezirk"].clone()])?;
        Ok(())
    })?;
    stream(&path.join("plz.jsonl"), |r| {
        exec(db, "INSERT INTO plz_district(city_ags,plz,bezirke) VALUES (?,?,?)",
             &[r["city_ags"].clone(), r["plz"].clone(), json!(r["bezirke"].to_string())])?;
        Ok(())
    })
}
/// The Sozialamt of Berlin and Hamburg is the office of the district, as for the chapters of the SGB XII. The
/// reviewed district offices left out Harburg, whose page could not be read then. Its card comes after all
/// others, so that they keep their numbers.
pub(super) fn sozialamt(db: &Connection, stamp: &str) -> Result<()> {
    const HARBURG: &str = "Bezirksamt Harburg - Fachamt Grundsicherung und Soziales";
    const RECORD: &str = "https://pvog.fitko.net/suchdienst/api/v5/organisationunits/detail?q=S100002.OE.0000007861-0000338619";
    const COLUMNS: &str = "level,area,rank,source,source_ref,derivation,review_due,supervision_type,legal_basis";
    db.execute(
        "INSERT INTO authority(kind,name,name_norm,street,plz,city,source,source_url,fetched_at)
         VALUES ('sozialamt',?1,?2,'Harburger Rathausforum 1','21073','Hamburg','override',?3,'2026-12-23')",
        [HARBURG, &crate::store::normalize(HARBURG), RECORD],
    )?;
    db.execute(
        &format!("INSERT INTO competence(authority_id,kind,observed_on,source_url,conditions,{COLUMNS})
                  SELECT ?1,kind,'2026-12-23',?2,'{{\"bezirk\":\"Harburg\"}}',{COLUMNS} FROM competence
                  WHERE source_ref='benefits:district-office' AND conditions='{{\"bezirk\":\"Altona\"}}'"),
        rusqlite::params![db.last_insert_rowid(), RECORD],
    )?;
    let whole_city = "kind='sozialamt' AND rank=0 AND level='gemeinde' AND area IN ('11000000','02000000')";
    let before: Vec<i64> = db
        .prepare(&format!("SELECT authority_id FROM competence WHERE {whole_city}"))?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    db.execute(&format!("DELETE FROM competence WHERE {whole_city}"), [])?;
    db.execute(
        &format!("INSERT INTO competence(authority_id,kind,observed_on,source_url,conditions,{COLUMNS})
                  SELECT authority_id,'sozialamt',observed_on,source_url,conditions,{COLUMNS} FROM competence
                  WHERE source_ref='benefits:district-office' AND kind='sgb12_kap3_ortlich'"),
        [],
    )?;
    db.execute(
        "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
         SELECT scope_level,scope_key,'sozialamt',severity,text_de,source FROM caveat
         WHERE matter='sgb12_kap3_ortlich' AND source='override:benefits:district-address'",
        [],
    )?;
    let data: Value = serde_json::from_str(include_str!("district_offices.json"))?;
    for office in data["sozialamt"].as_array().context("district offices")? {
        exec(
            db,
            "UPDATE authority SET street=?,plz=?,phone=?,fax=?,email=? WHERE id IN
               (SELECT authority_id FROM competence WHERE kind='sozialamt' AND area=? AND json_extract(conditions,'$.bezirk')=?)",
            &["street", "plz", "phone", "fax", "email", "city", "bezirk"].map(|key| office[key].clone()),
        )?;
    }
    pvog::retire_unused(db, &before, stamp)
}

/// Gewerbeamt, Standesamt and Jugendamt are offices of the district as well (district_offices.json). In June the
/// first of the list stood for the whole of Berlin, and a department for health law for Hamburg's Gewerbeamt.
pub(super) fn offices(db: &Connection, stamp: &str, kind: &str) -> Result<()> {
    let data: Value = serde_json::from_str(include_str!("district_offices.json"))?;
    let reviewed = &data["reviewed_on"];
    let mut before = Vec::new();
    for city in ["11000000", "02000000"] {
        let whole_city = "kind=?1 AND rank=0 AND level='gemeinde' AND area=?2";
        for id in db.prepare(&format!("SELECT authority_id FROM competence WHERE {whole_city}"))?.query_map([kind, city], |r| r.get(0))? {
            before.push(id?);
        }
        db.execute(&format!("DELETE FROM competence WHERE {whole_city}"), [kind, city])?;
    }
    for office in data[kind].as_array().context("district offices")? {
        let (name, oe) = (s(office, "name"), s(office, "oe"));
        let city = if s(office, "city") == "11000000" { "Berlin" } else { "Hamburg" };
        let url = format!("https://pvog.fitko.net/suchdienst/api/v5/organisationunits/detail?q={oe}");
        exec(
            db,
            "INSERT INTO authority(kind,name,name_norm,street,plz,city,phone,fax,email,source,source_url,fetched_at) VALUES (?,?,?,?,?,?,?,?,?,'override',?,?)",
            &[json!(kind), json!(name), json!(crate::store::normalize(name)), office["street"].clone(), office["plz"].clone(), json!(city), office["phone"].clone(), office["fax"].clone(), office["email"].clone(), json!(url), reviewed.clone()],
        )?;
        exec(
            db,
            "INSERT INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,review_due,conditions)
             VALUES (?,?,'gemeinde',?,0,'override',?,?,?,'2027-06-30',?)",
            &[json!(db.last_insert_rowid()), json!(kind), office["city"].clone(), reviewed.clone(), json!(format!("district-office:{oe}")), json!(url), json!(json!({"bezirk":office["bezirk"]}).to_string())],
        )?;
    }
    pvog::retire_unused(db, &before, stamp)
}

/// The portal lists the offices of all districts, and the harvest of June kept the first for the whole city.
#[test]
fn the_sozialamt_of_a_city_with_districts_is_that_of_the_district() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch(r#"PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (1,'sozialamt','Amt für Soziales','x','pvog','x'),
            (2,'sozialamt','Altona','x','override','x'),(3,'sozialamt','Pankow','x','override','x'),(4,'sozialamt','Sozialamt','x','pvog','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,conditions) VALUES
            (1,'sozialamt','gemeinde','11000000',0,'pvog','a@1',NULL),(4,'sozialamt','gemeinde','09161000',0,'pvog','b@1',NULL),
            (2,'sgb12_kap3_ortlich','gemeinde','02000000',0,'override','benefits:district-office','{"bezirk":"Altona"}'),
            (2,'sgb12_kap4','gemeinde','02000000',0,'override','benefits:district-office','{"bezirk":"Altona"}'),
            (3,'sgb12_kap3_ortlich','gemeinde','11000000',0,'override','benefits:district-office','{"bezirk":"Pankow"}');
        INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('land','11','sgb12_kap3_ortlich','info','Straße angeben','override:benefits:district-address');"#).unwrap();
    sozialamt(&db, "2026-12-23").unwrap();
    let rows: Vec<String> = db.prepare("SELECT c.kind||' '||c.area||' '||a.name||' '||coalesce(json_extract(c.conditions,'$.bezirk'),'') FROM competence c JOIN authority a ON a.id=c.authority_id ORDER BY 1").unwrap()
        .query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    let harburg = "Bezirksamt Harburg - Fachamt Grundsicherung und Soziales Harburg";
    assert_eq!(rows, [
        "sgb12_kap3_ortlich 02000000 Altona Altona".to_owned(), format!("sgb12_kap3_ortlich 02000000 {harburg}"), "sgb12_kap3_ortlich 11000000 Pankow Pankow".into(),
        "sgb12_kap4 02000000 Altona Altona".into(), format!("sgb12_kap4 02000000 {harburg}"),
        "sozialamt 02000000 Altona Altona".into(), format!("sozialamt 02000000 {harburg}"), "sozialamt 09161000 Sozialamt ".into(), "sozialamt 11000000 Pankow Pankow".into(),
    ]);
    let closed: Vec<i64> = db.prepare("SELECT id FROM authority WHERE valid_to IS NOT NULL").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(closed, [1]);
    assert_eq!(db.query_row("SELECT count(*) FROM caveat WHERE matter='sozialamt'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    let pankow: String = db.query_row("SELECT street||'|'||plz||'|'||phone||'|'||fax||'|'||email FROM authority WHERE id=3", [], |r| r.get(0)).unwrap();
    assert_eq!(pankow, "Fröbelstr. 17, Haus 2, 3 und 7|10405|(030) 115|(030) 90295-6513|post.sozialamt@ba-pankow.berlin.de");
}

#[test]
fn each_district_has_its_trade_office() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch(r#"PRAGMA foreign_keys=OFF;
        INSERT INTO address_district VALUES ('11000000','10405','froebelstr',NULL,'Pankow');
        INSERT INTO plz_district VALUES ('11000000','10405','["Pankow"]'),('02000000','21073','["Harburg"]');
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (1,'gewerbeamt','Ordnungsamt','x','pvog','x'),(2,'sonstige','Sozialbehörde - G 5 - Gesundheitsrecht','x','pvog','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (1,'gewerbeamt','gemeinde','11000000',0,'pvog'),(2,'gewerbeamt','gemeinde','02000000',0,'pvog');"#).unwrap();
    offices(&db, "2026-12-23", "gewerbeamt").unwrap();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(DISTINCT json_extract(conditions,'$.bezirk')) FROM competence WHERE kind='gewerbeamt' AND area='11000000'"), 12);
    assert_eq!(count("SELECT count(DISTINCT json_extract(conditions,'$.bezirk')) FROM competence WHERE kind='gewerbeamt' AND area='02000000'"), 7);
    assert_eq!(count("SELECT count(*) FROM competence WHERE kind='gewerbeamt'"), 19);
    assert_eq!(count("SELECT count(*) FROM authority WHERE valid_to IS NOT NULL"), 2);
    assert_eq!(count("SELECT count(*) FROM authority WHERE city='Berlin' AND phone IS NOT NULL AND fax IS NOT NULL AND email IS NOT NULL"), 12);
    // In June one Bezirk stood for all of Berlin as Jugendamt too.
    db.execute_batch("INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (900,'jugendamt','Jugendamt - Beistandschaften','x','pvog','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (900,'jugendamt','gemeinde','11000000',0,'pvog');").unwrap();
    for kind in ["standesamt", "jugendamt"] {
        offices(&db, "2026-12-23", kind).unwrap();
        assert_eq!(count(&format!("SELECT count(DISTINCT area||json_extract(conditions,'$.bezirk')) FROM competence WHERE kind='{kind}'")), 19, "{kind}");
        assert_eq!(count(&format!("SELECT count(*) FROM competence WHERE kind='{kind}'")), 19, "{kind}");
    }
    assert_eq!(count("SELECT valid_to IS NOT NULL FROM authority WHERE id=900"), 1);
}
