use super::*;
use crate::store::normalize;
use indexmap::IndexMap;
use regex::Regex;
use rusqlite::params;
use std::collections::{BTreeSet, HashMap, HashSet};

fn rules(key: &str) -> Regex {
    Regex::new(&format!("(?i){}", REF[key].as_str().unwrap())).unwrap()
}
static ASYL_CORE: LazyLock<Regex> = LazyLock::new(|| rules("asyl_core"));
static ASYL_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    let rule = REF["asyl_noise"]
        .as_str()
        .unwrap()
        .replace("senioren(?!.*asyl)|", "");
    Regex::new(&format!("(?i){rule}")).unwrap()
});
fn noisy(title: &str) -> bool {
    ASYL_NOISE.is_match(title)
        || title.to_lowercase().lines().any(|line| {
            line.rsplit_once("senioren")
                .is_some_and(|(_, after)| !after.contains("asyl"))
        })
}
static ASYL_HIGHER: LazyLock<Regex> = LazyLock::new(|| rules("asyl_ober"));
static XII: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bSGB[\s-]*(?:XII|12)\b").unwrap());
static II: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\bJob[\s-]*center\b|\bSGB[\s-]*(?:II|2)\b|\b(?:XII|12)\s*(?:/|und|&)\s*(?:II|2)\b",
    )
    .unwrap()
});
pub fn excludes_jobcenter(name: &str) -> bool {
    XII.is_match(name) && !II.is_match(name)
}
fn street(addr: &Value) -> Option<String> {
    let street = s(addr, "street").trim();
    if street.is_empty() {
        return None;
    }
    let num = match &addr["houseNumber"] {
        Value::String(v) => v.trim().to_owned(),
        Value::Number(v) => v.to_string(),
        _ => String::new(),
    };
    let first = num.chars().next();
    if !(first.is_some_and(char::is_numeric)
        || num.len() == 1 && first.is_some_and(|c| c.is_ascii_alphabetic()))
    {
        return Some(street.into());
    }
    let compact = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_lowercase()
            .replace('–', "-")
    };
    let line = compact(street);
    let suffix = compact(&num);
    if line
        .strip_suffix(&suffix)
        .is_some_and(|p| !p.chars().next_back().is_some_and(char::is_numeric))
    {
        Some(street.into())
    } else {
        Some(format!("{street} {num}"))
    }
}
fn values<'a>(r: &'a Value, key: &str) -> &'a [Value] {
    r[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}
