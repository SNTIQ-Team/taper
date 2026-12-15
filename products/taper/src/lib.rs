mod benefit;
mod competence;
mod details;
mod evidence;
mod graph;
pub mod ingest;
mod lookup;
mod places;
mod registry;
mod research;
pub mod store;
mod temporal;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use store::*;
pub struct Route {
    pub path: &'static str,
    pub name: &'static str,
    pub keys: &'static [&'static str],
    pub required: &'static [&'static str],
}
impl Route {
    pub fn path_param(&self) -> Option<(&str, &str)> {
        let (base, key) = self.path.split_once('{')?;
        Some((base, key.strip_suffix('}')?))
    }
}
pub const ROUTES: &[Route] = &[
    Route {
        path: "/capabilities",
        name: "capabilities",
        keys: &[],
        required: &[],
    },
    Route {
        path: "/research",
        name: "research",
        keys: &[
            "q", "limit", "plz", "ortk", "matter", "ags", "kind", "act_id", "norm", "at",
            "known_at",
        ],
        required: &[],
    },
    Route {
        path: "/graph",
        name: "graph",
        keys: &["v"],
        required: &[],
    },
    Route {
        path: "/places",
        name: "search_places",
        keys: &["q", "limit"],
        required: &["q"],
    },
    Route {
        path: "/courts/{court_id}",
        name: "court_detail",
        keys: &["court_id"],
        required: &["court_id"],
    },
    Route {
        path: "/authorities/{authority_id}",
        name: "authority_detail",
        keys: &["authority_id", "snapshot_id"],
        required: &["authority_id"],
    },
    Route {
        path: "/resolve/authority",
        name: "authority_resolution",
        keys: &[
            "kind", "ags", "place_id", "snapshot_id", "status", "months_of_stay", "facility",
            "benefit_chapter", "ewf", "age_limit_reached", "status_since", "as_of", "plz", "street",
            "house_number",
        ],
        required: &["kind"],
    },
    Route {
        path: "/resolve/competence",
        name: "competence_resolve",
        keys: &[
            "place_id", "matter", "kind", "snapshot_id", "status", "months_of_stay", "facility",
            "benefit_chapter", "ewf", "age_limit_reached", "status_since", "as_of", "plz", "street",
            "house_number",
        ],
        required: &["place_id"],
    },
    Route {
        path: "/resolve/court",
        name: "court_chain",
        keys: &["matter", "plz", "ort", "ortk", "place_id", "snapshot_id"],
        required: &["matter"],
    },
    Route {
        path: "/courts",
        name: "court_search",
        keys: &["q", "kind", "land", "level", "status", "limit", "offset"],
        required: &[],
    },
    Route {
        path: "/courts/mapping",
        name: "court_mapping",
        keys: &["limit", "offset"],
        required: &[],
    },
    Route {
        path: "/courts/lookup",
        name: "court_lookup",
        keys: &["name", "ecli", "xjustiz", "authority_id", "land"],
        required: &[],
    },
    Route {
        path: "/health",
        name: "health",
        keys: &[],
        required: &[],
    },
    Route {
        path: "/version",
        name: "version",
        keys: &[],
        required: &[],
    },
    Route {
        path: "/stats",
        name: "stats",
        keys: &[],
        required: &[],
    },
    Route {
        path: "/sources",
        name: "sources",
        keys: &[],
        required: &[],
    },
    Route {
        path: "/matters",
        name: "matters",
        keys: &[],
        required: &[],
    },
    Route {
        path: "/resolve/place",
        name: "place_resolve",
        keys: &["purpose", "q", "plz", "ort", "ags", "limit", "snapshot_id"],
        required: &["purpose"],
    },
];
const TEMPORAL: &[&str] = &[
    "at",
    "as_of",
    "asof",
    "valid_at",
    "known_at",
    "date",
    "on",
    "valid_from",
    "valid_to",
    "valid_until",
    "historical",
    "history",
    "stichtag",
    "point_in_time",
    "timestamp",
    "observed_at",
    "version",
];
pub fn status_code(s: &str) -> u16 {
    match s {
        "not_found_in_searched_scope" | "not_in_corpus" => 404,
        "invalid_argument" | "unsupported_temporal_request" => 400,
        "stale_snapshot" => 409,
        "temporally_unresolved" => 422,
        "unavailable" | "integrity_check_failed" => 503,
        "upstream_representation_unusable" => 502,
        _ => 200,
    }
}
fn validation(route: &Route, scope: &Value, query: &Value) -> Result<()> {
    let _ = scope
        .as_object()
        .ok_or_else(|| Error::invalid("arguments must be an object", &[]))?;
    let query = query
        .as_object()
        .ok_or_else(|| Error::invalid("arguments must be an object", &[]))?;
    let path_key = route.path_param().map(|(_, key)| key);
    let unknown: Vec<_> = query
        .keys()
        .filter(|k| Some(k.as_str()) == path_key || !route.keys.contains(&k.as_str()))
        .map(String::as_str)
        .collect();
    let repeated: Vec<_> = query
        .iter()
        .filter(|(_, v)| v.is_array())
        .map(|(k, _)| k.as_str())
        .collect();
    if !unknown.is_empty() || !repeated.is_empty() {
        let times: Vec<_> = unknown
            .iter()
            .copied()
            .filter(|k| TEMPORAL.contains(k))
            .collect();
        if !times.is_empty() {
            return Err(Error::new(
                "unsupported_temporal_request",
                format!(
                    "this resolver is current_only; historical arguments are not implemented and are never ignored: {}",
                    times.join(", ")
                ),
                json!({"unknown_arguments":unknown,"repeated_arguments":repeated,"temporal_arguments":times}),
            ));
        }
        let mut parts = vec![];
        if !unknown.is_empty() {
            parts.push(format!("unknown arguments: {}", unknown.join(", ")))
        }
        if !repeated.is_empty() {
            parts.push(format!("repeated arguments: {}", repeated.join(", ")))
        }
        let mut keys = route
            .keys
            .iter()
            .copied()
            .filter(|k| Some(*k) != path_key)
            .collect::<Vec<_>>();
        keys.sort();
        return Err(Error::new(
            "invalid_argument",
            parts.join("; "),
            json!({"unknown_arguments":unknown,"repeated_arguments":repeated,"allowed_arguments":keys}),
        ));
    }
    let mut problems = vec![];
    let mut missing = vec![];
    let mut invalid = vec![];
    for key in route.keys {
        let present = scope.get(*key);
        if present.is_none() && route.required.contains(key) {
            missing.push(*key);
            problems.push(json!({"name":key,"reason":"Field required","type":"missing"}));
            continue;
        }
        let Some(val) = present.and_then(Value::as_str) else {
            continue;
        };
        let bounds = match (route.name, *key) {
            ("research", "limit") => Some((1, 25)),
            ("search_places", "limit") => Some((1, 100)),
            ("place_resolve", "limit") => Some((1, 100)),
            ("court_search", "limit") => Some((1, 200)),
            ("court_mapping", "limit") => Some((1, 5000)),
            (_, "offset") => Some((0, i64::MAX)),
            (_, "authority_id") => Some((i64::MIN, i64::MAX)),
            _ => None,
        };
        let len = match *key {
            "q" if route.name == "research" => Some(400),
            "v" if route.name == "graph" => Some(16),
            "snapshot_id" => Some(120),
            "q" | "name" => Some(200),
            "ecli" => Some(120),
            "xjustiz" => Some(12),
            _ => None,
        };
        let condition = if route.name == "research" && *key == "at" {
            temporal::day(val).err()
        } else if route.name == "research" && *key == "known_at" {
            temporal::moment(val).err()
        } else if let Some((min, max)) = bounds {
            match val.trim().parse::<i64>() {
                Err(_) => Some((
                    "int_parsing",
                    "Input should be a valid integer, unable to parse string as an integer".into(),
                )),
                Ok(x) if x < min => Some((
                    "greater_than_equal",
                    format!("Input should be greater than or equal to {min}"),
                )),
                Ok(x) if x > max => Some((
                    "less_than_equal",
                    format!("Input should be less than or equal to {max}"),
                )),
                _ => None,
            }
        } else if matches!(route.name, "research" | "search_places") && *key == "q" && val.is_empty() {
            Some((
                "string_too_short",
                "String should have at least 1 character".into(),
            ))
        } else {
            len.filter(|max| val.chars().count() > *max).map(|max| {
                (
                    "string_too_long",
                    format!("String should have at most {max} characters"),
                )
            })
        };
        if let Some((kind, reason)) = condition {
            invalid.push(*key);
            problems.push(json!({"name":key,"reason":reason,"type":kind}));
        }
    }
    if !problems.is_empty() {
        missing.sort();
        invalid.sort();
        let mut parts = vec![];
        if !missing.is_empty() {
            parts.push(format!("missing arguments: {}", missing.join(", ")))
        }
        if !invalid.is_empty() {
            parts.push(format!("invalid arguments: {}", invalid.join(", ")))
        }
        return Err(Error::new(
            "invalid_argument",
            parts.join("; "),
            json!({"missing_arguments":missing,"invalid_arguments":invalid,"problems":problems}),
        ));
    }
    Ok(())
}
pub fn query_scope(query: &str) -> Value {
    let mut pairs = BTreeMap::<String, Vec<String>>::new();
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        pairs
            .entry(k.into_owned())
            .or_default()
            .push(v.into_owned());
    }
    Value::Object(
        pairs
            .into_iter()
            .map(|(k, v)| (k, if v.len() == 1 { json!(v[0]) } else { json!(v) }))
            .collect(),
    )
}
fn execute(store: &Store, route: &Route, scope: &Value) -> Result<Value> {
    if let Some(wanted) = scope["snapshot_id"].as_str() {
        let snap = store.snapshot();
        if snap["snapshot_id"] != wanted {
            return Err(Error::new(
                "stale_snapshot",
                "the requested snapshot is not the one this service serves",
                json!({"requested_snapshot_id":wanted,"current_snapshot_id":snap["snapshot_id"]}),
            ));
        }
    }
    match route.name{
        "health"=>{store.rows("SELECT 1 FROM build_info LIMIT 1",&[])?;Ok(json!({"status":"ok"}))},
        "version"=>Ok(merged(store.snapshot(),json!({"dataset":"SNTIQ Taper"}))),
        "sources"=>Ok(json!(store.rows("SELECT source,COUNT(*) AS authorities FROM authority WHERE valid_to IS NULL GROUP BY source ORDER BY authorities DESC",&[])?)),
        "matters"=>Ok(json!(store.rows("SELECT code,label_de,grp,core FROM matter ORDER BY core DESC,grp",&[])?)),
        "stats"=>{let mut stats=json!({"counting_note":"authorities_active counts every active node: offices, court register cards and organigram units (departments, sections)"});
            for (name,rows) in [("authorities_active","authority WHERE valid_to IS NULL"),("court_chain_links","court_chain"),("places","jz_place"),("competences","competence"),("parent_edges","authority_edge WHERE relation='parent'"),("eu_authorities","authority WHERE valid_to IS NULL AND kind LIKE 'eu_%'"),("eu_edges","authority_edge WHERE source='eu_curated'"),("caveats","caveat")]{stats[name]=json!(store.count(&format!("SELECT count(*) FROM {rows}"),&[])?);}
            if store.count("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='court'",&[])?!=0 {stats["courts"]=json!(store.count("SELECT count(*) FROM court",&[])?);stats["courts_active"]=json!(store.count("SELECT count(*) FROM court WHERE status='active' AND unit_type='court'",&[])?);}
            Ok(stats)
        },
        "place_resolve"=>places::resolve(store,scope),
        "authority_resolution"=>competence::authority(store,scope,route.name),
        "competence_resolve"=>competence::resolve(store,scope),
        "authority_detail"=>details::authority(store,scope),
        "court_detail"=>details::court(store,scope),
        "research"=>research::research(store,scope),
        "capabilities"=>Ok(serde_json::from_str(include_str!("capabilities.json")).expect("compiled contract")),
        "graph"=>graph::graph(store),
        "search_places"=>lookup::search(store,scope),
        "court_chain"=>competence::court_chain(store,scope,route.name),
        "court_search"=>registry::search(store,scope),
        "court_lookup"=>registry::lookup(store,scope),
        "court_mapping"=>registry::mapping(store,scope),
        _=>Err(Error::new("unavailable","unsupported operation",json!({})))
    }
}
pub fn request(database: &Path, path: &str, scope: Value) -> (u16, Value) {
    let path = path
        .strip_prefix("/taper/")
        .map(|s| format!("/{s}"))
        .unwrap_or_else(|| path.to_owned());
    let mut all = scope.clone();
    let route = ROUTES.iter().find(|r| r.path == path).or_else(|| {
        ROUTES.iter().find(|r| {
            let Some((base, key)) = r.path_param() else {
                return false;
            };
            let Some(raw) = path.strip_prefix(base) else {
                return false;
            };
            let value = percent_encoding::percent_decode_str(raw).decode_utf8_lossy();
            if value.is_empty() || value.contains('/') {
                return false;
            }
            all[key] = json!(value);
            true
        })
    });
    let Some(route) = route else {
        return (404, json!({"detail":"Not Found"}));
    };
    match validation(route, &all, &scope)
        .and_then(|_| Store::open(database))
        .and_then(|db| execute(&db, route, &all))
    {
        Ok(body) => (body["status"].as_str().map_or(200, status_code), body),
        Err(e) if e.status == "research_invalid" => (
            422,
            json!({"detail":{"status":"invalid_request","reason":e.message}}),
        ),
        Err(e) => {
            let code = status_code(e.status);
            let body = envelope(
                if route.name == "research" {
                    "combined"
                } else {
                    route.name
                },
                e.status,
                &all,
                Value::Null,
                merged(
                    json!({"warnings":[e.message],"error":{"message":e.message}}),
                    e.details,
                ),
            );
            (code, body)
        }
    }
}
