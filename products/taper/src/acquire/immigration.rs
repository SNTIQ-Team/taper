//! The Ausländerbehörde for every place of residence, from the BAMF-NAvI of the Federal Office for Migration
//! and Refugees. A district with one office is asked for once. In another one the towns with an office of their
//! own are asked for with all members of their association (a Große Kreisstadt can serve its neighbours), any
//! other association once: it belongs to the district as a whole.
use super::{Http, Rows};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const URL: &str = "https://bamf-navi.bamf.de/atlas-backend/behoerden/auslaenderbehoerden";

/// Asks for the municipalities whose office the register does not have with its address from a portal of the
/// Land itself or from a reviewed entry.
pub fn collect(http: &mut Http, out: &Path, register: &Path, land: Option<&str>) -> Result<Value> {
    let db = Connection::open_with_flags(register, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // District, association (the first nine digits of the ARS), municipalities with their names.
    let mut wanted = BTreeMap::<String, BTreeMap<String, Vec<(String, String)>>>::new();
    let mut places = db.prepare(
        "WITH known AS (SELECT c.level,c.area FROM competence c JOIN authority a ON a.id=c.authority_id
                        WHERE c.kind='auslaenderbehoerde' AND c.rank=0 AND a.valid_to IS NULL AND c.source NOT IN ('pvog','bamf-navi')
                          AND (a.street IS NOT NULL OR a.postal_address IS NOT NULL))
         SELECT kreis_ags,substr(ars,1,9),ags,name_simple FROM gemeinde
         WHERE coalesce(kind,'') NOT LIKE '%(unbewohnt)%' AND (?1 IS NULL OR substr(ags,1,2)=?1)
           AND ags NOT IN (SELECT area FROM known WHERE level='gemeinde')
           AND kreis_ags NOT IN (SELECT area FROM known WHERE level='kreis')
         ORDER BY ags",
    )?;
    let mut count = 0;
    for row in places.query_map([land], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))? {
        let (district, association, ags, name) = row?;
        wanted.entry(district).or_default().entry(association).or_default().push((ags, name));
        count += 1;
    }
    let mut rows = Rows::new(out, "offices")?;
    let mut read = |area: &str, places: &[&str]| -> Result<Vec<Value>> {
        let offices = http.json(URL, &[("ags", area)])?;
        rows.push(&json!({"area":area,"for":places,"offices":offices}))?;
        Ok(offices.as_array().with_context(|| format!("no list for {area}"))?.clone())
    };
    let mut divided = 0;
    for (district, associations) in &wanted {
        let all: Vec<&str> = associations.values().flatten().map(|(ags, _)| ags.as_str()).collect();
        let offices = read(district, &all)?;
        if offices.len() == 1 {
            continue;
        }
        divided += 1;
        for members in associations.values() {
            if members.iter().any(|(_, name)| has_its_own(name, &offices)) {
                for (ags, _) in members {
                    read(ags, &[ags])?;
                }
            } else {
                let places: Vec<&str> = members.iter().map(|(ags, _)| ags.as_str()).collect();
                read(places[0], &places)?;
            }
        }
    }
    Ok(json!({"rows":rows.finish()?,"districts":wanted.len(),"divided":divided,"municipalities":count}))
}
/// Whether an office of the district carries the name of the town. No office listed counts as yes: ask.
fn has_its_own(town: &str, offices: &[Value]) -> bool {
    let town = town.split(" (").next().unwrap_or(town);
    offices.is_empty() || offices.iter().any(|o| o["bezeichnung"].as_str().is_some_and(|b| b.contains(town)) || o["ort"].as_str() == Some(town))
}

#[test]
fn a_town_with_an_office_of_its_own_is_asked_for_with_its_neighbours() {
    let offices = [json!({"bezeichnung":"Stadtverwaltung Troisdorf","ort":"Troisdorf"}), json!({"bezeichnung":"Rhein-Sieg-Kreis","ort":"Siegburg"})];
    assert!(has_its_own("Troisdorf", &offices) && has_its_own("Siegburg", &offices) && !has_its_own("Much", &offices));
    assert!(has_its_own("Much", &[]));
    assert!(has_its_own("Rheinfelden (Baden)", &[json!({"bezeichnung":"Stadt Rheinfelden","ort":"Rheinfelden"})]));
}
