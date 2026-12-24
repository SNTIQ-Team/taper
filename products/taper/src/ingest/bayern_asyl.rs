//! Service 386090325448. The official list for an office, the service page for
//! a municipality and, where needed, the district's own directory were read
//! together. A sample municipality on its own does not establish a district.
use super::{benefits, pvog, s};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::LazyLock};

static DATA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("bayern_asyl.json")).unwrap());
pub(crate) const METHOD: &str = "bayernportal_asyl_review";
const BASE: &str = "asylblg_behoerde";
const FAMILY: &str = "kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog')
    AND rank=0 AND conditions IS NULL AND level IN ('kreis','gemeinde')";

fn reference(kreis: &str, review: &Value) -> String {
    format!(
        "by-service:{}:{kreis}:{}",
        s(&DATA, "service"),
        s(&review["office"], "value")
    )
}

fn reviewed_office(db: &Connection, item: &Value) -> Result<Option<i64>> {
    let office = &item["office"];
    let matches = db
        .prepare_cached(
            "SELECT a.id FROM authority a JOIN authority_external_id e ON e.authority_id=a.id
             WHERE e.scheme=? AND e.value=? AND a.name=? AND a.valid_to IS NULL",
        )?
        .query_map(
            [s(office, "scheme"), s(office, "value"), s(office, "name")],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(match matches.as_slice() {
        [id] => Some(*id),
        _ => None,
    })
}

/// Materialize the eligible set before deletion. A benefit row must share
/// the same office, service and area as a reviewed base row, even when the
/// benefit happens to sort after the base row in the table.
fn replacement_sql(filter: &str) -> String {
    format!(
        "WITH eligible AS MATERIALIZED (
            SELECT rowid AS id,authority_id,kind,level,area,source,source_ref,observed_on
            FROM competence WHERE {FAMILY} AND substr(area,1,5)=?1 AND {filter}
         )
         DELETE FROM competence WHERE rowid IN (
            SELECT e.id FROM eligible e JOIN eligible b
              USING (authority_id,level,area,source,source_ref,observed_on)
            WHERE b.kind='asylblg_behoerde'
         ) RETURNING authority_id,kind,area"
    )
}

