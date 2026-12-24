use super::{
    pvog::{AssignmentSource, add_assignment},
    *,
};
use crate::store::normalize;
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const URL: &str = "https://statistik.arbeitsagentur.de/DE/Navigation/Grundlagen/Klassifikationen/Regionale-Gliederungen/Gebietsstruktur-Traeger-Grundsicherung-Nav.html";

pub(super) struct Provider {
    unit: String,
    name: String,
    form: String,
    date: String,
    districts: BTreeSet<String>,
}

pub(super) fn load(db: &Connection, path: &Path) -> Result<Vec<Provider>> {
    let date = day(path)?;
    let mut areas: HashMap<String, Vec<Value>> = HashMap::new();
    let mut owners: HashMap<String, HashSet<String>> = HashMap::new();
    let mut split = HashSet::new();
    stream(&path.join("zuordnung.jsonl"), |r| {
        let district = s(&r, "kreis_ags").to_owned();
        let unit = s(&r, "traeger_nr").to_owned();
        let valid_code = |v:&str| v.len()==5 && v.bytes().all(|c| c.is_ascii_digit());
        anyhow::ensure!(valid_code(&district) && valid_code(&unit) && r["split"].is_boolean(),
            "invalid BA coverage key or split flag: {district}/{unit}");
        let unique=owners
            .entry(district.clone())
            .or_default()
            .insert(unit.clone());
        anyhow::ensure!(unique,"duplicate BA provider/area pair: {district}/{unit}");
        if r["split"] == true {
            split.insert(district);
        }
        areas.entry(unit).or_default().push(r);
        Ok(())
    })?;
    for district in &split {
        anyhow::ensure!(owners[district].len()>1,"split district {district} has only one listed provider");
    }
    // Resolve a reviewed, cross-district PVOG ambiguity before a service
    // relation can confer a provider number on the wrong municipal office.
    jobcenter_routes::reconcile(db, date, &owners)?;
    split.extend(
        owners
            .into_iter()
            .filter_map(|(district, units)| (units.len() > 1).then_some(district)),
    );
    let mut forms = HashMap::new();
    let mut pending = Vec::new();
    stream(&path.join("traeger.jsonl"), |r| {
        let unit = s(&r, "traeger_nr");
        let form = s(&r, "legal_form");
        anyhow::ensure!(
            !unit.is_empty() && forms.insert(unit.to_owned(), form.to_owned()).is_none(),
            "missing or duplicate BA provider number: {unit}"
        );
        let name = s(&r, "name");
        anyhow::ensure!(!name.trim().is_empty(), "empty BA provider name: {unit}");
        db.prepare_cached(
            "INSERT INTO ba_provider(number,name,legal_form,observed_on,source_url)
             VALUES (?,?,?,?,?)",
        )?
        .execute(params![unit, name, form, date, URL])?;
        let districts = areas.get(unit).map(Vec::as_slice).unwrap_or(&[]);
        let sole: Vec<_> = districts
            .iter()
            .map(|d| s(d, "kreis_ags"))
            .filter(|v| !split.contains(*v))
            .collect();
        let mut parent_ids = vec![];
        for district in &sole {
            db.prepare_cached("INSERT INTO ba_single_district(kreis_ags, number) VALUES (?,?)")?
                .execute(params![district, unit])?;
        }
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
        // A single observed municipal office can also be just one branch.
        // The BA register covers the provider's area, never a branch's area.
        if !parent_ids.is_empty() {
            pending.push(Provider {
                unit: unit.to_owned(),
                name: name.to_owned(),
                form: form.to_owned(),
                date: date.to_owned(),
                districts: sole.iter().map(|d| (*d).to_owned()).collect(),
            });
        }
        for &id in &parent_ids {
            db.prepare_cached("UPDATE authority SET legal_form=? WHERE id=?")?
                .execute(params![form, id])?;
            db.prepare_cached(
                "INSERT OR IGNORE INTO authority_external_id VALUES (?,'ba_traeger',?)",
            )?
            .execute(params![id, unit])?;
        }
        let standalone: Vec<_> = districts
            .iter()
            .map(|v| s(v, "kreis_ags"))
            .filter(|d| parent_ids.is_empty() || split.contains(*d))
            .collect();
        if !standalone.is_empty() {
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
    anyhow::ensure!(areas.keys().all(|unit|forms.contains_key(unit)),
                    "BA coverage references an unknown provider");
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
    Ok(pending)
}


pub(super) fn complete(
    db: &Connection,
    pending: Vec<Provider>,
    sgb2_bases: &BTreeMap<String, String>,
) -> Result<()> {
    correct_hanau(db, &pending)?;
    if pending.is_empty() {
        return Ok(());
    }
    let missing = geo::uncovered(db, "jobcenter")?;
    let benefits = geo::uncovered(db, "sgb2_traeger")?;
    let mut by_district = BTreeMap::<String, Vec<String>>::new();
    let mut places = db.prepare("SELECT kreis_ags,ags FROM gemeinde ORDER BY ags")?;
    for row in places.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))? {
        let (district, ags) = row?;
        if missing.contains(&ags) {
            by_district.entry(district).or_default().push(ags);
        }
    }
    for p in pending {
        let areas: Vec<_> = p
            .districts
            .iter()
            .filter_map(|d| by_district.get(d))
            .flatten()
            .collect();
        if areas.is_empty() {
            continue;
        }
        anyhow::ensure!(
            !p.name.trim().is_empty() && matches!(p.form.as_str(), "gE" | "zkT"),
            "missing BA identity for provider {}",
            p.unit
        );
        db.execute(
            "INSERT INTO authority(kind,name,name_norm,legal_form,source,source_url,fetched_at)
             VALUES ('jobcenter',?,?,?,'ba',?,?)",
            params![p.name, normalize(&p.name), p.form, URL, p.date],
        )?;
        let id = db.last_insert_rowid();
        db.execute(
            "INSERT INTO authority_external_id VALUES (?,'ba_traeger',?)",
            params![id, p.unit],
        )?;
        let reference = format!("traeger:{}", p.unit);
        for ags in areas {
            add_assignment(
                db,
                id,
                "jobcenter",
                "gemeinde",
                ags,
                0,
                AssignmentSource {
                    name: "ba",
                    date: &p.date,
                    reference: &reference,
                    url: URL,
                    derivation: Some("ba_traeger_only"),
                },
            )?;
            if benefits.contains(ags) {
                let basis = sgb2_bases
                    .get(ags.get(..2).context("invalid municipality AGS")?)
                    .context("missing SGB II register basis")?;
                db.execute(
                    "INSERT INTO competence(authority_id,kind,level,area,rank,source,observed_on,
                        source_ref,source_url,derivation,legal_basis)
                     VALUES (?,'sgb2_traeger','gemeinde',?,0,'ba',?,?,?,
                             'ba_traeger_only;sgb2_traeger_from_ba_register',?)",
                    params![id, ags, p.date, reference, URL, basis],
                )?;
            }
        }
    }
    Ok(())
}

