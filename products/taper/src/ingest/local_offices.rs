//! Reviewed territorial contacts. Add only where no active primary office
//! exists in any resolver scope. Do not copy a service counter to a filing
//! address or infer a particular family's jurisdiction from its postcode.
use super::*;
use crate::store::normalize;
use rusqlite::params;
use std::collections::BTreeMap;

pub(super) const REVIEWED: &str = "2026-12-21";
const YOUTH: &str = "jugendamt";
const IMMIGRATION: &str = "auslaenderbehoerde";
const YOUTH_NOTE: &str = "Anschrift des örtlichen Jugendamts laut Verzeichnis. Die Zuständigkeit im Einzelfall hängt unter anderem von der Aufgabe und den Aufenthaltsverhältnissen der Familie ab. Keine Bestätigung einer bestimmten Annahmestelle.";
const KLEVE_NOTE: &str = "Allgemeine Ausländerbehörde für Personen mit Hauptwohnsitz im Kreis Kleve. Das Welcome-Center (Nassauerallee 22) ist die Anmeldung für Besuche mit Termin. Die Postanschrift ist gesondert zu prüfen.";

fn rlp_key<'a>(entries: &Value, ags: &'a str) -> Option<&'a str> {
    if !ags.starts_with("07") || ags.len() != 8 || !ags.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // A town's own Jugendamt takes precedence over the county directory.
    [ags, &ags[..5]]
        .into_iter()
        .find(|code| entries.get(*code).is_some())
}

struct Record<'a> {
    kind: &'static str,
    key: String,
    url: String,
    data: &'a Value,
    method: &'static str,
    note: &'a str,
    reviewed: &'a str,
}

