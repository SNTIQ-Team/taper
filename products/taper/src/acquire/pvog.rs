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
    exact_service: Option<String>,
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
                exact_service: r["exact_service"].as_str().map(str::to_owned),
                probes,
            })
        })
        .collect()
}
fn decode_response(status: u16, data: &[u8]) -> Result<Option<Value>> {
    if status == 404 {
        let error: Value =
            serde_json::from_slice(data).context("PVOG returned an unrecognized 404 response")?;
        // The code is the same for a withdrawn endpoint and for a unit that is gone. Only the message differs.
        let message = text(&error["message"]);
        ensure!(
            !message.contains("nicht länger aktiv") && (error["codeNumber"] != 1906 || message.contains("Resource konnte nicht gefunden werden")),
            "PVOG has withdrawn this endpoint: {message}"
        );
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(data)?))
}
pub(super) fn get(http: &mut Http, path: &str, params: &[(&str, &str)]) -> Result<Option<Value>> {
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

// A postcode can return only the first few localities in a neighbouring
// municipality. A second query by name is a hint, never a substitute for the AGS.
fn lookup_ars(http: &mut Http, ags: &str, zip: &str, name: Option<&String>) -> Result<Option<String>> {
    for query in [zip, name.map_or("", String::as_str)] {
        if query.is_empty() {
            continue;
        }
        let locations = get(http, "/v3/locations", &[("q", query)])?.unwrap_or_else(|| json!([]));
        if let Some(ars) = resolve_ars(&locations, ags)? {
            return Ok(Some(ars.to_owned()));
        }
    }
    Ok(None)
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
        // The text of tax certificates and visas can mention residence
        // permits too. Search returns the service title under 'name' in v7.
        if kind.name == "auslaenderbehoerde"
            && !["name", "title"].iter().any(|key| {
                let title = text(&current[*key]).to_lowercase();
                title.contains("aufenthaltserlaubnis") || title.contains("niederlassungserlaubnis")
            })
        {
            continue;
        }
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
            "{} {} {}",
            text(&current["name"]),
            text(&current["title"]),
            text(&current["description"])
        );
        if !probe.must.is_match(&info) && probe.required_leika.is_none() {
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
            // Code 03 identifies a contact point only.
            if u["isPublicDisplayAllowed"] == false
                || !matches!(text(&u["role"]["code"]), "01" | "02")
                || GLOBAL.is_match(title)
                || sntiq_taper::ingest::excludes_local_unit(&kind.name, title, &service_id)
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
    let mut names = BTreeMap::new();
    if let Some(dir) = geography {
        let mut reps = BTreeMap::new();
        for loc in read_rows(dir, "localities")? {
            let ags = code(&loc["municipality"]["key"])?;
            reps.entry(ags).or_insert(code(&loc["postalCode"])?);
        }
        for m in read_rows(dir, "municipalities")? {
            let ags = code(&m["key"])?;
            let name = text(&m["name"]).split(',').next().unwrap_or("").trim();
            if !name.is_empty() && !text(&m["type"]).contains("(unbewohnt)") {
                names.insert(ags.clone(), name.to_owned());
            }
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
        let ars = lookup_ars(http, ags, zip, names.get(ags))?;
        if let Some(ars) = ars.as_deref() {
            for kind in &kinds {
                let mut found = Vec::new();
                let mut ids = HashSet::new();
                if let Some(key) = &kind.exact_service {
                    // "Arbeit" in the name of an office (e.g. Sachbearbeitung)
                    // is not a service identity. Accept only the exact key, a
                    // municipal relation and an unconditional competent role.
                    let mut services=super::citizen::service_rows(http,ars,key)?;
                    if kind.name=="jobcenter" && ars.starts_with("14") {
                        services.extend(super::citizen::service_rows(http,ars,"99107066017000")?);
                    }
                    for service in services {
                        let lb = code(&service["id"])?;
                        if kind.name=="jobcenter" &&
                           !sntiq_taper::ingest::jobcenter_service(ags,&lb,text(&service["leika"])) {
                            continue
                        }
                        let units = get(http,"/v2/organisationunits/titles",
                            &[("ars",ars),("lbId",&lb)])?.context("PVOG service without office endpoint")?;
                        for u in units.as_array().context("missing exact PVOG office list")? {
                            let name = text(&u["title"]).trim();
                            if !name.is_empty() && super::citizen::responsible(u)
                                && !GLOBAL.is_match(name)
                                && !sntiq_taper::ingest::excludes_local_unit(&kind.name, name, &lb)
                                && ids.insert(code(&u["id"])?)
                            {
                                let mut office=u.clone();
                                office["service_key"]=service["leika"].clone();
                                found.push((office,json!(lb)));
                            }
                        }
                    }
                }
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
                    let mut record=json!({"ags":ags,"ars":ars,"kind":kind.name,"oe_id":u["id"],"oe_title":u["title"],"lb_id":lb,"ambiguous":found.len()>1});
                    if kind.exact_service.is_some() {
                        record["leika"]=u["service_key"].clone();
                        record["role"]=u["role"]["code"].clone();
                    }
                    comps.push(&record)?;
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
        let gone = r#"{"code":"NOT_FOUND","codeNumber":1906,"message":"Die angegebene Resource konnte nicht gefunden werden."}"#;
        assert!(decode_response(404, gone.as_bytes()).unwrap().is_none());
        assert!(decode_response(404, br#"{"code":"NOT_FOUND","codeNumber":1906,"message":"x"}"#).is_err());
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
