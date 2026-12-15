use crate::{competence, evidence::text, store::*};
use chrono::{SecondsFormat, Utc};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read, sync::LazyLock, time::Duration};
use url::form_urlencoded;
const MAX_BYTES: usize = 4 * 1024 * 1024;
static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .http_status_as_error(false)
        .build()
        .into()
});
static ACT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,100}$").unwrap());
static POSTAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{5}$").unwrap());
static AGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{8}$").unwrap());
const STATUSES: [&str; 12] = [
    "ok",
    "partial",
    "unavailable",
    "not_in_corpus",
    "not_found_in_searched_scope",
    "ambiguous_identity",
    "temporally_unresolved",
    "unsupported_temporal_request",
    "stale_snapshot",
    "integrity_check_failed",
    "upstream_representation_unusable",
    "invalid_argument",
];
/// Header names as Kerf writes them on the wire (X-Kerf-Snapshot); the HTTP client folds them
/// to lower case, the Python service passed the original spelling through in `metadata`.
fn wire_names(meta: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for (k, v) in meta.as_object().into_iter().flatten() {
        let name = k
            .split('-')
            .map(|part| {
                let mut c = part.chars();
                c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
            })
            .collect::<Vec<_>>()
            .join("-");
        out.insert(name, v.clone());
    }
    Value::Object(out)
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false)
}
fn invalid(reason: impl Into<String>) -> Error {
    Error::new("research_invalid", reason, json!({}))
}
fn query(fields: &[(&str, String)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
        .replace("%7E", "~")
        .replace('*', "%2A")
}
fn unavailable(reason: &str) -> Value {
    json!({"status":"unavailable","reason":reason})
}
fn law(route: &str) -> Value {
    let base =
        std::env::var("KERF_RESEARCH_URL").unwrap_or_else(|_| "http://127.0.0.1:8002".into());
    let url = format!("{}{route}", base.trim_end_matches('/'));
    let Ok(mut res) = AGENT.get(url).call() else {
        return unavailable("source_unavailable");
    };
    let code = res.status().as_u16();
    if !(200..300).contains(&code) {
        let mut raw = Vec::new();
        let read = res.body_mut().as_reader().take(8192).read_to_end(&mut raw);
        let error: Value = read
            .ok()
            .and_then(|_| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        let detail = error.get("detail").unwrap_or(&error);
        let reason = match text(&detail["status"]) {
            s @ ("integrity_check_failed"
            | "stale_snapshot"
            | "unsupported_temporal_request"
            | "temporally_unresolved") => s,
            _ => match code {
                404 => "not_in_corpus",
                409 => "ambiguous_identity",
                422 => "unsupported_request",
                _ => "source_unavailable",
            },
        };
        return merged(unavailable(reason), json!({"http_status":code}));
    }
    let mime = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_ascii_lowercase();
    let mut meta = json!({});
    for (k, v) in res.headers() {
        if k.as_str().starts_with("x-kerf-")
            && let Ok(val) = v.to_str()
        {
            meta[k.as_str()] = json!(val)
        }
    }
    let mut raw = Vec::new();
    if res
        .body_mut()
        .as_reader()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .is_err()
    {
        return unavailable("source_unavailable");
    }
    if raw.len() > MAX_BYTES {
        return unavailable("response_too_large");
    }
    let data = match mime.as_str() {
        "application/json" => match serde_json::from_slice::<Value>(&raw) {
            Ok(value) if value.is_object() => value,
            Ok(_) => return unavailable("upstream_representation_unusable"),
            Err(_) => return unavailable("source_unavailable"),
        },
        "text/plain" | "text/markdown" => match std::str::from_utf8(&raw) {
            Ok(body) => json!({"text":body,"metadata":wire_names(&meta)}),
            Err(_) => return unavailable("source_unavailable"),
        },
        _ => return unavailable("upstream_representation_unusable"),
    };
    // The upstream's own typed status is kept; an untyped one makes the answer unusable. Raw
    // Markdown has no JSON status: its explicit completeness header carries the consequence.
    let mut status = match data.get("status") {
        None => "ok".to_owned(),
        Some(Value::String(s)) if STATUSES.contains(&s.as_str()) => s.clone(),
        Some(_) => return unavailable("upstream_representation_unusable"),
    };
    if text(&meta["x-kerf-complete"]).eq_ignore_ascii_case("false") && status == "ok" {
        status = "partial".into();
    }
    json!({"status":status,"data":data,"representation":{"service":"kerf","route":route,"media_type":mime,"sha256":format!("{:x}",Sha256::digest(&raw)),"bytes":raw.len(),"retrieved_at":now(),"snapshot":meta["x-kerf-snapshot"],"source_metadata":meta}})
}
fn component(result: Result<Value>) -> Value {
    match result {
        Ok(mut result) => {
            result["request_scope"] = json!({});
            json!({"status":result["status"],"data":result})
        }
        Err(err) => json!({"status":"unavailable","reason":err.status,"detail":err.message}),
    }
}
pub fn research(db: &Store, params: &Value) -> Result<Value> {
    let mut s = params.clone();
    let limit = text(&s["limit"]).parse::<i64>().unwrap_or(10);
    s["limit"] = json!(limit);
    for k in [
        "q", "plz", "ortk", "matter", "ags", "kind", "act_id", "norm", "at", "known_at",
    ] {
        if s.get(k).is_some() && text(&s[k]).trim().is_empty() {
            return Err(invalid(format!("invalid scope value: {k}")));
        }
    }
    let has = |k: &str| s.get(k).is_some();
    if !["q", "act_id", "plz", "ags"].into_iter().any(has) {
        return Err(invalid("empty scope"));
    }
    if has("plz") != has("matter")
        || has("ags") != has("kind")
        || (has("ortk") && !has("plz"))
        || (has("norm") && !has("act_id"))
    {
        return Err(invalid("incomplete scope"));
    }
    for (k, re) in [("plz", &*POSTAL), ("ags", &*AGS), ("act_id", &*ACT)] {
        if has(k) && !re.is_match(text(&s[k])) {
            return Err(invalid(format!("invalid identity: {k}")));
        }
    }
    for k in ["q", "ortk", "matter", "kind", "norm"] {
        if text(&s[k]).chars().count() > (if k == "q" { 400 } else { 200 }) {
            return Err(invalid(format!("scope value too long: {k}")));
        }
    }
    if (has("at") || has("known_at"))
        && (!has("act_id") || ["q", "plz", "ags"].into_iter().any(has))
    {
        return Err(invalid("unsupported temporal request"));
    }
    if has("known_at") && !has("at") {
        return Err(invalid("known_at requires at"));
    }
    // `at` and `known_at` passed the request validation (crate::temporal); keep their
    // normalised forms as the Python service did (date.isoformat(), datetime.isoformat()).
    if let Some(day) = s["at"].as_str().map(str::to_owned) {
        let day = crate::temporal::day(&day).map_err(|_| invalid("at must be an ISO day"))?;
        s["at"] = json!(day);
    }
    if let Some(stamp) = s["known_at"].as_str().map(str::to_owned) {
        match crate::temporal::moment(&stamp) {
            Ok((iso, true)) => s["known_at"] = json!(iso),
            _ => return Err(invalid("known_at must include timezone")),
        }
    }
    let mut parts = json!({});
    if let Some(q) = s["q"].as_str() {
        let qs = query(&[
            ("q", q.into()),
            ("limit", limit.to_string()),
            ("norm_limit", limit.to_string()),
            ("catalog_limit", limit.to_string()),
        ]);
        parts["law_search"] = law(&format!("/search?{qs}"));
    }
    if let Some(id) = s["act_id"].as_str() {
        let fields: Vec<_> = [("norm", "norm"), ("at", "at"), ("as_of", "known_at")]
            .into_iter()
            .filter_map(|(k, key)| s[key].as_str().map(|v| (k, v.to_owned())))
            .collect();
        parts["law_text"] = law(&format!("/acts/{id}/markdown?{}", query(&fields)));
    }
    if s.get("plz").is_some() {
        let mut local = json!({"plz":s["plz"],"matter":s["matter"]});
        if s.get("ortk").is_some() {
            local["ortk"] = s["ortk"].clone()
        }
        parts["court"] = component(competence::court_chain(db, &local, "court_chain"));
    }
    if s.get("ags").is_some() {
        parts["authority"] = component(competence::authority(
            db,
            &json!({"ags":s["ags"],"kind":s["kind"]}),
            "authority_resolution",
        ));
    }
    let snapshots: BTreeSet<_> = parts
        .as_object()
        .unwrap()
        .iter()
        .filter(|(k, _)| k.starts_with("law_"))
        .filter_map(|(_, v)| v["representation"]["snapshot"].as_str())
        .filter(|v| !v.is_empty())
        .collect();
    let mut issues = vec![];
    if snapshots.len() > 1 {
        issues.push(json!({"reason":"mixed_snapshots","service":"kerf","snapshots":snapshots}));
    }
    let ok = issues.is_empty()
        && parts
            .as_object()
            .unwrap()
            .values()
            .all(|v| v["status"] == "ok");
    Ok(
        json!({"schema_version":1,"status":if ok{"ok"}else{"partial"},"issues":issues,"request_scope":s,"observed_at":now(),"snapshot_consistency":"per_component","components":parts,"relations":[],"relation_policy":"only_source_asserted_assignments; no_inferred_statutory_basis"}),
    )
}
