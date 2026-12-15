use super::{Http, Rows, read_rows};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::LazyLock,
};
const BASE: &str = "https://pvog.fitko.net/suchdienst/api";
static GLOBAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(?i)hotline|servicecenter|service-center").unwrap());
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn code(v: &Value) -> Result<String> {
    match v {
        Value::String(s) if !s.is_empty() => Ok(s.to_owned()),
        Value::Number(n) => Ok(n.to_string()),
        _ => anyhow::bail!("publisher omitted a record identifier"),
    }
}
struct Probe {
    q: String,
    must: Regex,
    deny: Option<Regex>,
    prefer: Option<Regex>,
    required: Option<Regex>,
    required_leika: Option<String>,
}
struct Kind {
    name: String,
    multi: bool,
    probes: Vec<Probe>,
}
fn rules(names: &[String]) -> Result<Vec<Kind>> {
    let rules: Vec<Value> = serde_json::from_str(include_str!("probes.json"))?;
    let rx = |v: &Value| -> Result<Option<Regex>> {
        v.as_str()
            .map(|s| Regex::new(&format!("(?i){s}")).map_err(Into::into))
            .transpose()
    };
    ensure!(
        names.iter().all(|k| rules.iter().any(|r| r["kind"] == *k)),
        "unknown PVOG authority kind"
    );
    rules
        .iter()
        .filter(|r| names.is_empty() || names.iter().any(|k| r["kind"] == *k))
        .map(|r| {
            let probes = r["probes"]
                .as_array()
                .context("missing probes")?
                .iter()
                .map(|p| {
                    Ok(Probe {
                        q: code(&p["q"])?,
                        required_leika: p["required_leika"].as_str().map(str::to_owned),
                        must: rx(&p["must_match"])?.context("missing predicate")?,
                        deny: rx(&p["deny"])?,
                        prefer: rx(&p["prefer"])?,
                        required: rx(&p["require"])?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Kind {
                name: code(&r["kind"])?,
                multi: r["multi"] == true,
                probes,
            })
        })
        .collect()
}
fn decode_response(status: u16, data: &[u8]) -> Result<Option<Value>> {
    if status == 404 {
        let error: Value =
            serde_json::from_slice(data).context("PVOG returned an unrecognized 404 response")?;
        ensure!(
            error["codeNumber"] != 1906 && !text(&error["message"]).contains("nicht länger aktiv"),
            "PVOG has withdrawn this endpoint"
        );
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(data)?))
}
fn get(http: &mut Http, path: &str, params: &[(&str, &str)]) -> Result<Option<Value>> {
    let reply = http.get(&format!("{BASE}{path}"), params)?;
    decode_response(reply.status, &reply.data)
}
fn resolve_ars<'a>(locations: &'a Value, ags: &str) -> Result<Option<&'a str>> {
    let mut candidates = std::collections::BTreeSet::new();
    for place in locations
        .as_array()
        .context("PVOG location array missing")?
    {
        let ars = place["ars"]
            .as_str()
            .context("PVOG location lacks an ARS")?;
        ensure!(
            ars.len() == 12 && ars.bytes().all(|b| b.is_ascii_digit()),
            "PVOG returned an invalid ARS"
        );
        if ars[..5] == ags[..5] && ars[9..] == ags[5..] {
            candidates.insert(ars);
        }
    }
    ensure!(
        candidates.len() <= 1,
        "PVOG lists multiple distinct ARS for the same municipality"
    );
    Ok(candidates.into_iter().next())
}
fn find_units(
    http: &mut Http,
    ars: &str,
    kind: &Kind,
    probe: &Probe,
) -> Result<Vec<(Value, Value)>> {
    let Some(svc) = get(
        http,
        &format!("/v7/servicedescriptions/{ars}"),
        &[("q", &probe.q), ("size", "10")],
    )?
    else {
        return Ok(vec![]);
    };
    let list = svc["serviceDescriptions"]["content"]
        .as_array()
        .context("PVOG service list missing")?;
    let mut result = Vec::new();
    let mut known = HashSet::new();
    for current in list {
        // Several federal services mention ID cards, including those issued at
        // embassies. The domestic issuance service has its own LeiKa key.
        if let Some(key) = &probe.required_leika
            && !current["leikakeys"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|item| item == key))
        {
            continue;
        }
        let info = format!(
            "{} {}",
            text(&current["title"]),
            text(&current["description"])
        );
        if !info.trim().is_empty() && !probe.must.is_match(&info) {
            continue;
        }
        let service_id = code(&current["id"])?;
        let Some(units) = get(
            http,
            "/v2/organisationunits/titles",
            &[("ars", ars), ("lbId", &service_id)],
        )?
        else {
            continue;
        };
        for u in units.as_array().context("PVOG unit list missing")? {
            let title = text(&u["title"]);
            if !matches!(text(&u["role"]["code"]), "01" | "02" | "03")
                || GLOBAL.is_match(title)
                || (kind.name == "jobcenter" && sntiq_taper::ingest::excludes_jobcenter(title))
                || probe.deny.as_ref().is_some_and(|r| r.is_match(title))
                || probe.required.as_ref().is_some_and(|r| !r.is_match(title))
            {
                continue;
            }
            if known.insert(code(&u["id"])?) {
                result.push((u.clone(), current["id"].clone()));
            }
        }
    }
    if let Some(rule) = &probe.prefer {
        result.sort_by_key(|(u, _)| !rule.is_match(text(&u["title"])));
    }
    if !kind.multi {
        result.truncate(1)
    }
    Ok(result)
}
pub fn collect(
    http: &mut Http,
    out: &Path,
    explicit: &[String],
    geography: Option<&Path>,
    land: Option<&str>,
    kinds: &[String],
) -> Result<Value> {
    let mut places = BTreeMap::new();
    if let Some(dir) = geography {
        let mut reps = BTreeMap::new();
        for loc in read_rows(dir, "localities")? {
            let ags = code(&loc["municipality"]["key"])?;
            reps.entry(ags).or_insert(code(&loc["postalCode"])?);
        }
        for m in read_rows(dir, "municipalities")? {
            let ags = code(&m["key"])?;
            let zip = reps
                .remove(&ags)
                .or_else(|| m["postalCode"].as_str().map(str::to_owned))
                .unwrap_or_default();
            places.insert(ags, zip);
        }
        places.extend(reps);
    }
    for pair in explicit {
        let (ags, zip) = pair.split_once('=').context("expected AGS=PLZ")?;
        places.insert(ags.to_owned(), zip.to_owned());
    }
    places.retain(|ags, _| land.is_none_or(|k| ags.starts_with(k)));
    ensure!(
        !places.is_empty()
            && places.iter().all(|(k, z)| k.len() == 8
                && k.bytes().all(|b| b.is_ascii_digit())
                && (z.is_empty() || z.len() == 5 && z.bytes().all(|b| b.is_ascii_digit()))),
        "unusable municipality or postal code"
    );
    let kinds = rules(kinds)?;
    let mut seen = HashSet::new();
    let mut comps = Rows::new(out, "competences")?;
    let mut units = Rows::new(out, "units")?;
    let mut misses = Rows::new(out, "misses")?;
    let mut done = Rows::new(out, "done")?;
    for (ags, zip) in &places {
        let locs = if zip.is_empty() {
            json!([])
        } else {
            get(http, "/v3/locations", &[("q", zip)])?.unwrap_or_else(|| json!([]))
        };
        let ars = resolve_ars(&locs, ags)?;
        if let Some(ars) = ars {
            for kind in &kinds {
                let mut found = Vec::new();
                let mut ids = HashSet::new();
                for p in &kind.probes {
                    for (u, lb) in find_units(http, ars, kind, p)? {
                        if ids.insert(code(&u["id"])?) {
                            found.push((u, lb));
                        }
                    }
                    if !found.is_empty() && !kind.multi {
                        break;
                    }
                }
                if found.is_empty() {
                    misses.push(&json!({"ags":ags,"kind":kind.name,"error":"no-unit"}))?;
                }
                for (u, lb) in &found {
                    let oe = code(&u["id"])?;
                    comps.push(&json!({"ags":ags,"ars":ars,"kind":kind.name,"oe_id":u["id"],"oe_title":u["title"],"lb_id":lb,"ambiguous":kind.multi && found.len()>1}))?;
                    if seen.insert(oe.clone())
                        && let Some(detail) =
                            get(http, "/v5/organisationunits/detail", &[("q", &oe)])?
                    {
                        units.push(&json!({"oe_id":u["id"],"detail":detail}))?
                    }
                }
            }
        } else {
            misses.push(&json!({"ags":ags,"error":"no-ars"}))?;
        }
        done.push(&json!({"ags":ags}))?;
    }
    Ok(
        json!({"municipalities":done.finish()?,"kinds":kinds.iter().map(|k|&k.name).collect::<Vec<_>>(),"competences":comps.finish()?,"units":units.finish()?,"misses":misses.finish()?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_withdrawn_endpoint_from_a_local_miss() {
        let withdrawn = br#"{"code":"NOT_FOUND","codeNumber":1906}"#;
        assert!(decode_response(404, withdrawn).is_err());
        assert!(
            decode_response(404, br#"{"code":"NOT_FOUND","message":"no matching unit"}"#)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn municipality_requires_its_exact_locality_and_one_distinct_ars() {
        let locations =
            json!([{"ars":"097790194194"},{"ars":"097790194194"},{"ars":"097790202202"}]);
        assert_eq!(
            resolve_ars(&locations, "09779194").unwrap(),
            Some("097790194194")
        );
        assert_eq!(resolve_ars(&locations, "09779193").unwrap(), None);
        let ambiguous = json!([{"ars":"097790194194"},{"ars":"097799999194"}]);
        assert!(resolve_ars(&ambiguous, "09779194").is_err());
    }
}
