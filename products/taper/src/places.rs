use crate::store::*;
static ADDRESS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?:^|[\s,])(?:D-?\s?)?(\d{5})\s+([^\d,][^,]*)").unwrap());
use serde_json::{Value, json};

pub fn resolve(store: &Store, scope: &Value) -> Result<Value> {
    let s = |k: &str| scope[k].as_str();
    let purpose = s("purpose").unwrap_or("");
    if !matches!(purpose, "court" | "authority") {
        return Err(Error::invalid(
            "purpose is required: court | authority",
            &["purpose"],
        ));
    }
    let given: Vec<_> = ["q", "plz", "ags"]
        .into_iter()
        .filter(|k| s(k).is_some_and(|v| !v.is_empty()))
        .collect();
    if given.len() != 1 {
        return Err(Error::invalid(
            "give exactly one of q, plz, ags",
            if given.is_empty() { &["q"] } else { &given },
        ));
    }
    let mut plz = s("plz");
    let mut ort = s("ort");
    let ags = s("ags");
    let q = s("q").map(str::trim);
    if ort.is_some() && plz.is_none_or(str::is_empty) {
        return Err(Error::invalid("ort narrows a plz only", &["ort"]));
    }
    if ags.is_some_and(|x| !x.is_empty()) && purpose != "authority" {
        return Err(Error::invalid(
            "ags identifies a municipality: use purpose=authority",
            &["ags"],
        ));
    }
    for (name, value, len) in [("plz", plz, 5), ("ags", ags, 8)] {
        if let Some(v) = value
            && (v.len() != len || !v.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(Error::invalid(format!("malformed {name}: '{v}'"), &[name]));
        }
    }
    if let Some(query) = q {
        if query.is_empty() || query.chars().count() > 200 {
            return Err(Error::invalid("q must be 1..200 chars", &["q"]));
        }
        let (first, tail) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
        if first.len() == 5 && first.bytes().all(|b| b.is_ascii_digit()) {
            plz = Some(first);
            ort = (!tail.trim().is_empty()).then_some(tail.trim())
        } else if query.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::invalid("a numeric q must be a 5-digit PLZ", &["q"]));
        } else if let Some(m) = ADDRESS.captures(query) {
            // A full address ("Leopoldstraße 1, 80802 München", "D-80802 München"): its PLZ and
            // the place after it; applied_constraints show what was read.
            plz = m.get(1).map(|p| p.as_str());
            ort = m.get(2).map(|o| o.as_str().trim()).filter(|o| !o.is_empty());
        }
    }
    let limit = scope["limit"]
        .as_str()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(20);
    let court = purpose == "court";
    let base = if court {
        "FROM jz_place"
    } else {
        "FROM gemeinde g LEFT JOIN kreis k ON k.ags=g.kreis_ags LEFT JOIN land l ON l.code=k.land_code"
    };
    let label = if court { "jz_place" } else { "gemeinde" };
    let namecol = if court { "ort_norm" } else { "g.name_norm" };
    let mut args: Vec<Value> = Vec::new();
    let mut prefix = false;
    let (sql, source) = if let Some(ags) = ags {
        args.push(json!(ags));
        (format!("{base} WHERE g.ags=?"), "gemeinde by ags".into())
    } else if let Some(postal) = plz {
        args.push(json!(postal));
        let mut clause = if court {
            format!("{base} WHERE plz=?")
        } else {
            format!("{base} JOIN gemeinde_plz gp ON gp.ags=g.ags WHERE gp.plz=?")
        };
        let mut source = format!("{label} by plz");
        if let Some(name) = ort.filter(|value| !value.trim().is_empty()).map(normalize) {
            clause.push_str(&format!(" AND {namecol}=?"));
            args.push(json!(name));
            source += if court { " and ort" } else { " and name" };
        }
        (clause, source)
    } else {
        let key = normalize(q.unwrap_or(""));
        args.push(json!(key));
        let exact = format!("{base} WHERE {namecol}=?");
        if key.is_empty() {
            (
                format!("{base} WHERE 0 AND {namecol}=?"),
                format!("{label} by exact name"),
            )
        } else if store
            .rows(&format!("SELECT 1 {exact} LIMIT 1"), &args)?
            .is_empty()
        {
            prefix = true;
            args[0] = json!(like_literal(&key));
            (
                format!("{base} WHERE {namecol} LIKE ? || '%' ESCAPE '!'"),
                format!("{label} by name prefix"),
            )
        } else {
            (exact, format!("{label} by exact name"))
        }
    };
    let total = store.count(&format!("SELECT COUNT(*) {sql}"), &args)?;
    args.push(json!(limit));
    let candidates = if court {
        store
            .rows(&format!("SELECT * {sql} ORDER BY plz,ortk LIMIT ?"), &args)?
            .iter()
            .map(crate::competence::candidate)
            .collect::<Vec<_>>()
    } else {
        store.rows(&format!("SELECT g.ags,g.name_simple AS name,g.kind,g.kreis_ags,k.name AS kreis,l.name AS land,(SELECT count(*) FROM gemeinde_plz p WHERE p.ags=g.ags) AS plz_count {sql} ORDER BY g.ags LIMIT ?"),&args)?.into_iter().map(|r|{let id=format!("place:ags:{}",r["ags"].as_str().unwrap_or(""));merged(r,json!({"place_id":id,"type":"municipality"}))}).collect()
    };
    let status = match total {
        0 => "not_found_in_searched_scope",
        1 => "ok",
        _ => "ambiguous_identity",
    };
    let truncated = total > candidates.len() as i64;
    let mut warnings = vec![];
    if truncated {
        warnings.push(format!(
            "{total} candidates, {} returned (limit); narrow the query",
            candidates.len()
        ));
    }
    if prefix && total > 0 {
        warnings.push("no exact name match; candidates are prefix matches".into());
    }
    let picked = (total == 1).then(|| &candidates[0]);
    Ok(envelope(
        "place_resolve",
        status,
        scope,
        store.snapshot()["snapshot_id"].clone(),
        json!({"purpose":purpose,"applied_constraints":{"purpose":purpose,"plz":plz,"ort":ort,"ags":ags,"name_match":q.filter(|_|plz.is_none()).map(|_|if prefix{"prefix"}else{"exact"}),"limit":limit},"searched":[{"source":source,"status":"ok","count":total}],"warnings":warnings,"total":total,"truncated":truncated,"place_id":picked.map(|p|&p["place_id"]),"place":picked,"candidates":if total==1{&[][..]}else{&candidates[..]}}),
    ))
}
