//! Address and contacts of the Jobcenter from the monthly directory of the Bundesagentur (acquire/jobcenter.rs). The
//! crosswalk of the BA names only who is responsible, so half of the municipalities had a Jobcenter without an address.
use super::{day, exec, s, stream, verified};
use crate::store::{norm_street, normalize};
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, path::Path};

/// A letter goes to the postcode of a large recipient or to the post box, if the Jobcenter has one.
fn postal(entry: &Value) -> Option<String> {
    let of = |field: &str| Some(&entry[field]).filter(|v| v.is_object());
    if let Some(v) = of("large_recipient").or_else(|| of("large_customer")) {
        let first = v["street"].as_str().unwrap_or(s(entry, "name"));
        return Some(format!("{first}, {} {}", s(v, "plz"), s(v, "city")));
    }
    // Five December entries literally say "Postfach null". The remaining
    // postcode alone does not establish a large-recipient delivery address.
    let v = of("po_box")?;
    let number = super::post_box(s(v, "street"), false)?;
    Some(format!("{number}, {} {}", s(v, "plz"), s(v, "city")))
}
/// Returns the number of cards that got an address.
pub(super) fn load(db: &Connection, path: &Path) -> Result<usize> {
    verified(path, "ba-directory", &["directory.jsonl", "http-requests.jsonl"])?;
    let collected = day(path)?;
    let mut filled = 0;
    stream(&path.join("directory.jsonl"), |entry| {
        let (number, issued, house) = (s(&entry, "traeger_nr"), s(&entry, "issued"), &entry["visitors"]);
        let form: String = db
            .query_row("SELECT legal_form FROM ba_provider WHERE number=?", [number], |r| r.get(0))
            .with_context(|| format!("the directory names an unknown provider {number}"))?;
        anyhow::ensure!(form == s(&entry, "legal_form"), "{number} is {form} in the crosswalk and {} in the directory", s(&entry, "legal_form"));
        let postal = postal(&entry);
        exec(
            db,
            "INSERT INTO ba_contact(number,street,plz,city,postal_address,phone,fax,email,issued_on,source_url) VALUES (?,?,?,?,?,?,?,?,?,?)",
            &[json!(number), house["street"].clone(), house["plz"].clone(), house["city"].clone(), json!(postal), entry["phone"].clone(), entry["fax"].clone(), entry["email"].clone(), json!(issued),
              json!("https://www.arbeitsagentur.de/datei/traegernummern-verzeichnis_ba037130.pdf")],
        )?;
        let cards: Vec<(i64, bool, Option<String>, Option<String>)> = db
            .prepare_cached(
                "SELECT a.id,a.street IS NULL AND a.postal_address IS NULL,a.street,a.plz FROM authority a JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='ba_traeger' AND e.value=?1
                 WHERE a.valid_to IS NULL AND (SELECT count(*) FROM authority_external_id x WHERE x.authority_id=a.id AND x.scheme='ba_traeger')=1 ORDER BY 1",
            )?
            .query_map([number], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, bare, street, plz) in cards {
            let same_house = street.is_some_and(|v| norm_street(&v) == norm_street(s(house, "street"))) && plz.as_deref() == house["plz"].as_str();
            if !bare && !same_house {
                continue;
            }
            if bare {
                exec(db, "UPDATE authority SET street=?,plz=?,city=? WHERE id=?", &[house["street"].clone(), house["plz"].clone(), house["city"].clone(), json!(id)])?;
                let shown = chrono::NaiveDate::parse_from_str(issued, "%Y-%m-%d")?.format("%d.%m.%Y");
                exec(db, "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,NULL,'info',?,'ba')",
                    &[json!(id.to_string()), json!(format!("Anschrift und Kontakt nach dem Trägernummernverzeichnis SGB II der Bundesagentur für Arbeit, Stand {shown}. Es nennt eine Anschrift für das ganze Jobcenter, keine weiteren Geschäftsstellen."))])?;
                filled += 1;
            }
            db.prepare_cached(
                "UPDATE authority SET postal_address=coalesce(postal_address,?2),phone=coalesce(phone,?3),fax=coalesce(fax,?4),email=coalesce(email,?5),fetched_at=CASE WHEN ?6 THEN ?7 ELSE fetched_at END WHERE id=?1",
            )?
            .execute(params![id, postal, entry["phone"].as_str(), entry["fax"].as_str(), entry["email"].as_str(), bare, collected])?;
        }
        Ok(())
    })?;
    Ok(filled)
}