/// Touch only a reviewed office, service, district and family. In particular
/// keep reception, supervision and the same office's other services intact.
fn apply_one(db: &Connection, kreis: &str, item: &Value, left: &mut BTreeSet<i64>) -> Result<()> {
    let Some(target) = reviewed_office(db, item)? else {
        return Ok(());
    };
    // A row at another rank or with conditions uses the same primary key.
    // It would prevent insertion of the reviewed unconditional assignment.
    if db
        .prepare_cached(
            "SELECT 1 FROM competence WHERE authority_id=?1 AND substr(area,1,5)=?2
           AND level IN ('kreis','gemeinde')
           AND kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog')
           AND (conditions IS NOT NULL OR rank<>0) LIMIT 1",
        )?
        .exists(params![target, kreis])?
    {
        return Ok(());
    }
    let date = s(&DATA, "read_on");
    let mut affected = BTreeSet::new();
    let mut remove = db.prepare_cached(&replacement_sql(
        "observed_on<=?2
         AND authority_id IN (SELECT authority_id FROM authority_external_id WHERE scheme=?3 AND value=?4)
         AND ((source='bayernportal' AND derivation LIKE 'bayernportal_department_name_classification%'
                  AND source_ref=?5)
              OR (source='pvog' AND source_ref LIKE ?5||'@%' AND
                  (derivation LIKE 'asylblg_title_filter%' OR derivation LIKE 'pvog_local_service%')))"
    ))?;
    for old in item["superseded"].as_array().unwrap() {
        let mut rows = remove.query(params![
            kreis,
            date,
            s(old, "scheme"),
            s(old, "value"),
            s(old, "service")
        ])?;
        while let Some(row) = rows.next()? {
            left.insert(row.get(0)?);
            if row.get::<_, String>(1)? == BASE {
                affected.insert(row.get::<_, String>(2)?);
            }
        }
    }
    if affected.is_empty() {
        return Ok(());
    }
    // Keep exact PVOG observations and their original service URLs. The new
    // review can replace a title search or an organigram classification.
    let mut old = db.prepare_cached(&replacement_sql(
        "authority_id=?2
         AND observed_on<=?3 AND ((source='bayernportal' AND derivation LIKE 'bayernportal_department_name_classification%')
             OR (source='pvog' AND derivation LIKE 'asylblg_title_filter%' AND source_ref LIKE 'L100042.LB.175943@%'))"
    ))?;
    let mut old_rows = old.query(params![kreis, target, date])?;
    while let Some(row) = old_rows.next()? {
        if row.get::<_, String>(1)? == BASE {
            affected.insert(row.get::<_, String>(2)?);
        }
    }
    db.prepare_cached(&format!(
        "UPDATE competence SET derivation=derivation||';'||?3 WHERE {FAMILY}
         AND substr(area,1,5)=?1 AND authority_id=?2 AND source='pvog' AND observed_on<=?4
         AND source_ref LIKE 'L100042.LB.26624@%'
         AND (derivation LIKE 'pvog_local_service%' OR derivation LIKE 'asylblg_title_filter;%')
         AND instr(derivation,?3)=0"
    ))?
    .execute(params![kreis, target, METHOD, date])?;
    let direct = db
        .prepare_cached(
            "SELECT area FROM competence WHERE kind=? AND rank=0 AND conditions IS NULL
         AND substr(area,1,5)=? AND authority_id=?",
        )?
        .query_map(params![BASE, kreis, target], |r| r.get(0))?
        .collect::<rusqlite::Result<BTreeSet<String>>>()?;
    if affected.contains(kreis) {
        affected = if direct.is_empty() {
            BTreeSet::from([kreis.to_owned()])
        } else {
            db.prepare_cached("SELECT ags FROM gemeinde WHERE kreis_ags=? AND coalesce(kind,'') NOT LIKE '%(unbewohnt)%'")?
                .query_map([kreis], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
    }
    let primary = item
        .get("local_source")
        .unwrap_or(&item["service_directory"]);
    for area in affected.difference(&direct) {
        if direct.contains(kreis) {
            break;
        }
        pvog::add_assignment(
            db,
            target,
            BASE,
            if area == kreis { "kreis" } else { "gemeinde" },
            area,
            0,
            pvog::AssignmentSource {
                name: "override",
                date,
                reference: &reference(kreis, item),
                url: s(primary, "url"),
                derivation: Some(METHOD),
            },
        )?;
    }
    let mut message = item["note"].as_str().unwrap_or("").to_owned();
    if let Some(email) = item["service_contact"]["email"].as_str() {
        message = format!(
            "Für Asylbewerberleistungen nennt der Landkreis die E-Mail-Adresse {email}. {message}"
        );
    }
    if !message.trim().is_empty() {
        for kind in [BASE, "asylblg_grund", "asylblg_analog"] {
            db.prepare_cached(
                "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
                 VALUES ('authority',?,?,'info',?,?)",
            )?
            .execute(params![
                target.to_string(),
                kind,
                message.trim(),
                s(primary, "url")
            ])?;
        }
    }
    Ok(())
}

pub(super) fn apply(db: &Connection, sources: &Value, stamp: &str) -> Result<()> {
    if sources["bayernportal"] != "2026-06-11"
        || sources["pvog"] != "2026-06-10"
        || sources["pvog-contacts"] != DATA["read_on"]
        || sources["pvog-relations"] != DATA["read_on"]
    {
        return Ok(());
    }
    let mut left = BTreeSet::new();
    for (kreis, item) in DATA["reviews"].as_object().unwrap() {
        ensure!(
            kreis.starts_with("09") && kreis.len() == 5,
            "invalid Bavarian review {kreis}"
        );
        apply_one(db, kreis, item, &mut left)?;
    }
    benefits::derive(db, Some(METHOD))?;
    pvog::retire_unused(db, &left.into_iter().collect::<Vec<_>>(), stamp)
}

pub(crate) fn proof(row: &Value) -> Option<Value> {
    let kreis = s(row, "area").get(..5)?;
    let item = DATA["reviews"].get(kreis)?;
    let direct = row["source"] == "pvog"
        && s(row, "source_ref").starts_with("L100042.LB.26624@")
        && matches!(s(row, "observed_on"), "2026-06-10" | "2026-12-23");
    let reviewed = row["source"] == "override"
        && row["source_ref"] == reference(kreis, item)
        && row["source_url"]
            == item
                .get("local_source")
                .unwrap_or(&item["service_directory"])["url"];
    if !matches!(
        s(row, "kind"),
        "asylblg_behoerde" | "asylblg_grund" | "asylblg_analog"
    ) || !(direct || (reviewed && row["observed_on"] == DATA["read_on"]))
        || row["office_name"] != item["office"]["name"]
    {
        return None;
    }
    let mut result = json!({"kreis":kreis,"leika":DATA["leika"],"service":DATA["service"],"reviewed_on":DATA["read_on"],
        "scope":DATA["scope"], "listed_authority":item["listed_authority"],
        "service_directory":item["service_directory"], "service_example":item["service_example"]});
    for key in ["local_source", "service_contact", "note"] {
        if let Some(value) = item.get(key) {
            result[key] = value.clone();
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, Value) {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at)
              VALUES(2,'asylblg_behoerde','Leistungsstelle','leistungsstelle','bayernportal','2026-06-11');
            INSERT INTO authority_external_id VALUES
              (1,'pvog_oe','A'),(2,'bayernportal_oe','B');").unwrap();
        let item = json!({
            "office":{"scheme":"bayernportal_oe","value":"B","name":"Leistungsstelle"},
            "superseded":[{"scheme":"pvog_oe","value":"A","service":"L100042.LB.175943"}],
            "service_directory":{"url":"https://example.org/service"}
        });
        (db, item)
    }

    #[test]
    fn specialised_assignments_require_the_matching_base_before_replacement() {
        let (db, item) = setup();
        db.execute_batch("INSERT INTO competence(authority_id,kind,level,area,source,source_ref,observed_on,derivation) VALUES
          (1,'asylblg_grund','gemeinde','09123001','pvog','L100042.LB.175943@1','2026-06-10','asylblg_title_filter;benefit'),
          (1,'asylblg_behoerde','gemeinde','09123002','pvog','L100042.LB.175943@2','2026-06-10','asylblg_title_filter'),
          (1,'asylblg_grund','gemeinde','09123002','pvog','L100042.LB.175943@2','2026-06-10','asylblg_title_filter;benefit'),
          (1,'asylblg_analog','gemeinde','09123002','pvog','L100042.LB.175943@3','2026-06-10','asylblg_title_filter;benefit'),
          (2,'asylblg_analog','gemeinde','09123003','pvog','L100042.LB.175943@4','2026-06-10','asylblg_title_filter;benefit'),
          (1,'asylblg_behoerde','gemeinde','09123004','pvog','L100042.LB.175943@5','2027-01-03','asylblg_title_filter'),
          (1,'asylblg_analog','gemeinde','09123004','pvog','L100042.LB.175943@5','2026-06-10','asylblg_title_filter;benefit');").unwrap();
        apply_one(&db, "09123", &item, &mut BTreeSet::new()).unwrap();
        let rows: Vec<String> = db
            .prepare(
                "SELECT area || ':' || authority_id || ':' || kind
            FROM competence ORDER BY area,authority_id,kind",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                "09123001:1:asylblg_grund",
                "09123002:1:asylblg_analog",
                "09123002:2:asylblg_behoerde",
                "09123003:2:asylblg_analog",
                "09123004:1:asylblg_analog",
                "09123004:1:asylblg_behoerde",
            ]
        );
    }

    #[test]
    fn a_conditional_target_cannot_displace_the_unconditional_office() {
        let (db, item) = setup();
        db.execute_batch("INSERT INTO competence(authority_id,kind,level,area,source,source_ref,observed_on,derivation,conditions) VALUES
          (1,'asylblg_behoerde','gemeinde','09123001','pvog','L100042.LB.175943@1','2026-06-10','asylblg_title_filter',NULL),
          (2,'asylblg_behoerde','gemeinde','09123001','override','separate','2026-12-01',NULL,'{}');").unwrap();
        let mut left = BTreeSet::new();
        apply_one(&db, "09123", &item, &mut left).unwrap();
        assert!(left.is_empty());
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM competence WHERE conditions IS NULL AND authority_id=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
}
