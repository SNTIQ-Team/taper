use super::{
    pvog::{AssignmentSource, add_assignment},
    *,
};
use crate::store::normalize;
use rusqlite::params;
use std::collections::{BTreeSet, HashMap, HashSet};
const URL: &str = "https://statistik.arbeitsagentur.de/ Gebietsstruktur Grundsicherungstraeger";
pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    let date = day(path)?;
    let mut areas: HashMap<String, Vec<Value>> = HashMap::new();
    let mut owners: HashMap<String, HashSet<String>> = HashMap::new();
    let mut split = HashSet::new();
    stream(&path.join("zuordnung.jsonl"), |r| {
        let district = s(&r, "kreis_ags").to_owned();
        let unit = s(&r, "traeger_nr").to_owned();
        owners
            .entry(district.clone())
            .or_default()
            .insert(unit.clone());
        if r["split"] == true {
            split.insert(district);
        }
        areas.entry(unit).or_default().push(r);
        Ok(())
    })?;
    split.extend(
        owners
            .into_iter()
            .filter_map(|(district, units)| (units.len() > 1).then_some(district)),
    );
    let mut forms = HashMap::new();
    stream(&path.join("traeger.jsonl"), |r| {
        let unit = s(&r, "traeger_nr");
        let form = s(&r, "legal_form");
        forms.insert(unit.to_owned(), form.to_owned());
        let districts = areas.get(unit).map(Vec::as_slice).unwrap_or(&[]);
        let sole: Vec<_> = districts
            .iter()
            .map(|d| s(d, "kreis_ags"))
            .filter(|v| !split.contains(*v))
            .collect();
        let mut parent_ids = vec![];
        if !sole.is_empty() {
            let markers = std::iter::repeat_n("?", sole.len())
                .collect::<Vec<_>>()
                .join(",");
            let mut stmt=db.prepare_cached(&format!("SELECT DISTINCT c.authority_id FROM competence c WHERE c.kind='jobcenter' AND c.level='gemeinde' AND substr(c.area,1,5) IN ({markers})"))?;
            parent_ids = stmt
                .query_map(params_from_iter(&sole), |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
        let reference = format!("traeger:{unit}");
        for &id in &parent_ids {
            db.prepare_cached("UPDATE authority SET legal_form=? WHERE id=?")?
                .execute(params![form, id])?;
            db.prepare_cached(
                "INSERT OR IGNORE INTO authority_external_id VALUES (?,'ba_traeger',?)",
            )?
            .execute(params![id, unit])?;
        }
        if let [id] = parent_ids[..] {
            for district in &sole {
                add_assignment(
                    db,
                    id,
                    "jobcenter",
                    "kreis",
                    district,
                    0,
                    AssignmentSource {
                        name: "ba",
                        date,
                        reference: &reference,
                        url: URL,
                        derivation: Some("ba_traeger_area_inherited_by_office"),
                    },
                )?;
            }
        }
        let standalone: Vec<_> = districts
            .iter()
            .map(|v| s(v, "kreis_ags"))
            .filter(|d| parent_ids.is_empty() || split.contains(*d))
            .collect();
        if !standalone.is_empty() {
            let name = s(&r, "name");
            db.prepare_cached("INSERT INTO authority(kind,name,name_norm,legal_form,source,source_url,fetched_at) VALUES ('jobcenter',?,?,?,'ba',?,?)")?.execute(params![name,normalize(name),form,URL,date])?;
            let id = db.last_insert_rowid();
            db.prepare_cached(
                "INSERT OR IGNORE INTO authority_external_id VALUES (?,'ba_traeger',?)",
            )?
            .execute(params![id, unit])?;
            for d in standalone {
                add_assignment(
                    db,
                    id,
                    "jobcenter",
                    "kreis",
                    d,
                    0,
                    AssignmentSource {
                        name: "ba",
                        date,
                        reference: &reference,
                        url: URL,
                        derivation: None,
                    },
                )?;
            }
        }
        Ok(())
    })?;
    let mut stmt=db.prepare("SELECT e.authority_id,GROUP_CONCAT(DISTINCT e.value) FROM authority_external_id e WHERE e.scheme='ba_traeger' GROUP BY e.authority_id HAVING COUNT(DISTINCT e.value)>1")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, ids) = row?;
        let values: HashSet<_> = ids.split(',').map(|u| forms.get(u)).collect();
        if values.len() > 1 {
            db.prepare_cached("UPDATE authority SET legal_form=NULL WHERE id=?")?
                .execute([id])?;
            db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,'jobcenter','warn',?,'ba')")?.execute(params![id.to_string(),string(&REF["caveat_texts"]["Dieses Jobcenter"])])?;
        }
    }
    // A split district deliberately leaves the inheriting municipal office unqualified.
    let marked: BTreeSet<_> = areas
        .values()
        .flatten()
        .filter(|v| split.contains(s(v, "kreis_ags")))
        .map(|v| (s(v, "kreis_ags"), s(v, "kreis_name")))
        .collect();
    for (d, name) in marked {
        let msg = format!(
            "Der Kreis {name} ist auf mehrere Jobcenterbezirke aufgeteilt. Zuständigkeit bitte beim Jobcenter bestätigen."
        );
        db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('kreis',?,'jobcenter','warn',?,'ba')")?.execute([d,&msg])?;
    }
    Ok(())
}
