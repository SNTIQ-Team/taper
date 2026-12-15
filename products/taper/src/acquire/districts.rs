//! Address → Bezirk for the two city states whose offices are organised by district (Berlin,
//! Hamburg). 58 of 193 Berlin and 29 of 102 Hamburg postcodes span several Bezirke (research run
//! codex-swarm/bezirke, 2026-12-02), so a postcode alone cannot pick the district office.
//!
//! Sources (both official, open licence; refresh = run this source again, it is idempotent):
//! - Berlin: "Adressen Berlin" WFS 2.0.0, gdi.berlin.de/services/wfs/adressen_berlin, layer
//!   adressen_berlin (only typ = 'Adresse' with a house number), licence Datenlizenz Deutschland –
//!   Zero 2.0 (dl-de/zero-2-0). Paged by adressid, 25,000 features per page.
//! - Hamburg: "Zentraler AdressService – Hauskoordinaten", OGC API Features
//!   api.hamburg.de/datasets/v1/gages_vereinfacht/collections/hauskoordinaten, licence Datenlizenz
//!   Deutschland – Namensnennung 2.0 (dl-de/by-2-0), attribution "Freie und Hansestadt Hamburg,
//!   Landesbetrieb Geoinformation und Vermessung". Paged 10,000 items, geometry skipped.
//!
//! Output `districts.jsonl`, compacted: one row per (city, plz, street) when all its house numbers lie
//! in one Bezirk, else one row per house number (with suffix); plus `plz.jsonl` (plz → Bezirke).
use super::{Rows, http::Http};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const BERLIN: &str = "https://gdi.berlin.de/services/wfs/adressen_berlin";
const HAMBURG: &str = "https://api.hamburg.de/datasets/v1/gages_vereinfacht/collections/hauskoordinaten/items";
type Key = (String, String, String); // city ags, plz, street
type Points = BTreeMap<Key, BTreeMap<String, BTreeSet<String>>>; // -> bezirk -> house numbers

fn s(v: &Value) -> String {
    match v {
        Value::String(x) => x.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
use sntiq_taper::store::{norm_hnr, norm_street};

fn berlin(http: &mut Http, points: &mut Points) -> Result<usize> {
    let mut start = 0usize;
    let mut total = None;
    loop {
        let st = start.to_string();
        let v = http.json(
            BERLIN,
            &[("service", "WFS"), ("version", "2.0.0"), ("request", "GetFeature"), ("typeNames", "adressen_berlin:adressen_berlin"),
              ("sortBy", "adressid"), ("propertyName", "adressid,str_name,hnr,hnr_zusatz,plz,bez_nr,bez_name,typ"),
              ("count", "25000"), ("startIndex", &st), ("outputFormat", "application/json")],
        )?;
        let matched = v["numberMatched"].as_u64().context("Berlin WFS: numberMatched")? as usize;
        ensure!(*total.get_or_insert(matched) == matched, "Berlin WFS changed during paging");
        let features = v["features"].as_array().context("Berlin WFS: features")?;
        for f in features {
            let p = &f["properties"];
            if s(&p["typ"]) != "Adresse" || s(&p["hnr"]).is_empty() || s(&p["plz"]).len() != 5 || s(&p["bez_name"]).is_empty() {
                continue;
            }
            let hnr = format!("{}{}", s(&p["hnr"]), s(&p["hnr_zusatz"]));
            points
                .entry(("11000000".into(), s(&p["plz"]), norm_street(&s(&p["str_name"]))))
                .or_default()
                .entry(s(&p["bez_name"]))
                .or_default()
                .insert(norm_hnr(&hnr));
        }
        start += features.len();
        if features.is_empty() || start >= matched {
            break;
        }
    }
    Ok(total.unwrap_or(0))
}

fn hamburg(http: &mut Http, points: &mut Points) -> Result<usize> {
    let mut offset = 0usize;
    let mut total = None;
    loop {
        let off = offset.to_string();
        let v = http.json(
            HAMBURG,
            &[("f", "json"), ("limit", "10000"), ("offset", &off), ("skipGeometry", "true"),
              ("properties", "hausschluessel,strassenname,hausnummer,hausnummernzusatz,postleitzahl,bezirke")],
        )?;
        let matched = v["numberMatched"].as_u64().context("Hamburg OGC API: numberMatched")? as usize;
        ensure!(*total.get_or_insert(matched) == matched, "Hamburg dataset changed during paging");
        let features = v["features"].as_array().context("Hamburg OGC API: features")?;
        for f in features {
            let p = &f["properties"];
            if s(&p["hausnummer"]).is_empty() || s(&p["postleitzahl"]).len() != 5 || s(&p["bezirke"]).is_empty() {
                continue;
            }
            let hnr = format!("{}{}", s(&p["hausnummer"]), s(&p["hausnummernzusatz"]));
            points
                .entry(("02000000".into(), s(&p["postleitzahl"]), norm_street(&s(&p["strassenname"]))))
                .or_default()
                .entry(s(&p["bezirke"]))
                .or_default()
                .insert(norm_hnr(&hnr));
        }
        offset += features.len();
        if features.is_empty() || offset >= matched {
            break;
        }
    }
    Ok(total.unwrap_or(0))
}

pub fn collect(http: &mut Http, out: &Path) -> Result<Value> {
    let mut points = Points::new();
    let berlin_n = berlin(http, &mut points)?;
    let hamburg_n = hamburg(http, &mut points)?;
    let mut rows = Rows::new(out, "districts")?;
    let mut plz: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for ((city, code, street), by) in &points {
        plz.entry((city.clone(), code.clone())).or_default().extend(by.keys().cloned());
        if by.len() == 1 {
            let bezirk = by.keys().next().unwrap();
            rows.push(&json!({"city_ags":city,"plz":code,"street":street,"hnr":null,"bezirk":bezirk}))?;
        } else {
            for (bezirk, numbers) in by {
                for h in numbers {
                    rows.push(&json!({"city_ags":city,"plz":code,"street":street,"hnr":h,"bezirk":bezirk}))?;
                }
            }
        }
    }
    let n = rows.finish()?;
    let mut prow = Rows::new(out, "plz")?;
    let mut ambiguous = BTreeMap::new();
    for ((city, code), bez) in &plz {
        prow.push(&json!({"city_ags":city,"plz":code,"bezirke":bez}))?;
        if bez.len() > 1 {
            *ambiguous.entry(city.clone()).or_insert(0) += 1;
        }
    }
    prow.finish()?;
    Ok(json!({"berlin_features":berlin_n,"hamburg_features":hamburg_n,"rows":n,"plz":plz.len(),"ambiguous_plz":ambiguous,
        "licences":{"berlin":"dl-de/zero-2-0","hamburg":"dl-de/by-2-0, Freie und Hansestadt Hamburg, Landesbetrieb Geoinformation und Vermessung"}}))
}
