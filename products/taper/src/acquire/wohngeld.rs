//! Wohngeld offices from the PVOG Suchdienst, one exact-LeiKa lookup per Gemeinde.
//!
//! Method (tested by the research run codex-swarm/wohngeld on 30 sample Gemeinden, 2026-12-02):
//! 1. `/v3/servicedescriptions/leikaid?leikaIds=<key>&ars=<Gemeinde-ARS>&withOrgIds=true` — keep the
//!    local service descriptions (LB) whose `leikakeys` contain the exact key (99107023037000
//!    Erstantrag; Berlin additionally 11107023037900 Lastenzuschuss). Follow-up keys (Weiterleistung,
//!    Erhöhung, Änderung) are never taken as the initial-application office.
//! 2. `/v2/organisationunits/titles?ars=<ARS>&lbId=<LB>` — the territorial relation with its role
//!    (01 zuständige Stelle und Ansprechpunkt, 02 zuständige Stelle, 03 Ansprechpunkt only).
//! 3. `/v5/organisationunits/detail?q=<OE-ID>` — address and contacts, fetched once per OE.
//!
//! Every outcome is kept as a row (no county fallback): found, no_service, no_relation, contact_only.
//! Requests are paced by --delay-ms (default 350 ms; use 1000 for a full run) and archived by
//! content hash, so an interrupted run resumes by replaying the archive.
use super::{Rows, http::Http};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const BASE: &str = "https://pvog.fitko.net/suchdienst/api";
pub const INITIAL: &str = "99107023037000";
const BERLIN_OWNER: &str = "11107023037900";

fn get(http: &mut Http, path: &str, params: &[(&str, &str)]) -> Result<Option<Value>> {
    let reply = http.get(&format!("{BASE}{path}"), params)?;
    if reply.status == 404 {
        return Ok(None);
    }
    anyhow::ensure!(reply.status == 200, "PVOG answered HTTP {} for {path}", reply.status);
    Ok(Some(serde_json::from_slice(&reply.data)?))
}

/// Gemeinden (AGS, ARS) of a built register.
fn gemeinden(register: &Path, land: Option<&str>) -> Result<Vec<(String, String)>> {
    let db = rusqlite::Connection::open_with_flags(register, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut st = db.prepare("SELECT ags, ars FROM gemeinde WHERE (?1 IS NULL OR substr(ags,1,2)=?1) ORDER BY ags")?;
    let rows = st.query_map([land], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn collect(http: &mut Http, out: &Path, register: &Path, land: Option<&str>, places: &[String]) -> Result<Value> {
    let mut all = gemeinden(register, land)?;
    if !places.is_empty() {
        all.retain(|(ags, _)| places.contains(ags));
    }
    let mut rows = Rows::new(out, "wohngeld")?;
    let mut units = Rows::new(out, "units")?;
    let mut seen: BTreeMap<String, ()> = BTreeMap::new();
    let mut outcome: BTreeMap<&'static str, usize> = BTreeMap::new();
    for (ags, ars) in &all {
        let mut keys = vec![INITIAL];
        if ags.starts_with("11") {
            keys.push(BERLIN_OWNER);
        }
        let mut lbs = vec![];
        for key in &keys {
            for page in 0..20 {
                let p = page.to_string();
                let Some(v) = get(http, "/v3/servicedescriptions/leikaid", &[("leikaIds", key), ("ars", ars), ("withOrgIds", "true"), ("size", "50"), ("page", &p)])? else { break };
                for c in v["content"].as_array().into_iter().flatten() {
                    let exact = c["leikakeys"].as_array().is_some_and(|k| k.iter().any(|x| x.as_str() == Some(key)));
                    if exact && let Some(id) = c["id"].as_str() {
                        lbs.push(json!({"lb_id":id,"leika":key,"name":c["name"],"source_portals":c["sourcePortals"]}));
                    }
                }
                if v["last"].as_bool().unwrap_or(true) {
                    break;
                }
            }
        }
        let mut relations = vec![];
        for lb in &lbs {
            let id = lb["lb_id"].as_str().context("lb id")?;
            let Some(v) = get(http, "/v2/organisationunits/titles", &[("ars", ars), ("lbId", id)])? else { continue };
            for t in v.as_array().cloned().unwrap_or_else(|| v["content"].as_array().cloned().unwrap_or_default()) {
                let oe = t["id"].as_str().or(t["oeId"].as_str()).unwrap_or("").to_owned();
                if oe.is_empty() {
                    continue;
                }
                relations.push(json!({"lb_id":id,"leika":lb["leika"],"oe_id":oe,"title":t["title"],"role":t["role"].clone(),"raw":t}));
                if !seen.contains_key(&oe) {
                    seen.insert(oe.clone(), ());
                    let d = get(http, "/v5/organisationunits/detail", &[("q", &oe)])?;
                    units.push(&json!({"oe_id":oe,"detail":d}))?;
                }
            }
        }
        let status = if lbs.is_empty() {
            "no_service"
        } else if relations.is_empty() {
            "no_relation"
        } else {
            "found"
        };
        *outcome.entry(status).or_default() += 1;
        rows.push(&json!({"ags":ags,"ars":ars,"status":status,"service_descriptions":lbs,"relations":relations}))?;
    }
    let n = rows.finish()?;
    let u = units.finish()?;
    Ok(json!({"gemeinden":n,"units":u,"outcomes":outcome,"keys":[INITIAL,BERLIN_OWNER]}))
}
