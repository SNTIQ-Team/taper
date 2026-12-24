//! The municipalities as they stand on the day of the build. Every source files its offices under the keys of its
//! own day, so all of them are read first and the changes the Federal Statistical Office lists are applied last. An
//! old key or name then leads to its successor (`gemeinde_former`).
use super::{exec, s, stream};
use crate::store::normalize;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) const CHANGES: &str = "aenderungen.jsonl";
const SOURCE_URL: &str = "https://www.destatis.de/DE/Themen/Laender-Regionen/Regionales/Gemeindeverzeichnis/Namens-Grenz-Aenderung/namens-grenz-aenderung.html";

/// Offices of an association that became a municipality: their register still has the old name and mail.
struct Renamed {
    area: &'static str,
    names: [&'static str; 2],
    mails: [&'static str; 2],
    note: &'static str,
    source: &'static str,
}
const RENAMED: [Renamed; 1] = [Renamed {
    area: "03359041",
    names: ["Samtgemeinde Nordkehdingen", "Gemeinde Nordkehdingen"],
    mails: ["samtgemeinde@nordkehdingen.de", "gemeinde@nordkehdingen.de"],
    note: "Die Samtgemeinde Nordkehdingen und ihre fünf Mitgliedsgemeinden sind seit dem 1. November 2026 die Gemeinde Nordkehdingen. Name und E-Mail nach deren Impressum (gelesen am 23.12.2026), die Zuständigkeit nach dem Verwaltungsportal, das noch die Samtgemeinde führt.",
    source: "https://www.nordkehdingen.de/impressum",
}];

fn simple(name: &str) -> &str {
    name.split(',').next().unwrap_or(name).trim()
}
fn has(db: &Connection, table: &str, ags: &str) -> Result<bool> {
    Ok(db.prepare_cached(&format!("SELECT 1 FROM {table} WHERE ags=?"))?.exists([ags])?)
}
fn rename(db: &Connection, ags: &str, name: &str) -> Result<()> {
    db.prepare_cached("UPDATE gemeinde SET name=?2, name_simple=?3, name_norm=?4 WHERE ags=?1 AND name<>?2")?
        .execute(params![ags, name, simple(name), normalize(name)])?;
    Ok(())
}
/// The old key or name, and where it leads.
fn remember(db: &Connection, change: &Value, kind: &str) -> Result<()> {
    let (old, name, new) = (s(change, "from_ags"), s(change, "from_name"), s(change, "to_ags"));
    if !has(db, "gemeinde", new)? {
        return Ok(());
    }
    exec(
        db,
        "INSERT OR REPLACE INTO gemeinde_former(ags,name,name_norm,successor,effective,change,source_ref,source_url) VALUES (?,?,?,?,?,?,?,?)",
        &[json!(old), json!(simple(name)), json!(normalize(name)), json!(new), change["effective"].clone(), json!(kind), json!(format!("Gebietsänderungen {}: {}", s(change, "list"), s(change, "number"))), json!(SOURCE_URL)],
    )?;
    Ok(())
}
/// A municipality no earlier source knows: one that got a new key, or one several others became.
fn create(db: &Connection, change: &Value) -> Result<()> {
    let (old, new, ars, name) = (s(change, "from_ags"), s(change, "to_ags"), s(change, "to_ars"), s(change, "to_name"));
    super::geo::check_region(new, ars)?;
    let kreis = &new[..5];
    let of_its_own = &new[5..] == "000";
    if !has(db, "kreis", kreis)? {
        ensure!(of_its_own, "{new} lies in a Kreis the register does not have");
        db.execute(
            "INSERT INTO kreis(ags,land_code,name,kind,regierungsbezirk) SELECT ?1,substr(?1,1,2),?2,'Kreisfreie Stadt',(SELECT regierungsbezirk FROM kreis WHERE ags=substr(?3,1,5) AND substr(ags,1,3)=substr(?1,1,3))",
            params![kreis, name, old],
        )?;
        // Its supervision is that of the Kreis it left, as long as both lie in one Regierungsbezirk.
        db.execute(
            "INSERT OR IGNORE INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,derivation,review_due,conditions,supervision_type,legal_basis)
             SELECT authority_id,kind,level,?1,rank,source,observed_on,source_ref,source_url,derivation,review_due,conditions,supervision_type,legal_basis
             FROM competence WHERE level='kreis' AND area=substr(?2,1,5) AND rank>0 AND substr(?1,1,3)=substr(?2,1,3)",
            params![kreis, old],
        )?;
    }
    let kind = match () {
        _ if of_its_own => "Kreisfreie Stadt",
        _ if name.contains(", Stadt") => "Stadt",
        _ => "Kreisangehörige Gemeinde",
    };
    db.execute(
        "INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm,kind) VALUES (?,?,?,?,?,?,?)",
        params![new, ars, kreis, name, simple(name), normalize(name), kind],
    )?;
    Ok(())
}
/// Takes the municipality away. A municipality that is new gets its offices, one that was there keeps its own.
fn dissolve(db: &Connection, old: &str, heir: Option<(&str, bool)>, effective: &str) -> Result<()> {
    let identity = db.prepare("SELECT 1 FROM sqlite_master WHERE name='identity_observation'")?.exists([])?;
    let mut offices = db
        .prepare("SELECT DISTINCT authority_id FROM competence WHERE level='gemeinde' AND area=?")?
        .query_map([old], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    if let Some((new, created)) = heir {
        db.execute("INSERT OR IGNORE INTO gemeinde_plz SELECT ?2,plz FROM gemeinde_plz WHERE ags=?1", [old, new])?;
        if created {
            db.execute("UPDATE OR IGNORE competence SET area=?2 WHERE level='gemeinde' AND area=?1", [old, new])?;
            db.execute(
                "UPDATE caveat SET scope_key=?2 WHERE scope_level='gemeinde' AND scope_key=?1 AND NOT EXISTS
                    (SELECT 1 FROM caveat c WHERE c.scope_level='gemeinde' AND c.scope_key=?2 AND c.matter IS caveat.matter AND c.text_de=caveat.text_de)",
                [old, new],
            )?;
            if identity {
                db.execute("UPDATE OR IGNORE identity_observation SET ags=?2 WHERE ags=?1", [old, new])?;
            }
        }
    }
    db.execute("UPDATE jz_place SET gemeinde_ags=?2 WHERE gemeinde_ags=?1", params![old, heir.map(|h| h.0)])?;
    if identity {
        db.execute("DELETE FROM identity_observation WHERE ags=?", [old])?;
    }
    for sql in [
        "DELETE FROM competence WHERE level='gemeinde' AND area=?",
        "DELETE FROM caveat WHERE scope_level='gemeinde' AND scope_key=?",
        "DELETE FROM gemeinde_plz WHERE ags=?",
        "DELETE FROM gemeinde WHERE ags=?",
    ] {
        db.execute(sql, [old])?;
    }
    offices.sort_unstable();
    for id in offices {
        db.prepare_cached(
            "UPDATE authority SET valid_to=?1 WHERE id=?2 AND valid_to IS NULL
                AND NOT EXISTS (SELECT 1 FROM competence WHERE authority_id=?2) AND NOT EXISTS (SELECT 1 FROM court_chain WHERE authority_id=?2)
                AND NOT EXISTS (SELECT 1 FROM authority_edge WHERE from_authority=?2 OR to_authority=?2)",
        )?
        .execute(params![effective, id])?;
    }
    Ok(())
}
fn rename_offices(db: &Connection) -> Result<()> {
    for r in &RENAMED {
        let offices = db
            .prepare("SELECT DISTINCT a.id,a.name FROM authority a JOIN competence c ON c.authority_id=a.id WHERE c.level='gemeinde' AND c.area=? AND a.name LIKE ?||'%' ORDER BY a.id")?
            .query_map([r.area, r.names[0]], |x| Ok((x.get(0)?, x.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
        for (id, name) in offices {
            let name = name.replacen(r.names[0], r.names[1], 1);
            db.execute("UPDATE authority SET name=?2, name_norm=?3, email=CASE email WHEN ?4 THEN ?5 ELSE email END WHERE id=?1", params![id, name, normalize(&name), r.mails[0], r.mails[1]])?;
            db.execute("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,NULL,'info',?,?)", params![id.to_string(), r.note, r.source])?;
        }
    }
    Ok(())
}
/// Applies what is in force on the day of the build, oldest first.
pub(super) fn apply(db: &Connection, folder: &Path, stamp: &str) -> Result<()> {
    stream(&folder.join("gemeinden.jsonl"), |v| rename(db, s(&v, "ags"), s(&v, "name")))?;
    let mut changes = BTreeMap::<(String, String, String), Vec<Value>>::new();
    stream(&folder.join(CHANGES), |v| {
        if s(&v, "effective") <= &stamp[..10] {
            changes.entry((s(&v, "effective").into(), s(&v, "number").into(), s(&v, "from_ags").into())).or_default().push(v);
        }
        Ok(())
    })?;
    let mut created = BTreeSet::new();
    for ((effective, number, old), rows) in &changes {
        for v in rows.iter().filter(|v| v["change"] == "name") {
            match s(v, "unit") {
                "Kreis" => {
                    db.execute("UPDATE kreis SET name=? WHERE ags=?", [s(v, "to_name"), s(v, "to_ars")])?;
                }
                "Gemeinde" => {
                    rename(db, s(v, "to_ags"), s(v, "to_name"))?;
                    if normalize(s(v, "from_name")) != normalize(s(v, "to_name")) {
                        remember(db, v, "name")?;
                    }
                }
                _ => {}
            }
        }
        let moved: Vec<_> = rows.iter().filter(|v| v["unit"] == "Gemeinde" && (v["change"] == "dissolved" || v["change"] == "key")).collect();
        let Some(first) = moved.first() else { continue };
        if moved.iter().any(|v| v["to_ags"] == json!(old)) {
            db.execute("UPDATE gemeinde SET ars=? WHERE ags=?", [s(first, "to_ars"), old])?;
            continue;
        }
        let known = has(db, "gemeinde", old)?;
        let new = s(first, "to_ags");
        if known && moved.len() == 1 && !has(db, "gemeinde", new)? {
            create(db, first).with_context(|| number.clone())?;
            created.insert(new.to_owned());
        }
        for v in &moved {
            remember(db, v, s(v, "change"))?;
        }
        // What led to the old key now leads on.
        match moved.as_slice() {
            [_] => db.execute("UPDATE OR REPLACE gemeinde_former SET successor=?2 WHERE successor=?1", [old.as_str(), new])?,
            _ => db.execute("DELETE FROM gemeinde_former WHERE successor=?", [old])?,
        };
        if known {
            let heir = (moved.len() == 1).then(|| (new, created.contains(new)));
            dissolve(db, old, heir, effective).with_context(|| number.clone())?;
        }
    }
    rename_offices(db)?;
    db.execute_batch("INSERT INTO place_fts(place_fts) VALUES ('rebuild')")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use std::fs;

    fn change(number: &str, change: &str, day: &str, from: [&str; 3], to: [&str; 3]) -> Value {
        json!({"list":"2026-11","number":number,"unit":"Gemeinde","change":change,"effective":day,
            "from_ars":from[0],"from_ags":from[1],"from_name":from[2],"to_ars":to[0],"to_ags":to[1],"to_name":to[2]})
    }
    /// Hanau has left its Kreis, a village went into a town, two villages of an association became one municipality,
    /// a forest was shared out, a town has another name, and a merger of next year is not in force yet.
    fn built() -> Store {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON;
            INSERT INTO land VALUES ('01','Schleswig-Holstein'),('03','Niedersachsen'),('06','Hessen'),('16','Thüringen');
            INSERT INTO kreis VALUES ('06435','06','Main-Kinzig-Kreis','Landkreis','Reg.-Bez. Darmstadt'),('16077','16','Altenburger Land','Landkreis',NULL),('03359','03','Stade','Landkreis',NULL),('01053','01','Herzogtum Lauenburg','Kreis',NULL),('03458','03','Oldenburg','Landkreis',NULL);
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm,kind) VALUES
                ('06435014','064350000014','06435','Hanau, Brüder-Grimm-Stadt','Hanau','hanau','Stadt'),('06435001','064350001001','06435','Bad Orb, Stadt','Bad Orb','bad orb','Stadt'),
                ('16077003','160770000003','16077','Dobitschen','Dobitschen','dobitschen','Kreisangehörige Gemeinde'),('16077043','160775052043','16077','Schmölln, Stadt','Schmölln','schmoelln','Stadt'),
                ('03359004','033595407004','03359','Balje','Balje','balje','Kreisangehörige Gemeinde'),('03359018','033595407018','03359','Freiburg (Elbe), Flecken','Freiburg (Elbe)','freiburg (elbe)','Kreisangehörige Gemeinde'),
                ('01053105','010530000105','01053','Sachsenwald (Forstgutsbez.),gemfr.Geb.','Sachsenwald (Forstgutsbez.)','sachsenwald (forstgutsbez.)','Gemeindefreies Gebiet (unbewohnt)'),
                ('01053003','010535323003','01053','Aumühle','Aumühle','aumuehle','Kreisangehörige Gemeinde'),('01053012','010535323012','01053','Börnsen','Börnsen','boernsen','Kreisangehörige Gemeinde'),
                ('03458010','034580010010','03458','Hude (Oldb)','Hude (Oldb)','hude (oldb)','Kreisangehörige Gemeinde');
            INSERT INTO gemeinde_plz VALUES ('06435014','63450'),('06435001','63619'),('16077003','04626'),('16077043','04626'),('03359004','21730'),('03359018','21729'),('01053105','21521'),('01053003','21521'),('01053012','21039'),('03458010','27798');
            INSERT INTO jz_place VALUES ('63450','HANAU','Hanau','hanau','21|5|25|000','W','06435014');
            INSERT INTO authority(id,kind,name,name_norm,email,source,fetched_at) VALUES (1,'standesamt','Stadt Hanau - Standesamt','x','a@example.org','destatis','x'),(2,'auslaenderbehoerde','Regierungspräsidium Darmstadt','x',NULL,'override','x'),
                (3,'standesamt','Standesamt Dobitschen','x',NULL,'pvog','x'),(4,'standesamt','Stadt Schmölln - Standesamt','x',NULL,'pvog','x'),(5,'standesamt','Samtgemeinde Nordkehdingen','x','samtgemeinde@nordkehdingen.de','pvog','x');
            INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (1,'standesamt','gemeinde','06435014',0,'destatis'),(2,'auslaenderbehoerde','kreis','06435',1,'override'),
                (3,'standesamt','gemeinde','16077003',0,'pvog'),(4,'standesamt','gemeinde','16077043',0,'pvog'),(5,'standesamt','gemeinde','03359004',0,'pvog'),(5,'standesamt','gemeinde','03359018',0,'pvog');
            INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('gemeinde','03359004','standesamt','info','Hinweis','x'),('gemeinde','03359018','standesamt','info','Hinweis','x'),('gemeinde','16077003',NULL,'info','Dorf','x');
            INSERT INTO build_info VALUES ('built_at','2026-12-23T12:00:00+01:00'),('schema_version','2'),('snapshots','{}');").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let hanau = "Hanau, Brüder-Grimm-Stadt";
        let wood = ["010539105105", "01053105", "Sachsenwald (Forstgutsbez.),gemfr.Geb."];
        let new = ["033590041041", "03359041", "Nordkehdingen"];
        let changes = [
            change("03/2026/0021-R", "dissolved", "2026-11-01", ["033595407004", "03359004", "Balje"], new),
            change("03/2026/0021-R", "dissolved", "2026-11-01", ["033595407018", "03359018", "Freiburg (Elbe), Flecken"], new),
            json!({"list":"2026-11","number":"06/2026/0013-R","unit":"Kreis","change":"new","from_ags":null,"to_ars":"06415","to_name":hanau,"effective":"2026-01-01"}),
            change("06/2026/0013-R", "key", "2026-01-01", ["064350014014", "06435014", hanau], ["064150000000", "06415000", hanau]),
            change("16/2026/0001-R", "dissolved", "2026-01-01", ["160775052003", "16077003", "Dobitschen"], ["160770043043", "16077043", "Schmölln, Stadt"]),
            change("16/2026/0001-R", "key", "2026-01-01", ["160775052043", "16077043", "Schmölln, Stadt"], ["160770043043", "16077043", "Schmölln, Stadt"]),
            change("01/2026/0004-R", "dissolved", "2026-01-01", wood, ["010535323003", "01053003", "Aumühle"]),
            change("01/2026/0004-R", "dissolved", "2026-01-01", wood, ["010535323012", "01053012", "Börnsen"]),
            change("03/2026/0009-R", "name", "2026-01-01", ["034580010010", "03458010", "Hude (Oldb)"], ["034580010010", "03458010", "Hude (Oldenburg)"]),
            change("06/2027/0001-R", "dissolved", "2027-01-01", ["064350001001", "06435001", "Bad Orb"], ["064150000000", "06415000", hanau]),
        ];
        fs::write(dir.path().join(CHANGES), changes.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
        fs::write(dir.path().join("gemeinden.jsonl"), json!({"ags":"06435001","ars":"064350001001","name":"Bad Orb, Stadt, Heilbad","plz":"63619"}).to_string()).unwrap();
        apply(&db, dir.path(), "2026-12-23T12:00:00+01:00").unwrap();
        assert!(!db.prepare("PRAGMA foreign_key_check").unwrap().exists([]).unwrap());
        Store { db }
    }
    fn column(db: &Store, sql: &str) -> Vec<String> {
        db.db.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn the_register_has_the_municipalities_of_its_day() {
        let db = built();
        assert_eq!(column(&db, "SELECT ags||' '||ars||' '||kreis_ags||' '||name||' / '||kind FROM gemeinde ORDER BY ags"), [
            "01053003 010535323003 01053 Aumühle / Kreisangehörige Gemeinde", "01053012 010535323012 01053 Börnsen / Kreisangehörige Gemeinde",
            "03359041 033590041041 03359 Nordkehdingen / Kreisangehörige Gemeinde", "03458010 034580010010 03458 Hude (Oldenburg) / Kreisangehörige Gemeinde",
            "06415000 064150000000 06415 Hanau, Brüder-Grimm-Stadt / Kreisfreie Stadt", "06435001 064350001001 06435 Bad Orb, Stadt, Heilbad / Stadt", "16077043 160770043043 16077 Schmölln, Stadt / Stadt"]);
        assert_eq!(column(&db, "SELECT name||' / '||kind||' / '||regierungsbezirk FROM kreis WHERE ags='06415'"), ["Hanau, Brüder-Grimm-Stadt / Kreisfreie Stadt / Reg.-Bez. Darmstadt"]);
        assert_eq!(column(&db, "SELECT ags||' '||plz FROM gemeinde_plz ORDER BY 1"), ["01053003 21521", "01053012 21039", "03359041 21729", "03359041 21730", "03458010 27798", "06415000 63450", "06435001 63619", "16077043 04626"]);
        assert_eq!(column(&db, "SELECT gemeinde_ags FROM jz_place"), ["06415000"]);
        assert_eq!(column(&db, "SELECT area||' '||authority_id||' '||rank FROM competence ORDER BY 1"), ["03359041 5 0", "06415 2 1", "06415000 1 0", "06435 2 1", "16077043 4 0"]);
        assert_eq!(column(&db, "SELECT scope_key FROM caveat WHERE scope_level='gemeinde'"), ["03359041"]);
        // The office of the village has no place any more, those of the association carry its new name.
        assert_eq!(column(&db, "SELECT id||' '||valid_to FROM authority WHERE valid_to IS NOT NULL"), ["3 2026-01-01"]);
        assert_eq!(column(&db, "SELECT name||' '||email FROM authority WHERE id=5"), ["Gemeinde Nordkehdingen gemeinde@nordkehdingen.de"]);
        assert_eq!(column(&db, "SELECT scope_key FROM caveat WHERE scope_level='authority'"), ["5"]);
    }
    #[test]
    fn an_old_key_and_an_old_name_lead_to_the_successor() {
        let db = built();
        let office = |scope: Value| crate::competence::authority(&db, &scope, "authority_resolve").unwrap();
        let hanau = office(json!({"ags":"06435014","kind":"standesamt"}));
        assert_eq!((&hanau["status"], &hanau["place_id"], &hanau["resolved"]["name"]), (&json!("ok"), &json!("place:ags:06415000"), &json!("Stadt Hanau - Standesamt")));
        assert_eq!(hanau["former_municipality"]["ags"], "06435014");
        assert!(hanau["warnings"].to_string().contains("06435014 is out of use since 2026-01-01"), "{}", hanau["warnings"]);
        assert_eq!(office(json!({"place_id":"place:ags:16077003","kind":"standesamt"}))["resolved"]["name"], "Stadt Schmölln - Standesamt");
        // The forest went to two municipalities. Its key names neither.
        assert_eq!(office(json!({"ags":"01053105","kind":"standesamt"}))["status"], "not_found_in_searched_scope");
        let today = office(json!({"ags":"06415000","kind":"standesamt"}));
        assert!(today["former_municipality"].is_null() && today["resolved"]["name"] == "Stadt Hanau - Standesamt");

        let place = |scope: Value| crate::places::resolve(&db, &scope).unwrap();
        for scope in [json!({"purpose":"authority","q":"Balje"}), json!({"purpose":"authority","q":"21730 Balje"}), json!({"purpose":"authority","plz":"21730","ort":"Balje"}), json!({"purpose":"authority","ags":"03359004"})] {
            let found = place(scope.clone());
            assert_eq!((&found["status"], &found["place"]["ags"], &found["place"]["former_name"]), (&json!("ok"), &json!("03359041"), &json!("Balje")), "{scope}");
        }
        assert!(place(json!({"purpose":"authority","q":"Schmölln"}))["place"]["former_name"].is_null());
        assert_eq!(place(json!({"purpose":"authority","q":"Hude (Oldb)"}))["place"]["name"], "Hude (Oldenburg)");
        // A postcode and a name that never belonged together still find nothing.
        assert_eq!(place(json!({"purpose":"authority","plz":"63619","ort":"Balje"}))["total"], 0);

        let typed = |q: &str| crate::lookup::search(&db, &json!({"q":q})).unwrap()["matches"].clone();
        assert_eq!((&typed("Balj")[0]["name"], &typed("Balj")[0]["former_name"]), (&json!("Nordkehdingen"), &json!("Balje")));
        assert_eq!(typed("Nordkeh").as_array().unwrap().len(), 1);
        assert_eq!(typed("Hanau")[0]["kreis"], "Hanau, Brüder-Grimm-Stadt");
    }
}
