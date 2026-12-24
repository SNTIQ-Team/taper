//! A named department at an exact address in the parent administration's
//! own directory. Do not assign powers or copy general contacts to it.
use super::{Directory, full_name, official_name, s};
use crate::ingest::local_reviews;
use crate::store::normalize;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::sync::LazyLock;

const BASIS: &str = "published_department";
static DATA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../published_departments.json")).unwrap());

fn matches(db: &Connection, rule: &Value) -> Result<Vec<i64>> {
    let prefix = s(rule, "area_prefix");
    ensure!(matches!(prefix.len(), 5 | 8) && prefix.bytes().all(|c| c.is_ascii_digit()));
    let restricted = rule.get("assignments").is_some();
    if !restricted && (!rule["plz"].is_string() || !rule["city"].is_string()) {
        return Ok(vec![]);
    }
    let ids = db
        .prepare_cached(
            "SELECT a.id FROM authority_external_id x
           JOIN authority a ON a.id=x.authority_id
           LEFT JOIN authority_body b ON b.authority_id=a.id
         WHERE x.scheme='pvog_oe' AND x.value=?1 AND a.source='pvog'
           AND a.valid_to IS NULL AND b.authority_id IS NULL
           AND a.name=?2 AND a.street IS ?3 AND a.plz IS ?4 AND a.city IS ?5
           AND (?7=0 OR a.postal_address IS ?8)
           AND EXISTS (SELECT 1 FROM competence c WHERE c.authority_id=a.id AND c.rank=0)
           AND NOT EXISTS (SELECT 1 FROM competence c
               WHERE c.authority_id=a.id AND c.rank=0 AND
                  (c.level<>'gemeinde' OR substr(c.area,1,length(?6))<>?6)) ORDER BY a.id",
        )?
        .query_map(
            params![
                s(rule, "pvog_oe"),
                s(rule, "name"),
                rule["street"].as_str(),
                rule["plz"].as_str(),
                rule["city"].as_str(),
                prefix,
                restricted,
                rule["postal_address"].as_str()
            ],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    if restricted
        && let [id] = ids.as_slice()
        && !same_mandate(db, *id, rule)?
    {
        return Ok(vec![]);
    }
    Ok(ids)
}

// Supplement an existing, already attributed card only after the mandate has
// been reconciled. A contact does not change the body, role or assignment.
fn exact_contact(db: &Connection, rule: &Value) -> Result<Option<i64>> {
    let ids = db
        .prepare_cached(
            "SELECT a.id FROM authority_external_id x
           JOIN authority a ON a.id=x.authority_id
           JOIN authority_body b ON b.authority_id=a.id
         WHERE x.scheme='pvog_oe' AND x.value=?1 AND a.source='pvog'
           AND a.valid_to IS NULL AND a.name=?2 AND b.body_key=?3
           AND a.street IS ?4 AND a.plz=?5 AND a.city=?6 AND a.postal_address IS ?7
           AND NOT EXISTS (SELECT 1 FROM office_contact_source WHERE authority_id=a.id)",
        )?
        .query_map(
            params![
                s(rule, "pvog_oe"),
                s(rule, "name"),
                s(rule, "body"),
                rule["street"].as_str(),
                s(rule, "plz"),
                s(rule, "city"),
                rule["postal_address"].as_str()
            ],
            |r| r.get::<_, i64>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let [id] = ids.as_slice() else {
        return Ok(None);
    };
    Ok(same_mandate(db, *id, rule)?.then_some(*id))
}

fn same_mandate(db: &Connection, id: i64, rule: &Value) -> Result<bool> {
    let active = db
        .prepare_cached(
            "SELECT area,kind,source_ref,source='pvog' AND level='gemeinde' AND conditions IS NULL
         FROM competence WHERE authority_id=? AND rank=0
         ORDER BY area,kind,source_ref",
        )?
        .query_map([id], |r| {
            if !r.get::<_, bool>(3)? {
                return Ok(Value::Null);
            }
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?
            ]))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(!active.is_empty()
        && active.iter().all(Value::is_array)
        && rule["assignments"].as_array() == Some(&active))
}

// City-state agencies have no municipal parent in the address directory.
// Check the complete, conditional mandate before attaching any visits.
fn city_office(db: &Connection, rule: &Value) -> Result<Option<i64>> {
    let ids = db
        .prepare_cached(
            "SELECT a.id FROM authority a
        LEFT JOIN authority_external_id x ON a.id=x.authority_id AND x.scheme='pvog_oe'
        WHERE a.source=?1 AND a.source_url=?2 AND a.kind=?3 AND a.name=?4
          AND a.city=?5 AND x.value IS ?6 AND a.valid_to IS NULL
          AND a.street IS NULL AND a.plz IS NULL AND a.postal_address IS NULL
          AND a.phone IS NULL AND a.email IS NULL
          AND NOT EXISTS (SELECT 1 FROM authority_body WHERE authority_id=a.id)
          AND NOT EXISTS (SELECT 1 FROM office_contact_source WHERE authority_id=a.id)",
        )?
        .query_map(
            params![
                s(rule, "authority_source"),
                s(rule, "source_url"),
                s(rule, "kind"),
                s(rule, "name"),
                s(rule, "city"),
                rule["pvog_oe"].as_str()
            ],
            |r| r.get::<_, i64>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let [id] = ids.as_slice() else {
        return Ok(None);
    };
    let mandate = db
        .prepare_cached(
            "SELECT json_array(kind,level,area,source,source_ref,conditions) FROM competence
         WHERE authority_id=? AND rank=0 ORDER BY kind,level,area,source,source_ref,conditions",
        )?
        .query_map([id], |row| row.get::<_, String>(0))?
        .map(|str| Ok(serde_json::from_str::<Value>(&str?)?))
        .collect::<Result<Vec<Value>>>()?;
    Ok((!mandate.is_empty() && rule["mandate"].as_array() == Some(&mandate)).then_some(*id))
}

fn city_contact(db: &Connection, rule: &Value) -> Result<()> {
    let Some(id) = city_office(db, rule)? else {
        return Ok(());
    };
    let patch = &rule["published_contact"];
    let original = if let Some(name) = patch["published_name"].as_str() {
        db.execute(
            "UPDATE authority SET name=?,name_norm=? WHERE id=?",
            params![name, normalize(name), id],
        )?;
        Some(s(rule, "name"))
    } else {
        None
    };
    apply_contact(db, id, rule, original)
}

fn apply_contact(db: &Connection, id: i64, rule: &Value, original: Option<&str>) -> Result<()> {
    let patch = &rule["published_contact"];
    local_reviews::reconcile_contact(db, id, patch)?;
    local_reviews::record_contact(db, id, patch, &rule["source"])?;
    if rule.get("scopes").is_some() || patch.get("service_contacts").is_some() || original.is_some()
    {
        save_scopes(db, id, rule, original)?;
    }
    Ok(())
}

// Service-specific desks are only valid for a published, active mandate.
// The general contact remains available without a matter in authority_detail.
fn save_scopes(db: &Connection, id: i64, rule: &Value, original: Option<&str>) -> Result<()> {
    let patch = &rule["published_contact"];
    let source = &rule["source"];
    let Some(kinds) = rule["scopes"].as_object() else {
        anyhow::bail!("missing service scopes for {id}");
    };
    ensure!(!kinds.is_empty(), "empty service scopes for {id}");
    if let Some(contacts) = patch["service_contacts"].as_object() {
        for (kind, contact) in contacts {
            let visit = &contact["visiting_address"];
            let mut visits = std::collections::BTreeSet::new();
            let mut unique_site = |site: &Value| {
                let key = ["street", "plz", "city"].map(|field| normalize(s(site, field)));
                key.iter().all(|v| !v.is_empty()) && visits.insert(key)
            };
            let others = contact.get("other_visiting_addresses");
            ensure!(
                contact["kind"] == *kind
                    && kinds.get(kind) == Some(&contact["scope"])
                    && unique_site(visit)
                    && others.is_none_or(|v| v
                        .as_array()
                        .is_some_and(|more| !more.is_empty() && more.iter().all(&mut unique_site)))
                    && !s(contact, "scope").trim().is_empty()
                    && s(&contact["source"], "url").starts_with("https://")
                    && !s(&contact["source"], "observed_at").is_empty()
                    && s(&contact["source"], "sha256").len() == 64
                    && s(&contact["source"], "sha256")
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit()),
                "incomplete service contact for {id} {kind}"
            );
        }
    }
    let changed = db.execute(
        "UPDATE office_contact_source SET original_name=?,service_contacts=? WHERE authority_id=?",
        params![
            original,
            patch.get("service_contacts").map(Value::to_string),
            id
        ],
    )?;
    ensure!(changed == 1, "missing service contact source for {id}");
    for (kind, scope) in kinds {
        // The authority may publish a different page for each service.
        let proof = patch["service_contacts"]
            .get(kind)
            .map_or(source, |desk| &desk["source"]);
        let added = db.execute(
            "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
            SELECT 'authority',?1,?2,'info',?3,?4 WHERE EXISTS (
              SELECT 1 FROM competence WHERE authority_id=?1 AND kind=?2 AND rank=0)",
            params![id, kind, scope.as_str(), s(proof, "url")],
        )?;
        ensure!(added == 1, "missing service in contact for {id} {kind}");
    }
    Ok(())
}

/// A municipal Jobcenter may publish its contact separately from the BA.
/// Only supplement its own provider card. Several branches can share the
/// number and the building, so neither is sufficient to identify a branch.
fn exact_provider(db: &Connection, rule: &Value) -> Result<Option<i64>> {
    let ids = db.prepare_cached(
        "SELECT a.id FROM authority a
         JOIN authority_external_id x ON x.authority_id=a.id AND x.scheme='ba_traeger'
         JOIN ba_provider p ON p.number=x.value
         JOIN ba_contact d ON d.number=x.value
         WHERE x.value=?1 AND a.source='ba' AND a.source_url=p.source_url
           AND a.valid_to IS NULL AND a.kind='jobcenter' AND a.legal_form=p.legal_form
           AND p.legal_form='zkT' AND a.name=p.name AND a.name=?2
           AND a.street=d.street AND a.plz=d.plz AND a.city=d.city
           AND a.street=?3 AND a.plz=?4 AND a.city=?5 AND d.issued_on=?6
           AND a.phone IS NULL AND a.email IS NULL AND a.fax IS NULL
           AND d.phone IS NULL AND d.email IS NULL AND d.fax IS NULL
           AND NOT EXISTS (SELECT 1 FROM authority_external_id y WHERE y.authority_id=a.id
                   AND (y.scheme='pvog_oe' OR (y.scheme='ba_traeger' AND y.value<>x.value)))
           AND NOT EXISTS (SELECT 1 FROM office_contact_source WHERE authority_id=a.id)
           AND NOT EXISTS (SELECT 1 FROM authority_body WHERE authority_id=a.id)
           AND EXISTS (SELECT 1 FROM competence c JOIN competence t
                 ON t.authority_id=c.authority_id AND t.area=c.area AND t.level=c.level
                 WHERE c.authority_id=a.id AND c.rank=0 AND t.rank=0
                   AND c.kind='jobcenter' AND t.kind='sgb2_traeger'
                   AND c.derivation='ba_traeger_only;ba_after_pvog_withdrawal'
                   AND t.derivation=c.derivation||';sgb2_traeger_from_ba_register')
           AND NOT EXISTS (SELECT 1 FROM competence c WHERE c.authority_id=a.id AND c.rank=0
                 AND (c.source IS NOT 'ba' OR c.source_ref IS NOT 'traeger:'||x.value
                   OR c.kind NOT IN ('jobcenter','sgb2_traeger') OR c.conditions IS NOT NULL
                   OR c.level<>'gemeinde' OR coalesce(c.derivation,'') NOT GLOB 'ba_traeger_only*'))",
    )?.query_map(params![s(rule, "ba_traeger"),s(rule, "name"),s(rule, "street"),
        s(rule, "plz"),s(rule, "city"),s(rule, "issued_on")], |row| row.get::<_,i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(match ids.as_slice() {
        [id] => Some(*id),
        _ => None,
    })
}

fn provider_contact(db: &Connection, rule: &Value) -> Result<()> {
    let Some(id) = exact_provider(db, rule)? else {
        return Ok(());
    };
    let patch = &rule["published_contact"];
    let source = &rule["source"];
    ensure!(
        patch.as_object().is_some_and(|v| v.keys().all(|k| matches!(
            k.as_str(),
            "phone" | "fax" | "email" | "postal_address" | "previous_contact"
        ))) && patch["previous_contact"]
            .as_object()
            .is_some_and(|v| v.values().all(Value::is_null))
            && !s(patch, "phone").is_empty()
            && !s(rule, "scope").is_empty()
            && s(source, "url").starts_with("https://")
            && s(source, "observed_at").starts_with("2026-12-23T"),
        "invalid Jobcenter provider contact for {id}"
    );
    apply_contact(db, id, rule, None)?;
    db.execute(
        "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
         VALUES('authority',?1,NULL,'info',?2,?3)",
        params![id.to_string(), s(rule, "scope"), s(source, "url")],
    )?;
    Ok(())
}

pub(in crate::ingest) fn contacts(db: &Connection, sources: &Value) -> Result<()> {
    if sources["pvog"] != "2026-06-10"
        || sources["pvog-contacts"] != DATA["read_on"]
        || sources["pvog-relations"] != DATA["read_on"]
        || sources["destatis-addresses"] != DATA["read_on"]
    {
        return Ok(());
    }
    for rule in DATA["contacts"].as_array().unwrap() {
        let Some(id) = exact_contact(db, rule)? else {
            continue;
        };
        apply_contact(db, id, rule, None)?;
    }
    for rule in DATA["city_offices"].as_array().unwrap() {
        city_contact(db, rule)?;
    }
    if sources["ba"] == "2026-12-21" && sources["ba-directory"] == DATA["read_on"] {
        for rule in DATA["providers"].as_array().unwrap() {
            provider_contact(db, rule)?;
        }
    }
    Ok(())
}

pub(super) fn apply(
    db: &Connection,
    directory: &Directory,
    day: &str,
    sources: &Value,
) -> Result<usize> {
    if sources["pvog"] != "2026-06-10"
        || sources["pvog-contacts"] != DATA["read_on"]
        || sources["pvog-relations"] != DATA["read_on"]
        || day != DATA["read_on"]
    {
        return Ok(0);
    }
    let mut renamed = 0;
    for rule in DATA["departments"].as_array().unwrap() {
        let key = s(rule, "body");
        let Some(place) = directory.place(key) else {
            continue;
        };
        if place["name"] != rule["body_name"] || place["plz"] != rule["body_plz"] {
            continue;
        }
        let ids = matches(db, rule)?;
        let [id] = ids.as_slice() else { continue };
        let body = official_name(place);
        let raw = s(rule, "name");
        let name = full_name(&body, raw);
        let proof = &rule["source"];
        db.prepare_cached(
            "INSERT OR IGNORE INTO administration(key,name,street,plz,city,email,observed_on)
                VALUES(?,?,?,?,?,?,?)",
        )?
        .execute(params![
            key,
            body,
            place["street"].as_str(),
            s(place, "plz"),
            s(place, "city"),
            place["email"].as_str(),
            day
        ])?;
        db.prepare_cached("INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
                VALUES(?,?,?,?,?,?)")?.execute(params![id,body,key,raw,json!([BASIS]).to_string(),day])?;
        db.prepare_cached(
            "INSERT INTO authority_body_source(authority_id,url,observed_at,sha256,note)
                VALUES(?,?,?,?,?)",
        )?
        .execute(params![
            id,
            s(proof, "url"),
            s(proof, "observed_at"),
            s(proof, "sha256"),
            rule["note"].as_str()
        ])?;
        db.prepare_cached("UPDATE authority SET name=?,name_norm=? WHERE id=?")?
            .execute(params![name, normalize(&name), id])?;
        if let Some(contact) = rule.get("published_contact") {
            local_reviews::reconcile_contact(db, *id, contact)?;
            local_reviews::record_contact(db, *id, contact, proof)?;
        }
        renamed += 1;
    }
    Ok(renamed)
}

#[test]
fn published_provider_is_not_a_branch_or_a_replacement_for_newer_contacts() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO ba_provider VALUES('01234','Jobcenter Kreis','zkT','2026-12-21','https://example.org/ba');
        INSERT INTO ba_contact(number,street,plz,city,issued_on,source_url)
          VALUES('01234','Haus 1','01234','Ort','2026-12-01','https://example.org/list');
        INSERT INTO authority(id,kind,name,name_norm,legal_form,source,source_url,fetched_at,street,plz,city)
          VALUES(4,'jobcenter','Jobcenter Kreis','jc','zkT','ba','https://example.org/ba','2026-12-23','Haus 1','01234','Ort');
        INSERT INTO authority_external_id VALUES(4,'ba_traeger','01234');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,derivation) VALUES
          (4,'jobcenter','gemeinde','01001000',0,'ba','traeger:01234','ba_traeger_only;ba_after_pvog_withdrawal'),
          (4,'sgb2_traeger','gemeinde','01001000',0,'ba','traeger:01234','ba_traeger_only;ba_after_pvog_withdrawal;sgb2_traeger_from_ba_register');").unwrap();
    let rule = json!({"ba_traeger":"01234","name":"Jobcenter Kreis","street":"Haus 1","plz":"01234",
        "city":"Ort","issued_on":"2026-12-01","scope":"Trägerkontakt.",
        "source":{"url":"https://example.org/office","observed_at":"2026-12-23T12:00:00Z"},
        "published_contact":{"phone":"123","previous_contact":{"phone":null}}});
    let matches = || exact_provider(&db, &rule).unwrap();
    assert_eq!(matches(), Some(4));
    for (change, restore) in [
        (
            "UPDATE authority SET source='pvog'",
            "UPDATE authority SET source='ba'",
        ),
        (
            "UPDATE authority SET phone='999'",
            "UPDATE authority SET phone=NULL",
        ),
        (
            "UPDATE ba_contact SET email='a@example.org'",
            "UPDATE ba_contact SET email=NULL",
        ),
        (
            "UPDATE ba_contact SET issued_on='2027-01-01'",
            "UPDATE ba_contact SET issued_on='2026-12-01'",
        ),
        (
            "UPDATE authority SET street='Haus 2'",
            "UPDATE authority SET street='Haus 1'",
        ),
        (
            "UPDATE competence SET conditions='{}'",
            "UPDATE competence SET conditions=NULL",
        ),
        (
            "UPDATE competence SET source_ref='traeger:99999'",
            "UPDATE competence SET source_ref='traeger:01234'",
        ),
        (
            "INSERT INTO authority_external_id VALUES(4,'ba_traeger','99999')",
            "DELETE FROM authority_external_id WHERE value='99999'",
        ),
    ] {
        db.execute_batch(change).unwrap();
        assert_eq!(matches(), None, "{change}");
        db.execute_batch(restore).unwrap();
        assert_eq!(matches(), Some(4));
    }
    provider_contact(&db, &rule).unwrap();
    assert_eq!(matches(), None);
    assert!(db.query_row("SELECT a.phone='123' AND d.phone IS NULL AND o.fields='[\"phone\"]'
        FROM authority a JOIN office_contact_source o ON o.authority_id=a.id CROSS JOIN ba_contact d",
        [], |r| r.get::<_, bool>(0)).unwrap());
}

#[test]
fn city_contact_does_not_change_a_new_status_or_department() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../schema.sql")).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,source_url,fetched_at,city)
          VALUES(2,'asylblg_behoerde','Amt','amt','override','u','2026-06-10','Ort');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,conditions)
          VALUES(2,'asylblg_grund','land','11',0,'override','b','{}');",
    )
    .unwrap();
    let rule = json!({"authority_source":"override","source_url":"u","name":"Amt",
        "kind":"asylblg_behoerde","city":"Ort",
        "mandate":[["asylblg_grund","land","11","override","b","{}"]]});
    let matches = || city_office(&db, &rule).unwrap();
    assert_eq!(matches(), Some(2));
    db.execute_batch("UPDATE competence SET conditions=NULL")
        .unwrap();
    assert_eq!(matches(), None);
    db.execute_batch(
        "UPDATE competence SET conditions='{}'; UPDATE authority SET street='Quelle 3'",
    )
    .unwrap();
    assert_eq!(matches(), None);
    db.execute_batch("UPDATE authority SET street=NULL,source_url='x'")
        .unwrap();
    assert_eq!(matches(), None);
    db.execute_batch("UPDATE authority SET source_url='u',name='Anderes Amt'")
        .unwrap();
    assert_eq!(matches(), None);
}