/// When the public portal withdraws a branch, a BA number identifies the
/// provider only. Do not copy the provider's contacts onto the old branch.
pub(super) fn replace_withdrawn(
    db: &Connection, withdrawn: &BTreeSet<String>, bases: &BTreeMap<String, String>,
    collected: &str, stamp: &str,
) -> Result<usize> {
    let mut by_number = BTreeMap::<String, Vec<(i64, String)>>::new();
    // At build time SQLite has no ANALYZE statistics yet. Start each search at
    // the withdrawn number instead of scanning every Jobcenter for every 404.
    let mut lookup = db.prepare(
        "SELECT a.id,c.area,s.number FROM authority_external_id e CROSS JOIN authority a ON a.id=e.authority_id
         CROSS JOIN competence c ON c.authority_id=a.id AND c.level='gemeinde' AND c.rank=0 AND c.kind='jobcenter'
         JOIN competence q ON q.authority_id=a.id AND q.area=c.area AND q.level=c.level AND q.rank=0
           AND q.kind='sgb2_traeger' AND q.source_ref=c.source_ref AND q.source='pvog'
           AND q.derivation='sgb2_traeger_from_register_office'
         JOIN gemeinde g ON g.ags=c.area JOIN ba_single_district s ON s.kreis_ags=g.kreis_ags
         JOIN ba_provider p ON p.number=s.number JOIN ba_contact d ON d.number=s.number
         JOIN authority_external_id b ON b.authority_id=a.id AND b.scheme='ba_traeger' AND b.value=s.number
         WHERE e.scheme='pvog_oe' AND e.value=?1 AND a.source='pvog' AND a.valid_to IS NULL
           AND c.source='pvog' AND c.derivation IS NULL AND c.conditions IS NULL AND q.conditions IS NULL
           AND c.observed_on=q.observed_on AND p.observed_on>c.observed_on AND d.issued_on>c.observed_on
           AND d.issued_on<=?2 AND p.observed_on<=?3
           AND (SELECT count(*) FROM authority_external_id u INDEXED BY idx_ext_auth WHERE u.authority_id=a.id AND u.scheme='ba_traeger')=1
           AND (SELECT count(*) FROM authority_external_id u INDEXED BY idx_ext_auth WHERE u.authority_id=a.id AND u.scheme='pvog_oe')=1
           AND NOT EXISTS (SELECT 1 FROM competence x JOIN authority y ON y.id=x.authority_id
             WHERE x.level='gemeinde' AND x.area=c.area AND x.kind IN ('jobcenter','sgb2_traeger')
               AND x.rank=0 AND y.valid_to IS NULL AND x.authority_id<>a.id)
         ORDER BY a.id,c.area"
    )?;
    for oe in withdrawn {
        let mut rows = lookup.query(params![oe,collected,&stamp[..10]])?;
        while let Some(row) = rows.next()? {
            by_number.entry(row.get(2)?).or_default().push((row.get(0)?,row.get(1)?));
        }
    }
    let mut retired = BTreeSet::new();
    let mut moved = 0;
    for (number, places) in by_number {
        let existing = db.prepare_cached(
            "SELECT a.id FROM authority a JOIN authority_external_id e ON a.id=e.authority_id
             WHERE e.scheme='ba_traeger' AND e.value=? AND a.kind='jobcenter' AND a.source='ba' AND a.valid_to IS NULL"
        )?.query_map([&number], |r|r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
        let (name, date, url): (String,String,String) = db.query_row(
            "SELECT name,observed_on,source_url FROM ba_provider WHERE number=?", [&number],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let id = match existing.as_slice() {
            [id] => *id,
            [] => {
                db.prepare_cached(
                    "INSERT INTO authority(kind,name,name_norm,legal_form,source,source_url,fetched_at,street,plz,city,postal_address,phone,fax,email)
                     SELECT 'jobcenter',p.name,?1,p.legal_form,'ba',p.source_url,?2,d.street,d.plz,d.city,d.postal_address,d.phone,d.fax,d.email
                     FROM ba_provider p JOIN ba_contact d ON d.number=p.number WHERE p.number=?3"
                )?.execute(params![normalize(&name),collected,number])?;
                let id = db.last_insert_rowid();
                db.prepare_cached("INSERT INTO authority_external_id VALUES (?,'ba_traeger',?)")?
                    .execute(params![id,number])?;
                db.prepare_cached(
                    "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
                     VALUES ('authority',?,NULL,'info','Das Trägernummernverzeichnis SGB II der Bundesagentur für Arbeit nennt die Anschrift des Trägers. Die zuständige Geschäftsstelle und der Einreichungsweg sind gesondert zu prüfen.','ba')"
                )?.execute([id.to_string()])?;
                id
            }
            _ => continue,
        };
        for (old, ags) in places {
            let basis = bases.get(&ags[..2]).context("missing SGB II register basis")?;
            let reference = format!("traeger:{number}");
            for (kind, method, law) in [
                ("jobcenter","ba_traeger_only;ba_after_pvog_withdrawal",None),
                ("sgb2_traeger","ba_traeger_only;ba_after_pvog_withdrawal;sgb2_traeger_from_ba_register",Some(basis)),
            ] {
                db.prepare_cached(
                    "UPDATE competence SET authority_id=?1,source='ba',observed_on=?2,source_url=?3,source_ref=?4,derivation=?5,legal_basis=?6
                     WHERE authority_id=?7 AND area=?8 AND kind=?9 AND level='gemeinde' AND source='pvog' AND rank=0 AND conditions IS NULL"
                )?.execute(params![id,date,url,reference,method,law,old,ags,kind])?;
            }
            db.prepare_cached(
                "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
                 SELECT 'gemeinde',?1,kind,'info','Das Verwaltungsportal führt die bisherige Stelle nicht mehr. Die Bundesagentur für Arbeit nennt für dieses Gebiet den angegebenen Träger. Die örtliche Geschäftsstelle ist gesondert zu prüfen.','ba'
                 FROM competence WHERE authority_id=?2 AND area=?1 AND level='gemeinde' AND kind IN ('jobcenter','sgb2_traeger') AND rank=0"
            )?.execute(params![ags,id])?;
            moved += 1;
            retired.insert(old);
        }
    }
    super::pvog::retire_unused(db, &retired.into_iter().collect::<Vec<_>>(), stamp)?;
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::write_receipt;
    use std::fs;

    #[test]
    fn a_missing_post_box_number_is_not_a_postal_destination() {
        let mut entry = json!({"name":"Jobcenter Kreis",
            "po_box":{"street":"Postfach null","plz":"59870","city":"Meschede"}});
        for value in [json!("Postfach null"), json!("Postfach 0"), json!(null), json!("Postfach ?")] {
            entry["po_box"]["street"] = value;
            assert_eq!(postal(&entry), None);
        }
        entry["po_box"]["street"] = json!("Postfach 12 34 56");
        assert_eq!(postal(&entry).as_deref(), Some("Postfach 12 34 56, 59870 Meschede"));
        entry["large_customer"] = json!({"street":null, "plz":"59871", "city":"Meschede"});
        assert_eq!(postal(&entry).as_deref(), Some("Jobcenter Kreis, 59871 Meschede"));
    }

    #[test]
    fn a_withdrawn_branch_needs_a_matching_unsplit_current_provider() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
                ('01056001','010560001001','01056','Ort','Ort','ort');
            INSERT INTO ba_provider VALUES ('01234','Jobcenter Kreis','zkT','2026-12-21','https://example.org/ba');
            INSERT INTO ba_contact(number,street,plz,city,issued_on,source_url)
                VALUES ('01234','Zentrale 1','25421','Pinneberg','2026-12-01','https://example.org/directory');
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES
                (1,'jobcenter','Zweigstelle','zweigstelle','pvog','2026-06-10');
            INSERT INTO authority_external_id VALUES (1,'pvog_oe','L1.OE.1'),(1,'ba_traeger','01234');
            INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,observed_on,derivation) VALUES
                (1,'jobcenter','gemeinde','01056001',0,'pvog','LB@1','2026-06-10',NULL),
                (1,'sgb2_traeger','gemeinde','01056001',0,'pvog','LB@1','2026-06-10','sgb2_traeger_from_register_office'),
                (1,'sozialamt','gemeinde','01056001',0,'pvog','LB@1','2026-06-10',NULL);").unwrap();
        let run = |oe: &str| {
            replace_withdrawn(&db, &BTreeSet::from([oe.to_owned()]), &BTreeMap::from([("01".into(),"lb:1".into())]),
                "2026-12-23", "2026-12-23T12:00:00+01:00").unwrap()
        };
        assert_eq!(run("L1.OE.1"), 0); // no unique district provider
        db.execute("INSERT INTO ba_single_district VALUES ('01056','01234')", []).unwrap();
        assert_eq!(run("L1.OE.2"), 0); // no withdrawal for this office
        db.execute("INSERT INTO authority_external_id VALUES (1,'ba_traeger','54321')", []).unwrap();
        assert_eq!(run("L1.OE.1"), 0);
        db.execute("DELETE FROM authority_external_id WHERE value='54321'", []).unwrap();
        db.execute("UPDATE ba_contact SET issued_on='2026-05-01'", []).unwrap();
        assert_eq!(run("L1.OE.1"), 0);
        db.execute("UPDATE ba_contact SET issued_on='2026-12-01'", []).unwrap();
        assert_eq!(run("L1.OE.1"), 1);
        assert_eq!(run("L1.OE.1"), 0);
        let count = |sql| db.query_row(sql, [], |r|r.get::<_,i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM authority WHERE valid_to IS NULL"), 2);
        assert_eq!(count("SELECT count(*) FROM competence WHERE authority_id=1 AND kind='sozialamt'"), 1);
        assert_eq!(count("SELECT count(*) FROM competence WHERE source='ba' AND source_ref='traeger:01234'"), 2);
        assert_eq!(count("SELECT count(*) FROM authority WHERE street='Zentrale 1' AND source='ba'"), 1);
    }

    #[test]
    fn a_jobcenter_without_an_address_gets_the_one_of_the_directory() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("INSERT INTO ba_provider VALUES ('03102','Jobcenter Mecklenburgische Seenplatte','gE','2026-12-21','x'),('23102','Jobcenter LK Göttingen','zkT','2026-12-21','x');
            INSERT INTO authority(id,kind,name,name_norm,street,plz,phone,source,fetched_at) VALUES (1,'jobcenter','Jobcenter Mecklenburgische Seenplatte','x',NULL,NULL,NULL,'ba','2026-12-21'),
                (2,'jobcenter','Jobcenter, Standort Waren','x','Am Markt 1','17192','1','pvog','x'),(3,'jobcenter','Jobcenter Neubrandenburg','x','Ponyweg 37 - 43','17034','2','pvog','x'),(4,'jobcenter','Jobcenter Göttingen','x',NULL,NULL,NULL,'ba','x');
            INSERT INTO authority_external_id VALUES (1,'ba_traeger','03102'),(2,'ba_traeger','03102'),(3,'ba_traeger','03102'),(4,'ba_traeger','23102');").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-12-23");
        fs::create_dir(&path).unwrap();
        let at = |street: Option<&str>, plz: &str, city: &str| json!({"street":street,"plz":plz,"city":city});
        let rows = [
            json!({"traeger_nr":"03102","name":"Jobcenter Mecklenburgische Seenplatte","legal_form":"gE","phone":"0395 1","fax":"0395 2","email":"jc@example.org","issued":"2026-12-01","visitors":at(Some("Ponyweg 37-43"), "17034", "Neubrandenburg"),"large_recipient":null,"large_customer":null,"po_box":at(Some("Postfach 110265"), "17042", "Neubrandenburg")}),
            json!({"traeger_nr":"23102","name":"Jobcenter LK Göttingen","legal_form":"zkT","phone":null,"fax":null,"email":null,"issued":"2026-12-01","visitors":at(Some("Reinhäuser Landstr. 4"), "37083", "Göttingen"),"large_recipient":null,"large_customer":at(None, "37070", "Göttingen"),"po_box":null}),
        ];
        let write = |rows: &[Value]| {
            fs::write(path.join("directory.jsonl"), rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
            fs::write(path.join("http-requests.jsonl"), "").unwrap();
            write_receipt(&path, "ba-directory");
        };
        write(&rows);
        assert_eq!(load(&db, &path).unwrap(), 2);
        let list = |sql: &str| db.prepare(sql).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        // The branch in Waren keeps what it has. The card of the main house gets what it lacks.
        assert_eq!(list("SELECT id||' '||street||' '||plz||' | '||coalesce(postal_address,'-')||' | '||coalesce(phone,'-')||' '||coalesce(fax,'-')||' '||coalesce(email,'-') FROM authority ORDER BY id"), [
            "1 Ponyweg 37-43 17034 | Postfach 110265, 17042 Neubrandenburg | 0395 1 0395 2 jc@example.org", "2 Am Markt 1 17192 | - | 1 - -",
            "3 Ponyweg 37 - 43 17034 | Postfach 110265, 17042 Neubrandenburg | 2 0395 2 jc@example.org", "4 Reinhäuser Landstr. 4 37083 | Jobcenter LK Göttingen, 37070 Göttingen | - - -"]);
        assert_eq!(list("SELECT scope_key FROM caveat ORDER BY 1"), ["1", "4"]);
        db.execute("DELETE FROM ba_contact", []).unwrap();
        let mut other = rows.clone();
        other[1]["traeger_nr"] = json!("99999");
        write(&other);
        assert!(load(&db, &path).is_err(), "a provider the crosswalk does not know");
    }
}
