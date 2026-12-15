use crate::store::*;
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

pub static LABELS: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("register_labels.json")).unwrap());
static PANEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s+(\d+[a-z]?\.\s*)?(grosser\s+|vereinigte\s+)?(\w*senat\w*|\w*kammer\w*|zs|strafsenat)\b.*$").unwrap()
});
static ECLI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^ECLI:(DE|EU):([A-Za-z0-9]+)(:.*)?$").unwrap());
pub fn normalize_court(name: &str) -> String {
    let normalized = normalize(&name.replace('-', " "));
    let n = PANEL.replace(&normalized, "");
    let n = n.trim();
    let (head, rest) = n.split_once(' ').unwrap_or((n, ""));
    for pair in LABELS["abbreviations"].as_array().unwrap() {
        let abbr = pair[0].as_str().unwrap();
        let full = pair[1].as_str().unwrap();
        if head == abbr || (abbr.contains(' ') && n.starts_with(&format!("{abbr} "))) {
            let tail = if abbr.contains(' ') {
                n[abbr.len()..].trim()
            } else {
                rest
            };
            return format!("{full} {tail}").trim_end().into();
        }
    }
    n.into()
}
pub fn exists(db: &Store) -> Result<()> {
    if db.count(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='court'",
        &[],
    )? == 0
    {
        return Err(Error::new(
            "unavailable",
            "the court registry is not part of this build",
            json!({"failed_components":["court_registry"]}),
        ));
    }
    Ok(())
}
fn record(row: &Value) -> Value {
    let mut r = json!({});
    for k in LABELS["mapping_fields"].as_array().unwrap() {
        let k = k.as_str().unwrap();
        r[k] = row[k].clone();
    }
    let prefix = r["ecli_court_code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|code| {
            format!(
                "ECLI:{}:{code}:",
                if r["jurisdiction"] == "EU" {
                    "EU"
                } else {
                    "DE"
                }
            )
        });
    r["ecli_status"] = json!(if prefix.is_some() { "known" } else { "unknown" });
    r["ecli_prefix"] = json!(prefix);
    r
}
pub fn linked(db: &Store, row: &Value) -> Result<Value> {
    let mut r = record(row);
    let args = [r["court_id"].clone()];
    r["aliases"]=json!(db.rows("SELECT alias,alias_type,source FROM court_alias WHERE court_id=? ORDER BY alias_type,alias",&args)?);
    r["authority_ids"]=json!(db.rows("SELECT authority_id FROM court_authority WHERE court_id=? ORDER BY role DESC,authority_id",&args)?.into_iter().map(|v|v["authority_id"].clone()).collect::<Vec<_>>());
    Ok(r)
}
pub fn mapping(db: &Store, scope: &Value) -> Result<Value> {
    exists(db)?;
    let limit = integer(scope, "limit", 5000);
    let offset = integer(scope, "offset", 0);
    let mut aliases: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut links: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for r in db.rows(
        "SELECT court_id,alias,alias_type FROM court_alias ORDER BY court_id,alias_type,alias",
        &[],
    )? {
        aliases
            .entry(r["court_id"].as_str().unwrap_or("").into())
            .or_default()
            .push(json!({"alias":r["alias"],"alias_type":r["alias_type"]}));
    }
    for r in db.rows("SELECT court_id,authority_id FROM court_authority ORDER BY court_id,role DESC,authority_id",&[])?{links.entry(r["court_id"].as_str().unwrap_or("").into()).or_default().push(r["authority_id"].clone());}
    let rows = db.rows(
        "SELECT * FROM court ORDER BY court_id LIMIT ? OFFSET ?",
        &[json!(limit), json!(offset)],
    )?;
    let mut courts = vec![];
    for row in rows {
        let mut r = record(&row);
        let k = row["court_id"].as_str().unwrap_or("");
        r["aliases"] = json!(aliases.remove(k).unwrap_or_default());
        r["authority_ids"] = json!(links.remove(k).unwrap_or_default());
        courts.push(r);
    }
    let total = db.count("SELECT count(*) FROM court", &[])?;
    Ok(envelope(
        "court_mapping",
        "ok",
        scope,
        db.snapshot()["snapshot_id"].clone(),
        json!({"applied_constraints":{"limit":limit,"offset":offset},"searched":[{"source":"court","status":"ok","count":total}],"warnings":["authority_ids are local to one build; court_id is the durable key","ecli_court_code is null where this build does not know it; it is never derived from the court name"],"total":total,"id_scheme":{"de":"court:de:<XJustiz-ID>","eu":"court:eu:<ECLI court code>","decision_fallback":"court:<...>/<YYYY-MM-DD>/<first Az>"},"courts":courts}),
    ))
}
fn integer(s: &Value, key: &str, fallback: i64) -> i64 {
    s[key]
        .as_str()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}