#[test]
fn unnamed_location_needs_the_exact_municipal_service() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../schema.sql")).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at)
          VALUES(2,'gewerbeamt','Gewerbestelle','gewerbestelle','pvog','2026-06-10');
        INSERT INTO authority_external_id VALUES(2,'pvog_oe','A');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref)
          VALUES(2,'gewerbeamt','gemeinde','09123001',0,'pvog','service@ars');",
    )
    .unwrap();
    let mut rule = json!({"area_prefix":"09123","pvog_oe":"A","name":"Gewerbestelle",
        "street":null,"plz":null,"city":null});
    assert!(matches(&db, &rule).unwrap().is_empty());
    rule["assignments"] = json!([["09123001", "gewerbeamt", "service@ars"]]);
    assert_eq!(matches(&db, &rule).unwrap(), [2]);
    db.execute_batch("UPDATE competence SET area='09123002'")
        .unwrap();
    assert!(matches(&db, &rule).unwrap().is_empty());
    db.execute_batch("UPDATE competence SET area='09123001',source_ref='old@ars'")
        .unwrap();
    assert!(matches(&db, &rule).unwrap().is_empty());
    db.execute_batch(
        "UPDATE competence SET source_ref='service@ars';
        UPDATE authority SET plz='90123'",
    )
    .unwrap();
    assert!(matches(&db, &rule).unwrap().is_empty());
}

