//! Request facts, row conditions and routing between benefit kinds. Mirrors
//! `api/benefit.py` of the Python service line for line; both are checked for identical answers.
use crate::store::*;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const FACTS: &[&str] = &[
    "status", "months_of_stay", "facility", "benefit_chapter", "ewf", "age_limit_reached", "status_since", "as_of",
    "plz", "street", "house_number",
];
pub const STATUS: &[&str] = &[
    "asylum_seeker", "duldung", "ausreisepflichtig", "other_asylblg", "recognised", "residence_title_24", "resident", "eu_excluded",
];
pub const FACILITY: &[&str] = &[
    "none", "kommunale_unterkunft", "land_aufnahme", "stationaer", "teilstationaer", "ambulant_betreut", "besondere_wohnform",
];
/// derived fact -> the request fact a client gives for it
pub fn source_fact(name: &str) -> &str {
    match name {
        "phase" => "facility",
        "chapter_group" => "benefit_chapter",
        "months_since_status" => "status_since",
        "bezirk" => "address",
        other => other,
    }
}
fn date_ok(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
        && chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").is_ok()
}
fn digits(v: &str) -> Option<i64> {
    if v.is_empty() || !v.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(v.parse::<i64>().unwrap_or(i64::MAX))
}
fn month_index(v: &str) -> i64 {
    v[..4].parse::<i64>().unwrap_or(0) * 12 + v[5..7].parse::<i64>().unwrap_or(0)
}
/// Parse and check the facts of a request. Returns the given facts (typed) or the names that are
/// malformed.
pub fn parse(s: &Value, day: &str) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    let mut bad = vec![];
    for name in FACTS {
        let Some(raw) = s.get(*name).and_then(Value::as_str) else { continue };
        let v = raw.trim();
        let parsed = match *name {
            "status" => STATUS.contains(&v).then(|| json!(v)),
            "facility" => FACILITY.contains(&v).then(|| json!(v)),
            "months_of_stay" => digits(v).filter(|n| *n <= 600).map(|n| json!(n)),
            "benefit_chapter" => digits(v).filter(|n| (3..=9).contains(n)).map(|n| json!(n)),
            "plz" => (v.len() == 5 && v.bytes().all(|b| b.is_ascii_digit())).then(|| json!(v)),
            "street" => (v.chars().count() >= 2 && v.chars().count() <= 120).then(|| json!(v)),
            "house_number" => (!v.is_empty() && v.chars().count() <= 12 && v.chars().all(|c| c.is_alphanumeric() || " -/".contains(c))).then(|| json!(v)),
            "ewf" | "age_limit_reached" => match v {
                "true" => Some(json!(true)),
                "false" => Some(json!(false)),
                _ => None,
            },
            _ => (date_ok(v) && v >= "2005-01-01").then(|| json!(v)),
        };
        match parsed {
            Some(p) => {
                out.insert((*name).into(), p);
            }
            None => bad.push(*name),
        }
    }
    if let Some(a) = out.get("as_of").and_then(Value::as_str)
        && month_index(a) > month_index(day) + 12
    {
        bad.push("as_of");
    }
    if let (Some(since), Some(at)) = (
        out.get("status_since").and_then(Value::as_str),
        out.get("as_of").and_then(Value::as_str).or(Some(day)),
    ) && since > at
    {
        bad.push("status_since");
    }
    if !bad.is_empty() {
        let mut problems = vec![];
        for b in &bad {
            problems.push(json!({"name":b,"reason":allowed(b),"type":"value_error"}));
        }
        return Err(Error::new(
            "invalid_argument",
            format!("invalid arguments: {}", bad.join(", ")),
            json!({"missing_arguments":[],"invalid_arguments":bad,"problems":problems}),
        ));
    }
    Ok(out)
}
fn allowed(name: &str) -> String {
    match name {
        "status" => format!("one of {}", STATUS.join(", ")),
        "facility" => format!("one of {}", FACILITY.join(", ")),
        "months_of_stay" => "an integer 0..600".into(),
        "benefit_chapter" => "an integer 3..9 (chapter of SGB XII)".into(),
        "ewf" | "age_limit_reached" => "true or false".into(),
        "as_of" => "a date YYYY-MM-DD from 2005-01-01 up to twelve months ahead".into(),
        "plz" => "a 5-digit postcode".into(),
        "street" => "a street name of 2..120 characters".into(),
        "house_number" => "a house number with optional suffix (letters, digits, '-', '/', up to 12 characters)".into(),
        _ => "a date YYYY-MM-DD from 2005-01-01, not after as_of".into(),
    }
}
/// given ∪ implied (given wins), then the derived facts.
pub fn effective(given: &Map<String, Value>, implied: &Value, day: &str) -> Map<String, Value> {
    let mut f = Map::new();
    if let Some(m) = implied.as_object() {
        for (k, v) in m {
            f.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in given {
        f.insert(k.clone(), v.clone());
    }
    if let Some(fac) = given.get("facility").and_then(Value::as_str) {
        f.insert("phase".into(), json!(if fac == "land_aufnahme" { "land_aufnahme" } else { "distributed" }));
    }
    if let Some(ch) = given.get("benefit_chapter").and_then(Value::as_i64) {
        f.insert("chapter_group".into(), json!(match ch {
            3 => "3",
            4 => "4",
            _ => "5_9",
        }));
    }
    if let Some(since) = given.get("status_since").and_then(Value::as_str) {
        let at = given.get("as_of").and_then(Value::as_str).unwrap_or(day);
        f.insert("months_since_status".into(), json!(month_index(at) - month_index(since)));
    }
    f.insert("as_of".into(), json!(given.get("as_of").and_then(Value::as_str).unwrap_or(day)));
    f
}
fn cmp(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64()?.partial_cmp(&y.as_f64()?),
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        _ => None,
    }
}
fn matches(value: &Value, expected: &Value) -> bool {
    match expected {
        Value::Array(list) => list.iter().any(|e| e == value),
        Value::Object(ops) => ops.iter().all(|(op, bound)| {
            let o = cmp(value, bound);
            match op.as_str() {
                "gte" => matches!(o, Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)),
                "gt" => o == Some(std::cmp::Ordering::Greater),
                "lt" => o == Some(std::cmp::Ordering::Less),
                "lte" => matches!(o, Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)),
                "not_in" => !bound.as_array().is_some_and(|l| l.contains(value)),
                _ => false,
            }
        }),
        other => value == other,
    }
}
/// ("satisfied"|"excluded"|"needs", missing fact names, per-fact states)
pub fn evaluate(conditions: &Value, facts: &Map<String, Value>) -> (&'static str, Vec<String>, Vec<Value>) {
    let mut needs = vec![];
    let mut states = vec![];
    let mut excluded = false;
    if let Some(m) = conditions.as_object() {
        let mut keys: Vec<&String> = m.keys().collect();
        keys.sort();
        for k in keys {
            let expected = &m[k];
            // any_of: a list of condition objects, one of which must hold (several case groups of
            // one body for the same kind and area)
            if k == "any_of" {
                let mut branch_needs: Vec<String> = vec![];
                let mut any_sat = false;
                let mut all_excluded = true;
                for c in expected.as_array().into_iter().flatten() {
                    let (st, n, _) = evaluate(c, facts);
                    match st {
                        "satisfied" => any_sat = true,
                        "needs" => {
                            all_excluded = false;
                            add_needs(&mut branch_needs, &n);
                        }
                        _ => {}
                    }
                }
                let state = if any_sat {
                    "satisfied"
                } else if all_excluded {
                    excluded = true;
                    "not_satisfied"
                } else {
                    add_needs(&mut needs, &branch_needs);
                    "missing"
                };
                states.push(json!({"fact":k,"expected":expected,"value":null,"state":state}));
                continue;
            }
            let state = match facts.get(k) {
                // a postcode in two districts leaves the offices of these two
                None if k == "bezirk" && facts.get("bezirke").and_then(Value::as_array).is_some_and(|b| !b.contains(expected)) => {
                    excluded = true;
                    "not_satisfied"
                }
                None => {
                    needs.push(k.clone());
                    "missing"
                }
                Some(v) if matches(v, expected) => "satisfied",
                Some(_) => {
                    excluded = true;
                    "not_satisfied"
                }
            };
            states.push(json!({"fact":k,"expected":expected,"value":facts.get(k).cloned().unwrap_or(Value::Null),"state":state}));
        }
    }
    let status = if excluded {
        "excluded"
    } else if needs.is_empty() {
        "satisfied"
    } else {
        "needs"
    };
    (status, needs, states)
}
pub fn parse_json(v: &Value) -> Value {
    v.as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null)
}