fn assign(
    db: &Connection,
    cards: &mut BTreeMap<String, i64>,
    ags: &str,
    record: Record<'_>,
) -> Result<()> {
    let a = record.data;
    let id = if let Some(id) = cards.get(&record.key) {
        *id
    } else {
        let name = s(a, "name");
        anyhow::ensure!(
            !name.is_empty() && record.url.starts_with("https://"),
            "invalid regional office record"
        );
        exec(db, "INSERT INTO authority(kind,name,name_norm,street,plz,city,web,source,source_url,fetched_at)
                  VALUES (?,?,?,?,?,?,?,'override',?,?)",
             &[json!(record.kind),json!(name),json!(normalize(name)),a["street"].clone(),a["plz"].clone(),
               a["city"].clone(),a["web"].clone(),json!(record.url),json!(record.reviewed)])?;
        let id = db.last_insert_rowid();
        db.prepare_cached(
            "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
             VALUES ('authority',?,?,'info',?,?)",
        )?
        .execute(params![
            id.to_string(),
            record.kind,
            record.note,
            record.url
        ])?;
        cards.insert(record.key.clone(), id);
        id
    };
    db.prepare_cached("INSERT INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,derivation,review_due)
        VALUES (?,?,'gemeinde',?,0,'override',?,?,?,?,'2027-06-01')")?
        .execute(params![id,record.kind,ags,record.reviewed,record.key,record.url,record.method])?;
    Ok(())
}

pub(super) fn complete(db: &Connection) -> Result<()> {
    let rlp: Value = serde_json::from_str(include_str!("youth_rlp.json"))?;
    let kleve: Value = serde_json::from_str(include_str!("kleve.json"))?;
    anyhow::ensure!(
        rlp["reviewed_on"] == REVIEWED && kleve["reviewed_on"] == REVIEWED,
        "office directory review date mismatch"
    );
    let mut cards = BTreeMap::new();
    let mut municipalities = BTreeMap::new();
    for row in kleve["youth"]
        .as_array()
        .context("missing Kleve directory")?
    {
        for ags in row["ags"].as_array().context("missing municipality list")? {
            let code = ags.as_str().context("invalid municipality code")?;
            anyhow::ensure!(
                code.starts_with("05154")
                    && code.len() == 8
                    && municipalities.insert(code, row).is_none(),
                "invalid or overlapping service areas in Kleve"
            );
        }
    }
    for ags in geo::uncovered(db, YOUTH)? {
        if let Some(key) = rlp_key(&rlp["entries"], &ags) {
            let row = &rlp["entries"][key];
            assign(
                db,
                &mut cards,
                &ags,
                Record {
                    kind: YOUTH,
                    key: format!("lsjv-rlp:jugendamt:2026-06:{key}"),
                    url: format!("{}#page={}", s(&rlp, "url"), row["page"]),
                    data: row,
                    method: "youth_office_directory",
                    note: YOUTH_NOTE,
                    reviewed: REVIEWED,
                },
            )?;
        } else if let Some(row) = municipalities.get(ags.as_str()) {
            assign(
                db,
                &mut cards,
                &ags,
                Record {
                    kind: YOUTH,
                    key: format!("kreis-kleve:jugendamt:{}", s(row, "name")),
                    url: s(&kleve, "youth_source").to_owned(),
                    data: row,
                    method: "youth_office_directory",
                    note: YOUTH_NOTE,
                    reviewed: REVIEWED,
                },
            )?;
        }
    }
    for ags in geo::uncovered(db, IMMIGRATION)? {
        if municipalities.contains_key(ags.as_str()) {
            assign(
                db,
                &mut cards,
                &ags,
                Record {
                    kind: IMMIGRATION,
                    key: "kreis-kleve:auslaenderbehoerde".into(),
                    url: s(&kleve, "immigration_source").to_owned(),
                    data: &kleve["immigration"],
                    method: "kleve_immigration_directory",
                    note: KLEVE_NOTE,
                    reviewed: REVIEWED,
                },
            )?;
        }
    }
    Ok(())
}

/// The Sozialamt of places for which the PVOG names none, from the page of the district or the town.
/// A district (5 digits) is meant with all its municipalities that are still without one.
pub(super) fn social(db: &Connection) -> Result<()> {
    const KIND: &str = "sozialamt";
    const METHOD: &str = "social_office_page";
    let data: Value = serde_json::from_str(include_str!("social_offices.json"))?;
    let mut cards = BTreeMap::new();
    for ags in geo::uncovered(db, KIND)? {
        let Some(office) = data["offices"].as_array().into_iter().flatten().find(|o| ags.starts_with(s(o, "area"))) else {
            continue;
        };
        assign(
            db,
            &mut cards,
            &ags,
            Record {
                kind: KIND,
                key: format!("sozialamt:{}", s(office, "area")),
                url: s(office, "url").to_owned(),
                data: office,
                method: METHOD,
                note: office["note"].as_str().unwrap_or("Anschrift laut Website des Trägers. Das Verwaltungsportal nennt für diesen Ort kein Sozialamt."),
                reviewed: s(&data, "reviewed_on"),
            },
        )?;
    }
    benefits::derive(db, Some(METHOD))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_reviewed_sozialamt_fills_only_what_is_still_missing() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES ('12072017','120720017017','12072','Baruth','Baruth','baruth'),
                ('12072232','120720232232','12072','Luckenwalde','Luckenwalde','luckenwalde'),('05112000','051120000000','05112','Duisburg','Duisburg','duisburg'),('05113000','051130000000','05113','Essen','Essen','essen');
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (5,'sozialamt','Sozialamt','sozialamt','pvog','x');
            INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (5,'sozialamt','gemeinde','12072017',0,'pvog');").unwrap();
        social(&db).unwrap();
        let rows: Vec<String> = db.prepare("SELECT c.area||' '||a.name||' '||coalesce(a.plz,'') FROM competence c JOIN authority a ON a.id=c.authority_id WHERE c.kind='sozialamt' ORDER BY 1").unwrap()
            .query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(rows, ["05112000 Stadt Duisburg - Amt für Soziales und Wohnen 47059", "12072017 Sozialamt ", "12072232 Landkreis Teltow-Fläming - Sozialamt 14943"]);
        let derived: i64 = db.query_row("SELECT count(*) FROM competence WHERE kind='sgb12_kap4'", [], |r| r.get(0)).unwrap();
        assert_eq!(derived, 2);
    }
    #[test]
    fn every_reviewed_sozialamt_has_its_address_and_the_page_it_was_read_on() {
        let data: Value = serde_json::from_str(include_str!("social_offices.json")).unwrap();
        let mut areas = std::collections::BTreeSet::new();
        for o in data["offices"].as_array().unwrap() {
            let area = s(o, "area");
            assert!(matches!(area.len(), 5 | 8) && area.bytes().all(|b| b.is_ascii_digit()) && areas.insert(area), "{area}");
            assert!(!s(o, "name").is_empty() && !s(o, "street").is_empty() && s(o, "plz").len() == 5 && !s(o, "city").is_empty() && s(o, "url").starts_with("https://"), "{area}");
        }
    }
    #[test]
    fn correct_level_for_independent_offices_and_five_town_exceptions() {
        let directory: Value = serde_json::from_str(include_str!("youth_rlp.json")).unwrap();
        let entries = &directory["entries"];
        let rows = entries.as_object().unwrap();
        assert_eq!(rows.len(), 41);
        assert_eq!(rows.keys().filter(|k| k.len() == 5).count(), 24);
        for code in [
            "07133006", "07134045", "07137003", "07137068", "07138045", "07313000",
        ] {
            assert_eq!(rlp_key(entries, code), Some(code));
            assert!(s(&entries[code], "name").starts_with("Stadtverwaltung"));
        }
        assert_eq!(rlp_key(entries, "07338010"), Some("07338"));
        assert_eq!(rlp_key(entries, "07133007"), Some("07133"));
        assert_eq!(rlp_key(entries, "07137005"), Some("07137"));
        for code in ["07338", "07137xyz", "05154004", "07999000"] {
            assert_eq!(rlp_key(entries, code), None);
        }
    }
}
