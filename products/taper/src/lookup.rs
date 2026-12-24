use crate::{
    evidence::{display, text},
    store::*,
};
use serde_json::{Value, json};

const COLUMNS: &str = "g.ags,g.name_simple AS name,g.kind,k.name AS kreis,l.name AS land,(SELECT COUNT(*) FROM gemeinde_plz p WHERE p.ags=g.ags) AS plz_count";
const DEFAULT_POSTCODE: &str = "(SELECT MIN(plz) FROM gemeinde_plz p WHERE p.ags=g.ags) AS plz";
const JOINS: &str =
    "FROM gemeinde g JOIN kreis k ON k.ags=g.kreis_ags JOIN land l ON l.code=k.land_code";

// German names are folded to ASCII by the source register. Match the longest contiguous
// block first, with the same earliest-left, earliest-right tie order as SequenceMatcher.
fn matched_letters(a: &[u8], b: &[u8]) -> usize {
    let mut best = (0, 0, 0);
    let mut preceding = vec![0; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let previous = preceding[j + 1];
            preceding[j + 1] = if x == y { diagonal + 1 } else { 0 };
            diagonal = previous;
            if preceding[j + 1] > best.2 {
                let n = preceding[j + 1];
                best = (i + 1 - n, j + 1 - n, n)
            }
        }
    }
    let (i, j, n) = best;
    if n == 0 {
        return 0;
    }
    n + matched_letters(&a[..i], &b[..j]) + matched_letters(&a[i + n..], &b[j + n..])
}
fn approximate(db: &Store, norm: &str, limit: i64) -> Result<Vec<Value>> {
    if limit <= 0 {
        return Ok(vec![]);
    }
    let names = db.rows("SELECT name_norm FROM gemeinde GROUP BY name_norm", &[])?;
    let mut scored = vec![];
    for r in names {
        let name = text(&r["name_norm"]);
        let total = (name.len() + norm.len()) as f64;
        if 2.0 * name.len().min(norm.len()) as f64 / total < 0.78 {
            continue;
        }
        let score = 2.0 * matched_letters(name.as_bytes(), norm.as_bytes()) as f64 / total;
        if score >= 0.78 {
            scored.push((score, name.to_owned()));
        }
    }
    scored.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    scored
        .into_iter()
        .take(limit as usize)
        .map(|(_, name)| {
            let mut hit = db
                .rows(
                    &format!(
                        "SELECT {COLUMNS},{DEFAULT_POSTCODE} {JOINS} WHERE g.name_norm=? LIMIT 1"
                    ),
                    &[json!(name)],
                )?
                .pop()
                .ok_or_else(|| {
                    Error::new(
                        "integrity_check_failed",
                        "place index entry is absent",
                        json!({}),
                    )
                })?;
            hit["fuzzy"] = json!(true);
            Ok(hit)
        })
        .collect()
}
pub fn search(db: &Store, s: &Value) -> Result<Value> {
    let q = text(&s["q"]).trim();
    if q.is_empty() {
        return Err(Error::invalid("q must not be blank", &["q"]));
    }
    let limit = text(&s["limit"]).trim().parse::<i64>().unwrap_or(10);
    let norm = normalize(q);
    if norm.is_empty() {
        return Ok(json!({"query":q,"query_kind":"name","matches":[],"court_register_only":[]}));
    }
    let literal = like_literal(&norm);
    let mut extra = vec![];
    let postal = q.chars().all(char::is_numeric) && (3..=5).contains(&q.chars().count());
    let mut matches = if postal {
        db.rows(&format!("SELECT DISTINCT {COLUMNS},pq.plz AS plz {JOINS} JOIN gemeinde_plz pq ON pq.ags=g.ags WHERE pq.plz LIKE ? || '%' ORDER BY g.population IS NULL,g.population DESC,pq.plz LIMIT ?"),&[json!(q),json!(limit)])?
    } else {
        let select = format!("SELECT {COLUMNS},{DEFAULT_POSTCODE} {JOINS}");
        let mut found=db.rows(&format!("{select} WHERE g.name_norm LIKE ? || '%' ESCAPE '!' ORDER BY (g.name_norm=?) DESC,g.population IS NULL,g.population DESC,g.name_norm,g.ags LIMIT ?"),&[json!(literal),json!(norm),json!(limit)])?;
        // A name out of use leads to the municipality of today, after those that have the name now.
        let room = limit - found.len() as i64;
        if room > 0 && crate::evidence::has_table(db, "gemeinde_former")? {
            let old = db.rows(&format!("SELECT {COLUMNS},{DEFAULT_POSTCODE},f.name AS former_name {JOINS} JOIN gemeinde_former f ON f.successor=g.ags WHERE f.name_norm LIKE ? || '%' ESCAPE '!' AND g.name_norm<>f.name_norm GROUP BY g.ags,f.name_norm ORDER BY (f.name_norm=?) DESC,f.name_norm,g.ags LIMIT ?"),&[json!(literal),json!(norm),json!(room)])?;
            let new: Vec<_> = old.into_iter().filter(|o| !found.iter().any(|f| f["ags"] == o["ags"])).collect();
            found.extend(new);
        }
        if found.is_empty() && norm.len() >= 3 {
            found=db.rows(&format!("{select} WHERE g.name_norm LIKE '%' || ? || '%' ESCAPE '!' ORDER BY g.population IS NULL,g.population DESC LIMIT ?"),&[json!(literal),json!(limit)])?
        }
        if found.is_empty() && norm.len() >= 4 {
            found = approximate(db, &norm, limit)?
        }
        extra=db.rows("SELECT plz,ort,ortk FROM jz_place WHERE ort_norm LIKE ? || '%' ESCAPE '!' AND gemeinde_ags IS NULL LIMIT ?",&[json!(literal),json!(limit)])?;
        for r in &mut extra {
            r["explicit_postcode"] = json!(false);
            r["place_id"] = json!(format!("place:jz:{}:{}", text(&r["plz"]), text(&r["ortk"])))
        }
        found
    };
    // A name search shows MIN(plz) only as display metadata (representative_plz); it is never
    // the user's chosen postcode, which only a postcode search returns (explicit_postcode).
    for v in &mut matches {
        v["place_id"] = json!(format!("place:ags:{}", display(&v["ags"])));
        v["representative_plz"] = v["plz"].clone();
        v["explicit_postcode"] = json!(postal);
        if !postal {
            v["plz"] = Value::Null;
        }
    }
    let kind = if postal { "postcode" } else { "name" };
    Ok(json!({"query":q,"query_kind":kind,"matches":matches,"court_register_only":extra}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn unrepresentable_localities_and_wildcards_cannot_select_arbitrary_records() {
        let db = Store {
            db: Connection::open_in_memory().unwrap(),
        };
        db.db
            .execute_batch(include_str!("ingest/schema.sql"))
            .unwrap();
        db.db.execute_batch("
            INSERT INTO land VALUES ('09','Bayern');
            INSERT INTO kreis VALUES ('09177','09','Erding','Landkreis',NULL);
            INSERT INTO gemeinde VALUES ('09177117','091771170117','09177','Erding','Erding','erding','Stadt',NULL);
            INSERT INTO gemeinde_plz VALUES ('09177117','85435');
            INSERT INTO court(court_id,jurisdiction,official_name,name_norm,kind,level,status,unit_type,source,observed_on)
            VALUES ('court:de:TEST','DE','Amtsgericht Erding','amtsgericht erding','amtsgericht','land','active','court','test','2026-11-26');
        ").unwrap();
        for term in ["омбудсмен", "東京", "🙂🙂", "%", "_"] {
            let found = search(&db, &json!({"q":term})).unwrap();
            assert!(found["matches"].as_array().unwrap().is_empty(), "{term}");
            assert!(
                found["court_register_only"].as_array().unwrap().is_empty(),
                "{term}"
            );
            let municipality =
                crate::places::resolve(&db, &json!({"purpose":"authority","q":term})).unwrap();
            assert_eq!(municipality["total"], 0, "{term}");
            let courts = crate::registry::search(&db, &json!({"q":term})).unwrap();
            assert_eq!(courts["total"], 0, "{term}");
        }
        let wrong_name = crate::places::resolve(
            &db,
            &json!({"purpose":"authority","plz":"85435","ort":"東京"}),
        )
        .unwrap();
        assert_eq!(wrong_name["total"], 0);
        assert_eq!(
            search(&db, &json!({"q":"Erd"})).unwrap()["matches"][0]["name"],
            "Erding"
        );
        assert_eq!(
            crate::registry::search(&db, &json!({"q":"Erding"})).unwrap()["total"],
            1
        );
    }
}
