//! What the PVOG names for the exact service of a kind in the municipalities where a built register has no
//! office of it. Every unit is kept as the portal gives it; the register chooses the one that answers
//! (ingest/pvog_local.rs). A description published for a whole Land is asked for once there. Which office
//! belongs to it is a relation of its own and read for each municipality.
use super::{Http, Rows, citizen::service_rows, pvog::get};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sntiq_taper::ingest::pvog_local::{best, kinds, offices, services, settled, uncovered};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn units(http: &mut Http, ars: &str, descriptions: &[Value]) -> Result<Vec<Value>> {
    let mut found = Vec::new();
    for service in descriptions {
        let id = service["id"].as_str().context("missing service id")?;
        let Some(list) = get(http, "/v2/organisationunits/titles", &[("ars", ars), ("lbId", id)])? else {
            continue;
        };
        for u in list.as_array().context("invalid PVOG office list")? {
            found.push(json!({
                "service":id, "leika":service["leika"], "oe":u["id"], "title":u["title"].as_str().unwrap_or_default().trim(), "role":u["role"]["code"],
                "public":u["isPublicDisplayAllowed"], "conditions":u["criteria"].as_array().map(Vec::len)
            }));
        }
    }
    Ok(found)
}

/// Descriptions of a whole Land by Land and service.
pub type Shared = BTreeMap<(String, &'static str), Vec<Value>>;
/// The services of the kind at a place and every unit the portal names for them, until `enough` is found. With
/// `own`, a town is asked for a description of its own also where that of the Land names an office.
pub fn ask(http: &mut Http, ars: &str, kind: &str, shared: &mut Shared, own: bool, enough: impl Fn(&[Value]) -> bool) -> Result<(Vec<Value>, Vec<Value>)> {
    let (mut descriptions, mut found) = (Vec::new(), Vec::new());
    for key in services(kind) {
        let land = (ars[..2].to_owned(), key);
        let mut list = shared.get(&land).cloned().unwrap_or_default();
        let mut named = units(http, ars, &list)?;
        if best(kind, &named).is_none() {
            // Not asked yet in this Land, or this town may have a description of its own.
            list = service_rows(http, ars, key)?;
            named = units(http, ars, &list)?;
            if let [one] = list.as_slice()
                && one["statewide"] == true
            {
                shared.insert(land, list.clone());
            }
        } else if own && !enough(&named) {
            let more: Vec<_> = service_rows(http, ars, key)?.into_iter().filter(|s| !list.iter().any(|l| l["id"] == s["id"])).collect();
            named.extend(units(http, ars, &more)?);
            list.extend(more);
        }
        descriptions.append(&mut list);
        found.append(&mut named);
        if enough(&found) {
            break;
        }
    }
    Ok((descriptions, found))
}

pub fn collect(
    http: &mut Http,
    out: &Path,
    register: &Path,
    wanted: &[String],
    land: Option<&str>,
    places: &[String],
) -> Result<Value> {
    ensure!(wanted.iter().all(|k| kinds().contains(&k.as_str())), "no local service is known for one of these kinds");
    let db = Connection::open_with_flags(register, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let all: Vec<(String, String)> = db
        .prepare("SELECT ags,ars FROM gemeinde ORDER BY ags")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut rows = Rows::new(out, "local")?;
    let mut records = Rows::new(out, "units")?;
    let mut read = BTreeSet::new();
    let mut outcomes = BTreeMap::<&str, BTreeMap<&str, usize>>::new();
    for kind in kinds().into_iter().filter(|k| wanted.is_empty() || wanted.iter().any(|w| w == k)) {
        let missing = uncovered(&db, kind)?;
        let mut shared = Shared::new();
        for (ags, ars) in &all {
            if !missing.contains(ags) || land.is_some_and(|l| !ags.starts_with(l)) || !(places.is_empty() || places.contains(ags)) {
                continue;
            }
            let (descriptions, found) = ask(http, ars, kind, &mut shared, false, |found| settled(kind, found))?;
            let chosen = offices(kind, &found);
            for unit in &chosen {
                let oe = unit["oe"].as_str().context("unit without an id")?;
                if read.insert(oe.to_owned()) {
                    let record = get(http, "/v5/organisationunits/detail", &[("q", oe)])?;
                    records.push(&json!({"oe_id":oe,"detail":record.unwrap_or_else(|| json!({"title":unit["title"]}))}))?;
                }
            }
            let status = if !chosen.is_empty() {
                "office"
            } else if descriptions.is_empty() {
                "no_service"
            } else {
                "no_office"
            };
            *outcomes.entry(kind).or_default().entry(status).or_default() += 1;
            rows.push(&json!({"ags":ags,"ars":ars,"kind":kind,"status":status,"services":descriptions,"units":found}))?;
            if rows.count % 200 == 0 {
                eprintln!("{} {kind} {ags}: {} rows, {} records", chrono::Local::now().format("%T"), rows.count, records.count);
            }
        }
    }
    Ok(json!({"rows":rows.finish()?,"units":records.finish()?,"outcomes":outcomes}))
}