#[test]
fn service_locations_require_the_same_office_and_complete_mandate() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../schema.sql")).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at,plz,city,lat,lon)
          VALUES(7,'standesamt','Amt','amt','pvog','2026-06-10','90000','Dorf',50,10);
        INSERT INTO authority_external_id VALUES(7,'pvog_oe','A');
        INSERT INTO authority_body VALUES(7,'Stadt','09123001','Amt','[]','2026-12-23');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref)
          VALUES(7,'standesamt','gemeinde','09123001',0,'pvog','service@ars'),
                (7,'standesamt','gemeinde','09124001',1,'pvog','other');",
    )
    .unwrap();
    let rule = json!({"pvog_oe":"A","name":"Amt","plz":"90000","city":"Dorf",
        "street":null,"postal_address":null,"body":"09123001",
        "assignments":[["09123001","standesamt","service@ars"]],
        "source":{"url":"https://example.org/service","observed_at":"2026-12-23","sha256":"abc"},
        "published_contact":{"previous_contact":{"street":null,"plz":"90000","city":"Dorf"},
          "street":"Ortstraße 7","plz":"90123","city":"Ort"}});
    let visible = || exact_contact(&db, &rule).unwrap();
    assert_eq!(visible(), Some(7));
    for (change, restore) in [
        (
            "UPDATE authority SET name='Amt 2'",
            "UPDATE authority SET name='Amt'",
        ),
        (
            "UPDATE authority SET street='Quelle 3'",
            "UPDATE authority SET street=NULL",
        ),
        (
            "UPDATE authority_body SET body_key='09123002'",
            "UPDATE authority_body SET body_key='09123001'",
        ),
        (
            "UPDATE competence SET rank=0",
            "UPDATE competence SET rank=1 WHERE area='09124001'",
        ),
        (
            "UPDATE competence SET source_ref='other' WHERE rank=0",
            "UPDATE competence SET source_ref='service@ars' WHERE rank=0",
        ),
        (
            "UPDATE competence SET conditions='{}' WHERE rank=0",
            "UPDATE competence SET conditions=NULL WHERE rank=0",
        ),
    ] {
        db.execute_batch(change).unwrap();
        assert_eq!(visible(), None, "{change}");
        db.execute_batch(restore).unwrap();
    }
    let id = visible().unwrap();
    let mut scoped = rule.clone();
    scoped["scopes"] = json!({"standesamt":"Erstberatung"});
    let service = json!({"kind":"standesamt","scope":"Erstberatung",
            "source":{"url":"https://example.org/service","observed_at":"2026-12-23","sha256":"a".repeat(64)},
            "visiting_address":{"street":"Ortstraße 7","plz":"90123","city":"Ort"}});
    scoped["published_contact"]["service_contacts"] = json!({"standesamt":service});
    apply_contact(&db, id, &scoped, None).unwrap();
    let saved: String = db
        .query_row(
            "SELECT service_contacts FROM office_contact_source WHERE authority_id=?",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap()["standesamt"],
        service
    );
    scoped["scopes"]["gewerbeamt"] = json!("Erstberatung");
    assert!(save_scopes(&db, id, &scoped, None).is_err());
    assert!(
        db.query_row(
            "SELECT plz='90123' AND city='Ort' AND street='Ortstraße 7'
        AND lat IS NULL AND lon IS NULL FROM authority WHERE id=7",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert_eq!(visible(), None);
}

#[test]
fn a_department_link_stops_matching_on_a_move_or_a_new_territory() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../schema.sql")).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at,street,plz,city)
          VALUES(1,'sozialamt','Soziales','soziales','pvog','2026-06-10','Alt 1','90000','Ort');
        INSERT INTO authority_external_id VALUES(1,'pvog_oe','A');
        INSERT INTO competence(authority_id,kind,level,area,rank,source)
          VALUES(1,'sozialamt','gemeinde','09123001',0,'pvog'),
                (1,'sozialamt','gemeinde','09124001',1,'pvog');",
    )
    .unwrap();
    let rule = json!({"area_prefix":"09123","pvog_oe":"A","name":"Soziales",
        "street":"Alt 1","plz":"90000","city":"Ort"});
    let ids = || matches(&db, &rule).unwrap();
    assert_eq!(ids(), [1]);
    db.execute_batch("UPDATE authority SET name='Anderes Amt'")
        .unwrap();
    assert!(ids().is_empty());
    db.execute_batch("UPDATE authority SET name='Soziales',street='Neu 2'")
        .unwrap();
    assert!(ids().is_empty());
    db.execute_batch("UPDATE authority SET street='Alt 1';UPDATE competence SET rank=0")
        .unwrap();
    assert!(ids().is_empty());
    db.execute_batch(
        "DELETE FROM competence WHERE area='09124001';UPDATE authority SET valid_to='2026-12-01'",
    )
    .unwrap();
    assert!(ids().is_empty());
}