/// The old OpenPLZ key 06435014 still points to Main-Kinzig-Kreis. Apply only
/// the reviewed exception, and only while both BA records match. A future
/// city key must use the normal district lookup.
fn correct_hanau(db: &Connection, pending: &[Provider]) -> Result<()> {
    let moved = db
        .prepare(
            "SELECT 1 FROM gemeinde g
         JOIN competence c ON c.area=g.ags AND c.level='gemeinde'
         JOIN competence ba ON ba.authority_id=c.authority_id AND ba.kind='jobcenter'
         WHERE g.ags='06435014' AND g.kreis_ags='06435' AND g.name_simple='Hanau'
           AND c.kind='sgb2_traeger' AND c.rank=0 AND c.source_ref='benefits:hanau-kreisfrei'
           AND ba.level='kreis' AND ba.area='06415' AND ba.source='ba' AND ba.rank=0
           AND ba.source_ref='traeger:43106' AND ba.observed_on >= '2026-01-01'",
        )?
        .exists([])?;
    if !moved {
        return Ok(());
    }
    let inherited = "kind='jobcenter' AND level='kreis' AND area='06435' AND rank=0
                     AND source='ba' AND source_ref='traeger:43102' AND observed_on >= '2026-01-01'";
    // Narrow the old district rule to its other members. Explicit PVOG assignments survive.
    db.execute(&format!(
        "INSERT OR IGNORE INTO competence(authority_id,kind,level,area,rank,source,
            observed_on,source_ref,source_url,derivation)
         SELECT c.authority_id,'jobcenter','gemeinde',g.ags,0,'ba',c.observed_on,c.source_ref,c.source_url,
                coalesce(c.derivation||';','')||'ba_hanau_territory_change'
         FROM (SELECT * FROM competence WHERE {inherited}) c JOIN gemeinde g
           ON g.kreis_ags=c.area AND g.ags<>'06435014'"),[])?;
    let narrowed = db.execute(&format!("DELETE FROM competence WHERE {inherited}"), [])? > 0;
    // A branch elsewhere in Main-Kinzig turns its BA coverage into a pending
    // gap filler. In that case there was no district row to narrow. Reserve
    // Hanau for its current provider before collecting the uncovered areas.
    let pending_district = pending.iter().any(|p| {
        p.unit == "43102" && p.districts.contains("06435") && p.date.as_str() >= "2026-01-01"
    });
    if !(narrowed || pending_district) || !geo::uncovered(db, "jobcenter")?.contains("06435014") {
        return Ok(());
    }
    db.execute(
        "INSERT INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,derivation)
         SELECT authority_id,'jobcenter','gemeinde','06435014',0,'ba',observed_on,source_ref,source_url,
                'ba_hanau_territory_change;ba_traeger_only'
         FROM competence WHERE kind='jobcenter' AND level='kreis' AND area='06415' AND rank=0
           AND source='ba' AND source_ref='traeger:43106' AND observed_on >= '2026-01-01'",
        [],
    )?;
    db.execute(
        "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
         SELECT scope_level,scope_key,'jobcenter',severity,text_de,source FROM caveat
         WHERE scope_level='gemeinde' AND scope_key='06435014' AND matter='sgb2_traeger'
           AND source='override:benefits:hanau-kreisfrei'",
        [],
    )?;
    Ok(())
}