/// One way the request can be answered: a benefit kind, the offices it yields and the facts it
/// still needs.
#[derive(Clone)]
pub struct Alternative {
    pub kind: String,
    pub ids: BTreeSet<i64>,
    pub needs: Vec<String>,
    pub rules: Vec<Value>,
    pub definite: bool,
}
pub struct KindOutcome {
    pub satisfied: BTreeSet<i64>,
    pub pending: BTreeSet<i64>,
    pub needs: Vec<String>,
}
pub fn add_needs(into: &mut Vec<String>, more: &[String]) {
    for n in more {
        if !into.contains(n) {
            into.push(n.clone())
        }
    }
}
/// Primary rows of one kind: which offices the facts satisfy and which still need a fact.
pub fn kind_outcome(rows: &[Value], facts: &Map<String, Value>) -> KindOutcome {
    let mut o = KindOutcome { satisfied: BTreeSet::new(), pending: BTreeSet::new(), needs: vec![] };
    for r in rows.iter().filter(|r| r["rank"] == 0) {
        let id = r["authority_id"].as_i64().unwrap();
        match evaluate(&parse_json(&r["conditions"]), facts) {
            ("satisfied", _, _) => {
                o.satisfied.insert(id);
            }
            ("needs", n, _) => {
                o.pending.insert(id);
                add_needs(&mut o.needs, &n);
            }
            _ => {}
        }
    }
    o
}
pub fn kind_alternatives(kind: &str, o: &KindOutcome, rules: &[Value]) -> Vec<Alternative> {
    let mut out = vec![];
    if !o.satisfied.is_empty() {
        out.push(Alternative { kind: kind.into(), ids: o.satisfied.clone(), needs: vec![], rules: rules.to_vec(), definite: true });
    }
    if !o.pending.is_empty() && !o.pending.is_subset(&o.satisfied) {
        let ids = o.satisfied.union(&o.pending).copied().collect();
        out.push(Alternative { kind: kind.into(), ids, needs: o.needs.clone(), rules: rules.to_vec(), definite: false });
    }
    out
}
pub fn route_rule(r: &Value) -> Value {
    json!({"rule_id":r["rule_id"],"text_de":r["text_de"],"legal_basis":parse_json(&r["legal_basis"])})
}
pub fn needs_of(alts: &[Alternative]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for a in alts {
        for n in &a.needs {
            let s = source_fact(n).to_owned();
            if !out.contains(&s) {
                out.push(s)
            }
        }
    }
    out.sort();
    out
}
pub fn same_answer(alts: &[Alternative]) -> bool {
    alts.windows(2).all(|w| w[0].ids == w[1].ids)
}
/// the facts named by a route's "sets"
pub fn with_sets(facts: &Map<String, Value>, route: &Value) -> Map<String, Value> {
    let mut f = facts.clone();
    if let Some(m) = parse_json(&route["sets"]).as_object() {
        for (k, v) in m {
            f.entry(k.clone()).or_insert(v.clone());
        }
    }
    f
}
pub fn text_list(v: &Value) -> Vec<String> {
    parse_json(v).as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect()
}
pub fn place_rule(db: &Store, kind: &str) -> Result<Value> {
    Ok(db
        .rows("SELECT place_rule FROM benefit_kind WHERE kind=?", &[json!(kind)])?
        .first()
        .map_or(Value::Null, |r| parse_json(&r["place_rule"])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// A missing fact is never a guess: it is named in needs; a contradicted fact excludes the row.
    #[test]
    fn conditions_name_missing_facts() {
        let c = json!({"phase":"land_aufnahme","months_of_stay":{"gte":36}});
        assert_eq!(evaluate(&c, &facts(json!({"phase":"land_aufnahme","months_of_stay":36}))).0, "satisfied");
        assert_eq!(evaluate(&c, &facts(json!({"phase":"land_aufnahme","months_of_stay":35}))).0, "excluded");
        let (state, needs, _) = evaluate(&c, &facts(json!({"phase":"land_aufnahme"})));
        assert_eq!((state, needs), ("needs", vec!["months_of_stay".to_string()]));
        assert_eq!(evaluate(&json!({"ewf":[true]}), &facts(json!({"ewf":1}))).0, "excluded");
        assert_eq!(evaluate(&Value::Null, &Map::new()).0, "satisfied");
    }

    /// Rechtskreiswechsel: the calendar month of the status decision still belongs to the AsylbLG.
    #[test]
    fn months_since_status_counts_calendar_months() {
        let given = facts(json!({"status":"recognised","status_since":"2026-10-31","as_of":"2026-11-01","facility":"none","benefit_chapter":7}));
        let f = effective(&given, &json!({"phase":"distributed"}), "2026-12-02");
        assert_eq!(f["months_since_status"], 1);
        assert_eq!(f["phase"], "distributed");
        assert_eq!(f["chapter_group"], "5_9");
        let same = effective(&facts(json!({"status_since":"2026-10-01","as_of":"2026-10-31"})), &Value::Null, "2026-12-02");
        assert_eq!(same["months_since_status"], 0);
    }

    /// any_of: one branch satisfied wins; all branches contradicted exclude; else the open facts.
    #[test]
    fn any_of_takes_the_first_holding_case_group() {
        let c = json!({"any_of":[{"benefit_chapter":[7]},{"benefit_chapter":[5,8,9],"facility":["stationaer"]}]});
        assert_eq!(evaluate(&c, &facts(json!({"benefit_chapter":7}))).0, "satisfied");
        assert_eq!(evaluate(&c, &facts(json!({"benefit_chapter":3}))).0, "excluded");
        let (st, needs, _) = evaluate(&c, &facts(json!({"benefit_chapter":8})));
        assert_eq!((st, needs), ("needs", vec!["facility".to_string()]));
    }

    #[test]
    fn street_keys_fold_spelling() {
        use crate::store::{norm_hnr, norm_street};
        assert_eq!(norm_street("Karl-Liebknecht-Straße"), norm_street("karl liebknecht str."));
        assert_eq!(norm_street("Alte Königstraße"), "altekoenigstr");
        assert_eq!(norm_hnr("12 a"), "12a");
    }

    #[test]
    fn malformed_facts_are_rejected_by_name() {
        let e = parse(&json!({"months_of_stay":"-1","status":"x","as_of":"2026-11-01","status_since":"2026-12-01"}), "2026-12-02").unwrap_err();
        assert_eq!(e.details["invalid_arguments"], json!(["status", "months_of_stay", "status_since"]));
        assert!(parse(&json!({"months_of_stay":"36","ewf":"true","as_of":"2026-12-02"}), "2026-12-02").is_ok());
    }
}