pub fn search(db: &Store, s: &Value) -> Result<Value> {
    exists(db)?;
    let limit = integer(s, "limit", 50);
    let offset = integer(s, "offset", 0);
    if let Some(v) = s["level"].as_str()
        && !["federal", "land", "eu"].contains(&v)
    {
        return Err(Error::invalid("level: federal|land|eu", &["level"]));
    }
    if let Some(v) = s["status"].as_str()
        && !["active", "dissolved"].contains(&v)
    {
        return Err(Error::invalid("status: active|dissolved", &["status"]));
    }
    let mut conditions = vec![];
    let mut params = vec![];
    if let Some(v) = s["q"].as_str().filter(|v| !v.is_empty()) {
        let key = normalize_court(v);
        if key.is_empty() {
            conditions.push("0".to_string());
        } else {
            conditions.push("name_norm LIKE '%' || ? || '%' ESCAPE '!'".to_string());
            params.push(json!(like_literal(&key)));
        }
    }
    for (col, key) in [
        ("kind", "kind"),
        ("land_code", "land"),
        ("level", "level"),
        ("status", "status"),
    ] {
        if let Some(v) = s[key].as_str() {
            conditions.push(format!("{col}=?"));
            params.push(json!(v));
        }
    }
    let predicate = if conditions.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conditions.join(" AND "))
    };
    let total = db.count(&format!("SELECT count(*) FROM court{predicate}"), &params)?;
    params.extend([json!(limit), json!(offset)]);
    let courts = db
        .rows(
            &format!("SELECT * FROM court{predicate} ORDER BY court_id LIMIT ? OFFSET ?"),
            &params,
        )?
        .iter()
        .map(|r| linked(db, r))
        .collect::<Result<Vec<_>>>()?;
    Ok(envelope(
        "court_search",
        if total > 0 {
            "ok"
        } else {
            "not_found_in_searched_scope"
        },
        s,
        db.snapshot()["snapshot_id"].clone(),
        json!({"applied_constraints":{"q":s["q"],"kind":s["kind"],"land":s["land"],"level":s["level"],"status":s["status"],"limit":limit,"offset":offset},"searched":[{"source":"court","status":"ok","count":total}],"total":total,"truncated":offset+(courts.len() as i64)<total,"courts":courts}),
    ))
}
pub fn lookup(db: &Store, s: &Value) -> Result<Value> {
    exists(db)?;
    let keys: Vec<_> = ["name", "ecli", "xjustiz", "authority_id"]
        .into_iter()
        .filter(|k| s.get(*k).is_some())
        .collect();
    if keys.len() != 1 {
        return Err(Error::invalid(
            "give exactly one of name, ecli, xjustiz, authority_id",
            if keys.is_empty() { &["name"] } else { &keys },
        ));
    }
    if let Some(land) = s["land"].as_str()
        && (land.len() != 2 || !land.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(Error::invalid("land is a 2-digit code", &["land"]));
    }
    let mut basis = keys[0].to_owned();
    let mut note = vec![];
    let v = s[keys[0]].as_str().unwrap_or("");
    let mut rows=match keys[0]{
        "ecli"=>{let cap=ECLI.captures(v.trim()).ok_or_else(||Error::invalid("ecli must look like ECLI:DE:<court>:...",&["ecli"]))?;let r=db.rows("SELECT * FROM court WHERE jurisdiction=? AND lower(ecli_court_code)=lower(?)",&[json!(cap[1].to_uppercase()),json!(&cap[2])])?;if r.is_empty(){note.push("this build knows ECLI court codes of federal and EU courts only; Land court codes are not guessed".to_string());}r},
        "xjustiz"=>db.rows("SELECT * FROM court WHERE xjustiz_id=?",&[json!(v.trim().to_uppercase())])?,
        "authority_id"=>db.rows("SELECT c.* FROM court c JOIN court_authority ca ON ca.court_id=c.court_id WHERE ca.authority_id=?",&[json!(v)])?,
        _=>{if v.trim().is_empty()||v.chars().count()>200{return Err(Error::invalid("name must be 1..200 chars",&["name"]))}
            let n=normalize_court(v);basis=format!("name:{n}");
            // The query is normalised with hyphens as spaces ("Nordrhein-Westfalen"); stored names keep them.
            let mut r=db.rows("SELECT DISTINCT c.* FROM court c LEFT JOIN court_alias al ON al.court_id=c.court_id WHERE replace(c.name_norm,'-',' ')=? OR replace(al.alias_norm,'-',' ')=?",&[json!(n),json!(n)])?;
            if r.is_empty(){r=db.rows("SELECT * FROM court WHERE replace(name_norm,'-',' ') LIKE ? || ' %' ESCAPE '!'", &[json!(like_literal(&n))])?;if !r.is_empty(){note.push("matched by official-name prefix".into())}}
            if r.is_empty(){r=by_seat(db,&n)?;if !r.is_empty(){note.push("matched by the court's seat: the city of its address in the court register".into())}} r}
    };
    if let Some(land) = s["land"].as_str() {
        rows.retain(|r| r["land_code"] == land || r["level"] != "land")
    }
    let mut courts = rows
        .iter()
        .map(|r| linked(db, r))
        .collect::<Result<Vec<_>>>()?;
    let mut related = vec![];
    if courts.len() > 1 && courts.iter().filter(|r| r["unit_type"] == "court").count() == 1 {
        for r in &courts {
            if r["unit_type"] != "court" {
                related.push(r.clone())
            }
        }
        courts.retain(|r| r["unit_type"] == "court");
        note.push("departments with the same normalized name are listed in related_units".into());
    }
    let status = match courts.len() {
        0 => "not_found_in_searched_scope",
        1 => "ok",
        _ => "ambiguous_identity",
    };
    if status == "ambiguous_identity" {
        note.insert(0,format!("{} courts match; narrow with land= or use the XJustiz id. None is selected implicitly",courts.len()));
    }
    let picked = (courts.len() == 1).then(|| &courts[0]);
    Ok(envelope(
        "court_lookup",
        status,
        s,
        db.snapshot()["snapshot_id"].clone(),
        json!({"applied_constraints":{"basis":basis,"land":s["land"]},"searched":[{"source":"court + court_alias","status":"ok","count":courts.len()}],"warnings":note,"total":courts.len(),"court_id":picked.map(|c|&c["court_id"]),"court":picked,"candidates":if courts.len()>1{&courts[..]}else{&[][..]},"related_units":related}),
    ))
}