pub(super) struct AssignmentSource<'a> {
    pub name: &'a str,
    pub date: &'a str,
    pub reference: &'a str,
    pub url: &'a str,
    pub derivation: Option<&'a str>,
}
pub(super) fn add_assignment(
    db: &Connection,
    id: i64,
    kind: &str,
    level: &str,
    area: &str,
    rank: i64,
    evidence: AssignmentSource<'_>,
) -> Result<()> {
    let AssignmentSource {
        name: source,
        date,
        reference,
        url,
        derivation,
    } = evidence;
    db.prepare_cached("INSERT OR IGNORE INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,derivation,review_due) VALUES (?,?,?,?,?,?,?,?,?,?,NULL)")?.execute(params![id,kind,level,area,rank,source,date,reference,url,derivation])?;
    Ok(())
}
pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    let date = day(path)?;
    let mut units = HashMap::new();
    let mut excluded = HashSet::new();
    for file in pieces(path, "units")? {
        stream(&file, |v| {
            let oe = s(&v, "oe_id");
            if units.contains_key(oe) {
                return Ok(());
            }
            let record = &v["detail"];
            let location = &record["location"];
            let addresses = values(location, "addresses");
            let addr = addresses
                .iter()
                .find(|a| a["type"] == "Hausanschrift")
                .or(addresses.first())
                .unwrap_or(&Value::Null);
            let postal = addresses
                .iter()
                .find(|a| a["type"] == "Postanschrift")
                .map(|a| {
                    [
                        street(a),
                        a["zip"].as_str().map(str::to_owned),
                        a["city"].as_str().map(str::to_owned),
                    ]
                    .into_iter()
                    .flatten()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ")
                });
            let comm: HashMap<_, _> = values(location, "communications")
                .iter()
                .map(|v| (s(v, "name"), &v["value"]))
                .collect();
            let info = values(record, "additionalInformation")
                .iter()
                .find(|v| v["type"] == "INFO_TIMES")
                .map(|v| &v["text"]);
            let web = values(record, "internetAddresses")
                .first()
                .map(|v| &v["uri"]);
            let name = record["title"]
                .as_str()
                .filter(|v| !v.is_empty())
                .or(record["name"].as_str().filter(|v| !v.is_empty()))
                .unwrap_or("?");
            if excludes_jobcenter(name) {
                excluded.insert(oe.to_owned());
            }
            let args = [
                json!(name),
                json!(normalize(name)),
                json!(street(addr)),
                addr["zip"].clone(),
                addr["city"].clone(),
                json!(postal),
                json!(comm.get("Telefon")),
                json!(comm.get("Fax")),
                json!(comm.get("E-Mail")),
                json!(web),
                json!(info),
                addr["geo"]["latitude"].clone(),
                addr["geo"]["longitude"].clone(),
                json!(format!("pvog:organisationunit:{oe}")),
                json!(date),
                record["lastUpdate"].clone(),
            ];
            exec(
                db,
                "INSERT INTO authority(kind,name,name_norm,street,plz,city,postal_address,phone,fax,email,web,hours,lat,lon,source,source_url,fetched_at,source_updated_at) VALUES ('sonstige',?,?,?,?,?,?,?,?,?,?,?,?,?,'pvog',?,?,?)",
                &args,
            )?;
            let id = db.last_insert_rowid();
            units.insert(oe.to_owned(), id);
            db.prepare_cached(
                "INSERT OR IGNORE INTO authority_external_id VALUES (?,'pvog_oe',?)",
            )?
            .execute(params![id, oe])?;
            Ok(())
        })?;
    }
    let mut groups: IndexMap<(String, String), Vec<Value>> = IndexMap::new();
    let mut assigned: HashMap<i64, BTreeSet<String>> = HashMap::new();
    let mut add = |c: &Value, rank: i64, derived: Option<&str>| -> Result<Option<i64>> {
        let oe = s(c, "oe_id");
        let Some(&id) = units.get(oe) else {
            return Ok(None);
        };
        let kind = s(c, "kind");
        let ags = s(c, "ags");
        let service = c["lb_id"].as_str().filter(|v| !v.is_empty()).unwrap_or("?");
        let area = c["ars"].as_str().filter(|v| !v.is_empty()).unwrap_or(ags);
        add_assignment(
            db,
            id,
            kind,
            "gemeinde",
            ags,
            rank,
            AssignmentSource {
                name: "pvog",
                date,
                reference: &format!("{service}@{area}"),
                url: &format!("pvog:organisationunit:{oe}"),
                derivation: derived,
            },
        )?;
        assigned.entry(id).or_default().insert(kind.to_owned());
        Ok(Some(id))
    };
    for file in pieces(path, "competences")? {
        stream(&file, |c| {
            let kind = s(&c, "kind");
            if kind == "jobcenter"
                && (excluded.contains(s(&c, "oe_id")) || excludes_jobcenter(s(&c, "oe_title")))
            {
                return Ok(());
            }
            if kind == "asylblg_behoerde" {
                groups
                    .entry((s(&c, "ags").into(), kind.into()))
                    .or_default()
                    .push(c)
            } else {
                add(&c, 0, None)?;
            }
            Ok(())
        })?
    }
    let mut edges = BTreeSet::new();
    let mut ambiguous = vec![];
    for ((ags, kind), rows) in &groups {
        let mut seen = HashSet::new();
        let unique: Vec<_> = rows.iter().filter(|v| seen.insert(s(v, "oe_id"))).collect();
        let mut kept: Vec<_> = unique
            .iter()
            .copied()
            .filter(|v| ASYL_CORE.is_match(s(v, "oe_title")) && !noisy(s(v, "oe_title")))
            .collect();
        if kept.is_empty() {
            kept = unique
                .iter()
                .copied()
                .filter(|v| !noisy(s(v, "oe_title")))
                .collect()
        }
        if kept.is_empty() {
            kept = unique;
        }
        let (mut high, mut local): (Vec<_>, Vec<_>) = kept
            .into_iter()
            .partition(|v| ASYL_HIGHER.is_match(s(v, "oe_title")));
        if local.is_empty() {
            std::mem::swap(&mut high, &mut local)
        }
        if local.len() > 1 {
            ambiguous.push((ags, kind))
        }
        let mut locals = vec![];
        let mut higher = vec![];
        for v in local {
            if let Some(id) = add(v, 0, Some("asylblg_title_filter"))? {
                locals.push(id)
            }
        }
        for v in high {
            if let Some(id) = add(v, 1, Some("asylblg_title_filter_higher_level"))? {
                higher.push(id)
            }
        }
        for a in locals {
            for b in &higher {
                edges.insert((a, *b));
            }
        }
    }
    for (a, b) in edges {
        db.prepare_cached("INSERT OR IGNORE INTO authority_edge(from_authority,to_authority,relation,matter,note,delta,trust,source,source_url) VALUES (?,?,'supervision',NULL,'asylblg: übergeordnete Behörde',0.7,0.75,'pvog','https://pvog.fitko.net/suchdienst/api')")?.execute([a,b])?;
    }
    for (id, kinds) in assigned {
        if kinds.len() == 1 {
            db.prepare_cached("UPDATE authority SET kind=? WHERE id=? AND kind='sonstige'")?
                .execute(params![kinds.first(), id])?;
        }
    }
    for (ags, kind) in ambiguous {
        let msg = format!(
            "Für '{kind}' nennt der Zuständigkeitsfinder mehrere Stellen; die Praxis ist regional unterschiedlich. Bitte vor Antragstellung telefonisch bestätigen."
        );
        db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('gemeinde',?,?,'warn',?,'pvog')")?.execute(params![ags,kind,msg])?;
    }
    let msg = string(&REF["caveat_texts"]["AsylbLG in Bayern"]);
    db.execute("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) SELECT 'kreis',ags,'asylblg_behoerde','info',?,'sntiq' FROM kreis WHERE land_code='09'",[msg])?;
    db.execute_batch("DELETE FROM authority_external_id WHERE authority_id IN (SELECT a.id FROM authority a WHERE a.source='pvog' AND NOT EXISTS(SELECT 1 FROM competence c WHERE c.authority_id=a.id));DELETE FROM authority WHERE source='pvog' AND NOT EXISTS(SELECT 1 FROM competence c WHERE c.authority_id=authority.id)")?;
    Ok(())
}
