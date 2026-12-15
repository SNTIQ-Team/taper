use super::{Http, write_rows};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
const OPENPLZ: &str = "https://openplzapi.org/de";
const REPOSITORY: &str = "https://www.xrepository.de/api";
const LISTS: [(&str, &str); 2] = [
    ("gerichte", "urn:xoev-de:xjustiz:codeliste:gds.gerichte"),
    ("abh", "urn:de:xauslaender:codelist:abhkennung"),
];
fn genericode(xml: &str) -> Result<Vec<Value>> {
    let doc = roxmltree::Document::parse(xml)?;
    let mut rows = Vec::new();
    for list in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "SimpleCodeList")
    {
        for row in list.children().filter(|n| n.tag_name().name() == "Row") {
            let mut out = json!({});
            for val in row.children().filter(|n| n.tag_name().name() == "Value") {
                let name = val
                    .attribute("ColumnRef")
                    .context("genericode Value lacks ColumnRef")?;
                let cell = val
                    .children()
                    .find(|n| n.tag_name().name() == "SimpleValue")
                    .and_then(|n| n.text());
                out[name] = json!(cell);
            }
            rows.push(out);
        }
    }
    ensure!(!rows.is_empty(), "genericode has no rows");
    Ok(rows)
}
pub fn xrepository(http: &mut Http, out: &Path) -> Result<Value> {
    let mut receipt = json!({});
    for (name, urn) in LISTS {
        let metadata = http.json(
            &format!("{REPOSITORY}/codeliste/{urn}/gueltigeVersion"),
            &[],
        )?;
        let version = metadata["kennung"]
            .as_str()
            .context("publisher omitted version identifier")?;
        ensure!(
            !version.is_empty()
                && version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":._-".contains(&b)),
            "invalid version identifier"
        );
        let xml = http.bytes(
            &format!("{REPOSITORY}/version_codeliste/{version}/genericode"),
            &[],
        )?;
        let records = genericode(std::str::from_utf8(&xml)?)?;
        receipt[name] = json!({"version":version,"records":write_rows(out,name,records)?,"sha256":super::http::digest(&xml)});
    }
    Ok(receipt)
}
fn paged(http: &mut Http, path: &str) -> Result<Vec<Value>> {
    let mut all = Vec::new();
    for page in 1..=100000 {
        let body = http.get(
            &format!("{OPENPLZ}/{path}"),
            &[("page", &page.to_string()), ("pageSize", "50")],
        )?;
        if body.status == 404 {
            return Ok(all);
        }
        let rows: Vec<Value> = serde_json::from_slice(&body.data)?;
        let end = rows.len() < 50;
        all.extend(rows);
        if end {
            return Ok(all);
        }
    }
    anyhow::bail!("pagination exceeded upstream range")
}
pub fn openplz(http: &mut Http, out: &Path, land: Option<&str>) -> Result<Value> {
    let states: Vec<_> = paged(http, "FederalStates")?
        .into_iter()
        .filter(|v| land.is_none_or(|k| v["key"] == k))
        .collect();
    ensure!(!states.is_empty(), "no federal state matched");
    let mut receipt =
        json!({"states":write_rows(out,"federal_states",states.iter().cloned())?,"land":land});
    for (name, path) in [
        ("districts", "Districts"),
        ("municipalities", "Municipalities"),
        ("localities", "Localities"),
    ] {
        let mut rows = Vec::new();
        for state in &states {
            let key = state["key"].as_str().context("missing state key")?;
            rows.extend(paged(http, &format!("FederalStates/{key}/{path}"))?);
        }
        receipt[name] = json!(write_rows(out, name, rows)?);
    }
    Ok(receipt)
}