#[test]
fn separate_service_desks_do_not_replace_the_general_office() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../schema.sql")).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at,street,email)
          VALUES(7,'sozialamt','Amt','amt','pvog','2026-06-10','Haus 1','amt@example.org');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref)
          VALUES(7,'wohngeldstelle','gemeinde','09123001',0,'pvog','wohnen'),
                (7,'asylblg_grund','gemeinde','09123001',0,'pvog','asyl');",
    )
    .unwrap();
    let mut rule = json!({
        "source":{"url":"https://example.org/amt","observed_at":"2026-12-23","sha256":"a".repeat(64)},
        "scopes":{}, "published_contact":{"service_contacts":{}}
    });
    for (kind, street) in [("wohngeldstelle", "Haus 2"), ("asylblg_grund", "Haus 3")] {
        rule["scopes"][kind] = json!(street);
        rule["published_contact"]["service_contacts"][kind] = json!({
            "kind":kind,"scope":street,"email":format!("{kind}@example.org"),
            "source":{"url":format!("https://example.org/{kind}"),
                      "observed_at":"2026-12-23","sha256":"b".repeat(64)},
            "visiting_address":{"street":street,"plz":"90123","city":"Ort"}
        });
    }
    apply_contact(&db, 7, &rule, None).unwrap();
    let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(
        count("SELECT count(*) FROM authority WHERE street='Haus 1' AND email='amt@example.org'"),
        1
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM office_contact_source WHERE fields='[]' AND json_extract(service_contacts,'$.wohngeldstelle.visiting_address.street')='Haus 2'"
        ),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM caveat WHERE source='https://example.org/'||matter"),
        2
    );
    for visits in [
        json!({"street":"A"}),
        json!([]),
        json!([{"city":"Dorf"}]),
        json!([{"street":"Haus 2","plz":"90123","city":"Ort"}]),
    ] {
        let mut bad = rule.clone();
        bad["published_contact"]["service_contacts"]["wohngeldstelle"]["other_visiting_addresses"] =
            visits;
        assert!(save_scopes(&db, 7, &bad, None).is_err());
    }
    let mut wrong = rule.clone();
    wrong["published_contact"]["service_contacts"]["asylblg_grund"]["kind"] = json!("sozialamt");
    assert!(save_scopes(&db, 7, &wrong, None).is_err());
    rule["published_contact"]["service_contacts"]["wohngeldstelle"]["source"]["url"] = Value::Null;
    assert!(save_scopes(&db, 7, &rule, None).is_err());
}
