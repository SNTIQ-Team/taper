use serde_json::{Value, json};
use std::collections::HashSet;
fn records<'a>(value: &'a Value, name: &str) -> Result<&'a Vec<Value>, String> {
    value[name]
        .as_array()
        .ok_or_else(|| format!("Missing array {name}"))
}
fn postal(value: &str, min: usize) -> bool {
    (min..=5).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

pub fn places(input: &Value) -> Result<Value, String> {
    let query = input["query"].as_str().unwrap_or("").trim();
    let mut rows = records(input, "matches")?.clone();
    for p in &mut rows {
        let code = p["plz"].as_str().unwrap_or_default();
        if !(postal(query, 3)
            && postal(code, 5)
            && code.starts_with(query)
            && (p["explicit_postcode"] == true
                || (query == code && p["explicit_postcode"] != false)))
        {
            p["plz"] = Value::Null;
        }
    }
    Ok(json!(rows))
}

pub fn search(input: &Value) -> Result<Value, String> {
    let q = input["query"].as_str().unwrap_or("").trim();
    let matches = records(input, "matches")?;
    let current = input["responseQuery"].as_str() == Some(q);
    let mut order: Vec<_> = if current {
        (0..matches.len()).collect()
    } else {
        vec![]
    };
    let wanted = q.to_lowercase();
    order.sort_by_key(|i| matches[*i]["name"].as_str().unwrap_or("").to_lowercase() != wanted);
    let partial = (3..5).contains(&q.len()) && postal(q, 3);
    let pick = (order.len() == 1 && !partial).then(|| order[0]);
    Ok(json!({"order":order,"pick":pick}))
}

pub fn authorities(input: &Value) -> Result<Value, String> {
    let kinds = records(input, "kinds")?;
    let records = &input["resolutions"];
    let mut done = HashSet::new();
    let mut sections = Vec::new();
    let mut focus = Vec::new();
    let mut ids = HashSet::new();
    for kind in kinds {
        let key = kind.as_str().ok_or("invalid kind")?;
        let r = &records[key];
        if r.is_null() {
            continue;
        }
        let resolved = r["resolved"].as_object();
        let offices = if resolved.is_some() {
            vec![r["resolved"].clone()]
        } else {
            r["candidates"].as_array().cloned().unwrap_or_default()
        };
        for office in offices
            .iter()
            .chain(r["supervisory"].as_array().into_iter().flatten())
        {
            if let Some(id) = office["id"].as_i64()
                && ids.insert(id)
            {
                focus.push(id)
            }
        }
        let Some(main) = offices.first() else {
            continue;
        };
        let grouped = if resolved.is_some() {
            let Some(id) = main["id"].as_i64() else {
                return Err("Resolved office has no ID".into());
            };
            if !done.insert(id) {
                continue;
            }
            kinds
                .iter()
                .filter(|k| {
                    k.as_str()
                        .is_some_and(|s| records[s]["resolved"]["id"].as_i64() == Some(id))
                })
                .collect::<Vec<_>>()
        } else {
            vec![kind]
        };
        sections.push(json!({"key":key,"kinds":grouped,"offices":offices}));
    }
    let missing = kinds.iter().all(|k| {
        k.as_str()
            .is_some_and(|s| records.get(s) == Some(&Value::Null))
    });
    Ok(json!({"sections":sections,"focus":focus,"allFailed":missing}))
}

pub fn courts(input: &Value) -> Result<Value, String> {
    let rows = records(input, "chain")?;
    let mut courts: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r["role"] == "court")
        .collect();
    courts.sort_by_key(|(_, r)| r["position"].as_i64().unwrap_or(0));
    let first = courts
        .iter()
        .find(|(_, r)| r["position"] == 1)
        .map(|(_, r)| &r["id"]);
    let order: Vec<_> = courts.iter().map(|(i, _)| i).collect();
    let prosecution: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (r["role"] == "prosecution").then_some(i))
        .collect();
    Ok(json!({"courts":order,"prosecution":prosecution,"first":first}))
}

pub fn tree_key(input: &Value) -> Result<Value, String> {
    let ids = records(input, "visible")?;
    let current = &input["id"];
    let index = ids
        .iter()
        .position(|v| v == current)
        .ok_or("Unknown focused node")?;
    let child = input["firstChild"].as_i64();
    let expanded = input["expanded"] == true;
    let (focus, action) = match input["key"].as_str().unwrap_or("") {
        "ArrowDown" => (ids.get(index + 1), None),
        "ArrowUp" => (index.checked_sub(1).and_then(|i| ids.get(i)), None),
        "Home" => (ids.first(), None),
        "End" => (ids.last(), None),
        "ArrowRight" if child.is_some() && !expanded => (Some(current), Some("open")),
        "ArrowRight" if child.is_some() && expanded => (Some(&input["firstChild"]), None),
        "ArrowLeft" if expanded => (Some(current), Some("close")),
        "ArrowLeft" if ids.contains(&input["parent"]) => (Some(&input["parent"]), None),
        _ => (None, None),
    };
    Ok(json!({"focus":focus,"action":action}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_postal_identity_and_stale_search_results_separate() {
        let rows = json!([{"name":"Berlin","plz":"10115"}]);
        assert!(places(&json!({"query":"Berlin","matches":rows})).unwrap()[0]["plz"].is_null());
        assert!(
            search(&json!({"query":"Ber","responseQuery":"Be","matches":rows})).unwrap()["pick"]
                .is_null()
        );
        assert!(
            search(&json!({"query":"101","responseQuery":"101","matches":rows})).unwrap()["pick"]
                .is_null()
        );
        assert_eq!(
            search(&json!({"query":"Berlin","responseQuery":"Berlin","matches":rows})).unwrap()["pick"],
            0
        );
    }
    #[test]
    fn an_unresolved_office_is_never_commingled_with_a_unique_resolution() {
        let r = json!({"a":{"resolved":{"id":3}},"b":{"candidates":[{"id":3},{"id":6}]},"c":{"resolved":{"id":3}}});
        let value = authorities(&json!({"kinds":["a","b","c"],"resolutions":r})).unwrap();
        assert_eq!(value["sections"][0]["kinds"], json!(["a", "c"]));
        assert_eq!(value["sections"][1]["kinds"], json!(["b"]));
        assert_eq!(value["focus"], json!([3, 6]));
    }
}