/// "OVG Münster", "VGH Mannheim", "LSG Celle": the higher courts lawyers name by their seat. The
/// query's court kind and the city of the court's street address in the register; only kinds whose
/// official names usually do not carry the city.
fn by_seat(db: &Store, n: &str) -> Result<Vec<Value>> {
    static CITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{5}\s+([^(,]+)").unwrap());
    let Some((head, city)) = n.split_once(' ') else { return Ok(vec![]) };
    let kind = match head {
        "oberverwaltungsgericht" | "verwaltungsgerichtshof" => "oberverwaltungsgericht",
        "landessozialgericht" | "landesarbeitsgericht" | "finanzgericht" | "oberlandesgericht" => head,
        _ => return Ok(vec![]),
    };
    let city = city.trim();
    if city.is_empty() {
        return Ok(vec![]);
    }
    let rows = db.rows(
        "SELECT DISTINCT c.*, a.street AS seat_street FROM court c JOIN court_authority ca ON ca.court_id=c.court_id JOIN authority a ON a.id=ca.authority_id WHERE c.kind=? AND c.status='active'",
        &[json!(kind)],
    )?;
    let mut seen = std::collections::BTreeSet::new();
    Ok(rows
        .into_iter()
        .filter(|r| {
            r["seat_street"].as_str().and_then(|s| CITY.captures(s)).is_some_and(|m| crate::store::normalize(m[1].trim()).replace('-', " ") == city)
        })
        .filter(|r| seen.insert(r["court_id"].as_str().unwrap_or("").to_owned()))
        .map(|mut r| {
            r.as_object_mut().map(|o| o.remove("seat_street"));
            r
        })
        .collect())
}
