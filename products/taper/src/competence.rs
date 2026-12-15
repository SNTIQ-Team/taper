mod wohngeld;
use crate::{benefit, evidence::*, registry::LABELS, store::*};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;

static POSTAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{5}$").unwrap());
static AGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{8}$").unwrap());
enum PlaceId<'a> {
    Court(&'a str, &'a str),
    Municipality(&'a str),
}
fn parse_id(id: &str) -> Result<PlaceId<'_>> {
    if id.chars().count() > 160 {
        return Err(Error::invalid("place_id must be a string", &["place_id"]));
    }
    if let Some((plz, ortk)) = id.strip_prefix("place:jz:").and_then(|s| s.split_once(':'))
        && POSTAL.is_match(plz)
        && !ortk.is_empty()
        && ortk.trim() == ortk
        && !ortk.chars().any(|c| c < ' ')
    {
        return Ok(PlaceId::Court(plz, ortk));
    }
    if let Some(ags) = id.strip_prefix("place:ags:").filter(|v| AGS.is_match(v)) {
        return Ok(PlaceId::Municipality(ags));
    }
    Err(Error::invalid(
        "place_id must be place:jz:<PLZ>:<ORTK> or place:ags:<8-digit AGS> (obtain it from /resolve/place)",
        &["place_id"],
    ))
}
fn missing(message: &str) -> Error {
    Error::new(
        "invalid_argument",
        message,
        json!({"missing_arguments":["place_id"]}),
    )
}
pub fn candidate(row: &Value) -> Value {
    let ags = row["gemeinde_ags"].as_str().filter(|s| !s.is_empty());
    merged(
        fields(row, &["plz", "ort", "ortk"]),
        json!({"place_id":format!("place:jz:{}:{}",text(&row["plz"]),text(&row["ortk"])),"type":"court_register_place","municipality_id":ags.map(|v|format!("place:ags:{v}")),"municipality_link_basis":ags.map(|_|"plz_and_name_match")}),
    )
}
fn select_court_places(db: &Store, s: &Value) -> Result<(Vec<Value>, Value)> {
    if let Some(id) = s["place_id"].as_str() {
        if ["plz", "ort", "ortk"].iter().any(|k| s.get(k).is_some()) {
            return Err(Error::invalid(
                "place_id cannot be combined with plz/ort/ortk",
                &["place_id"],
            ));
        }
        let PlaceId::Court(plz, ortk) = parse_id(id)? else {
            return Err(Error::invalid(
                "court competence needs a court-register place (place:jz:...); resolve it with /resolve/place?purpose=court",
                &["place_id"],
            ));
        };
        return Ok((
            db.rows(
                "SELECT * FROM jz_place WHERE plz=? AND ortk=?",
                &[json!(plz), json!(ortk)],
            )?,
            json!({"place_id":id}),
        ));
    }
    let plz = text(&s["plz"]);
    if plz.is_empty() {
        return Err(missing("give place_id or plz"));
    }
    if !POSTAL.is_match(plz) {
        return Err(Error::invalid(format!("malformed plz: '{plz}'"), &["plz"]));
    }
    let mut sql = "SELECT * FROM jz_place WHERE plz=?".to_string();
    let mut params = vec![json!(plz)];
    if let Some(ort) = s["ort"].as_str().filter(|v| !v.is_empty()) {
        sql += " AND ort_norm=?";
        params.push(json!(normalize(ort)))
    }
    if let Some(ortk) = s["ortk"].as_str().filter(|v| !v.is_empty()) {
        sql += " AND ortk=?";
        params.push(json!(ortk))
    }
    sql += " ORDER BY plz,ortk";
    Ok((db.rows(&sql, &params)?, fields(s, &["plz", "ort", "ortk"])))
}
pub fn court_chain(db: &Store, s: &Value, op: &str) -> Result<Value> {
    let matter = text(&s["matter"]);
    let snap = db.snapshot();
    let day = today(db)?;
    let label = match db.rows("SELECT label_de FROM matter WHERE code=?", &[json!(matter)]) {
        Ok(v) => v.first().map(|r| r["label_de"].clone()).ok_or_else(|| {
            Error::invalid(
                format!("unknown court matter '{matter}' (see /matters)"),
                &["matter"],
            )
        })?,
        Err(_) => Value::Null,
    };
    let (places, mut constraints) = select_court_places(db, s)?;
    constraints["matter"] = json!(matter);
    let response = |status: &str, extra: Value| {
        envelope(
            op,
            status,
            s,
            snap["snapshot_id"].clone(),
            merged(
                json!({"matter":matter,"applied_constraints":constraints}),
                extra,
            ),
        )
    };
    if places.is_empty() {
        return Ok(response(
            "not_found_in_searched_scope",
            json!({"total":0,"searched":[ask("jz_place",0)],"warnings":["no court-register place matches this input"],"chain":[],"caveats":[],"inactive_caveats":[],"critical_warning":null}),
        ));
    }
    if places.len() > 1 {
        let n = places.len();
        let options = places.iter().map(candidate).collect::<Vec<_>>();
        return Ok(response(
            "ambiguous_identity",
            json!({"ambiguity":"place","total":null,"needs_ort":true,"needs_place_id":true,"searched":[ask("jz_place",n)],"warnings":[format!("{n} court-register places match; choose one place_id. No place is selected implicitly")],"options":options.iter().map(|p|fields(p,&["plz","ort","ortk","place_id"])).collect::<Vec<_>>(),"candidates":options}),
        ));
    }
    let place = &places[0];
    let rows=db.rows("SELECT position,role,note,authority_id FROM court_chain WHERE plz=? AND ortk=? AND matter=? ORDER BY CASE role WHEN 'court' THEN 0 ELSE 1 END,role,position",&[place["plz"].clone(),place["ortk"].clone(),json!(matter)])?;
    let mut scopes = vec![
        (
            "jz_place",
            format!("{}|{}", text(&place["plz"]), text(&place["ortk"])),
            "place",
        ),
        ("plz", display(&place["plz"]), "place"),
    ];
    scopes.push(("matter", matter.into(), "matter"));
    scopes.extend(geo_scopes(db, text(&place["gemeinde_ags"]))?);
    let territory = scopes
        .iter()
        .filter(|x| x.0 != "matter")
        .cloned()
        .collect::<Vec<_>>();
    let statutory = statutes(db, "court_matter", matter)?;
    let mut assignments = Vec::new();
    let mut chain = Vec::new();
    let observation = CourtObservation {
        place,
        matter,
        label: &label,
        snapshot: &snap,
        statutory: &statutory,
        territory: &territory,
        day: &day,
    };
    for row in &rows {
        let court = court_for(db, &row["authority_id"])?;
        let assign = court_assignment(&observation, row, &court);
        let entry = merged(
            card(db, &row["authority_id"])?,
            merged(
                fields(row, &["position", "role", "note"]),
                json!({"court_id":court,"assignment_id":assign["assignment_id"]}),
            ),
        );
        scopes.push(("authority", display(&row["authority_id"]), "authority"));
        if let Some(cid) = court.as_str() {
            scopes.push(("court", cid.into(), "court"))
        }
        scopes.push((
            "assignment",
            display(&assign["assignment_id"]),
            "assignment",
        ));
        assignments.push(assign);
        chain.push(entry);
    }
    let caveats = Caveats::read(db, &scopes, Some(matter), &day)?;
    caveats.qualify(&mut assignments);
    let mut warnings = caveats.warnings();
    warnings.push(if assignments.iter().all(|a|a["statutory_basis"]["status"]=="not_recorded"){"Register observation only: no statutory basis or validity interval is recorded for these assignments"}else{"Some assignments carry curated statutory evidence"}.into());
    if rows.is_empty() {
        warnings.insert(
            0,
            format!("the court register lists no chain for matter '{matter}' at this place"),
        )
    }
    let location = candidate(place);
    let status = if rows.is_empty() {
        "not_found_in_searched_scope"
    } else {
        "ok"
    };
    Ok(response(
        status,
        json!({"total":rows.len(),"searched":[ask("jz_place",1),ask("court_chain (justizadressen register observation)",rows.len()),ask("caveat",caveats.active.len()+caveats.inactive.len())],"evidence":all_evidence(&assignments),"warnings":warnings,"place":location,"place_id":location["place_id"],"matter_label":label,"chain":chain,"assignments":assignments,"caveats":caveats.active,"inactive_caveats":caveats.inactive,"critical_warning":caveats.critical(),"instance_note":"Positions follow the register's instance sequence. They do not establish that an appeal is available in a concrete case."}),
    ))
}
fn municipality(s: &Value) -> Result<(&str, Value)> {
    if let Some(id) = s["place_id"].as_str() {
        if s.get("ags").is_some() {
            return Err(Error::invalid(
                "place_id cannot be combined with ags",
                &["place_id", "ags"],
            ));
        }
        let PlaceId::Municipality(ags) = parse_id(id)? else {
            return Err(Error::invalid(
                "office competence needs a municipality (place:ags:...); resolve it with /resolve/place?purpose=authority",
                &["place_id"],
            ));
        };
        return Ok((ags, json!({"place_id":id})));
    }
    let ags = text(&s["ags"]);
    if ags.is_empty() {
        return Err(missing("give place_id or ags"));
    }
    if !AGS.is_match(ags) {
        return Err(Error::invalid(format!("malformed ags: '{ags}'"), &["ags"]));
    }
    Ok((ags, json!({"ags":ags})))
}
fn office_assignment(
    row: &Value,
    snap: &Value,
    statutory: &[Value],
    territory: &[Scope],
    day: &str,
) -> Value {
    let recorded = row["source"].as_str().is_some_and(|s| !s.is_empty());
    let source = if recorded {
        &row["source"]
    } else {
        &row["a_source"]
    };
    let source_name = text(source);
    let observed = if text(&row["observed_on"]).is_empty() {
        &snap["source_snapshots"][source_name]
    } else {
        &row["observed_on"]
    };
    let derivations: Vec<_> = text(&row["derivation"])
        .split(';')
        .filter(|v| !v.is_empty())
        .map(|d| json!({"method":d,"description":LABELS["derivations"][d]}))
        .collect();
    let due = text(&row["review_due"]);
    let locator = merged(
        fields(row, &["authority_id", "kind", "level", "area"]),
        json!({"table":"competence"}),
    );
    let key = format!(
        "{}:{}:{}:{}",
        display(&row["authority_id"]),
        display(&row["kind"]),
        display(&row["level"]),
        display(&row["area"])
    );
    let curated = source_name == "override";
    let evidence_type = if curated {
        "curated_source_review"
    } else {
        "register_observation"
    };
    let source_key = if source_name.is_empty() {
        "unknown"
    } else {
        source_name
    };
    let source_url = if text(&row["source_url"]).is_empty() {
        &row["a_url"]
    } else {
        &row["source_url"]
    };
    let mut item = json!({"evidence_id":format!("evidence:{source_key}:{}:{key}",display(observed)),"kind":evidence_type,"register":{"id":source,"name":LABELS["registers"][source_name]["name"]},"observed_on":observed,"source_ref":row["source_ref"],"source_url":source_url,"record_locator":locator,"relation_provenance":if recorded{"recorded"}else{"inferred_from_authority_record"},"supports":["office_kind","territory"],"does_not_establish":["statutory_basis","validity_interval","case_specific_applicability"],"content_hash":null,"content_hash_status":"not_retained","derived_by":if derivations.is_empty(){"parser"}else{"heuristic"},"legal_effect_verified":false});
    let overdue = !due.is_empty() && day > due;
    if curated {
        item["review_due"] = row["review_due"].clone();
        item["review_status"] = json!(if overdue {
            "overdue"
        } else if due.is_empty() {
            "unknown"
        } else {
            "current"
        });
    }
    let mut evidence = vec![item];
    add_statutes(&mut evidence, statutory, territory, &Value::Null, day);
    let mut facts = vec![
        json!({"code":"case_specific_applicability","text":"Competence can depend on facts of the case (residence status, reception phase, special assignments) that are not checked here."}),
    ];
    if overdue {
        facts.push(json!({"code":"curated_review_overdue","text":format!("The curated correction was due for re-check on {due}.")}))
    }
    json!({"assignment_id":format!("assignment:competence:{key}"),"relation":"competent_for","function":if row["rank"]==0{"primary_office"}else{"higher_level_or_supervisory"},"authority_id":row["authority_id"],"matter":{"code":row["kind"],"type":"authority_kind"},"territory":{"level":row["level"],"key":row["area"]},"rank":row["rank"],"conditions":[],"temporal":{"mode":"current_only","valid_from":null,"valid_until_exclusive":null,"interval_status":"not_recorded","observed_on":observed},"assignment_basis":if curated{"curated"}else if derivations.is_empty(){"observed"}else{"inferred"},"derivations":derivations,"exceptions":[],"unresolved_facts":facts,"evidence":evidence,"statutory_basis":basis(&evidence),"legal_effect_verified":false})
}
const ROWS_SQL: &str = "SELECT c.*, a.name AS office_name, a.email AS office_email, a.source AS a_source, a.source_url AS a_url FROM competence c JOIN authority a ON a.id=c.authority_id WHERE c.kind=? AND a.valid_to IS NULL AND ((c.level='gemeinde' AND c.area=?) OR (c.level='kreis' AND c.area=?) OR (c.level='land' AND c.area=?) OR (c.level='plz' AND c.area IN (SELECT plz FROM gemeinde_plz WHERE ags=?))) ORDER BY c.rank,c.authority_id,c.level,c.area";
struct Place<'a> {
    ags: &'a str,
    municipality: &'a Value,
    kreis: Value,
    land: String,
}
impl Place<'_> {
    fn rows(&self, db: &Store, kind: &str) -> Result<Vec<Value>> {
        let mut rows = db.rows(ROWS_SQL, &[json!(kind), json!(self.ags), self.kreis.clone(), json!(self.land), json!(self.ags)])?;
        if kind == "wohngeldstelle" && matches!(self.land.as_str(), "06" | "07" | "12") && rows.len() >= 2 {
            let county = db.rows("SELECT name FROM kreis WHERE ags=?", std::slice::from_ref(&self.kreis))?;
            if let Some(name) = county.first().and_then(|r| r["name"].as_str()) {
                wohngeld::qualify(&mut rows, self.municipality, name);
            }
        }
        Ok(rows)
    }
}
/// Fields a benefit row adds to its assignment: the evaluated conditions, the supervision type
/// and the legal basis of the relation. Rows without them keep the earlier shape.
fn legal_basis(db: &Store, v: &Value) -> Result<Value> {
    let Some(key) = v.as_str() else { return Ok(Value::Null) };
    if !key.starts_with("lb:") {
        return Ok(benefit::parse_json(v));
    }
    Ok(db
        .rows("SELECT items FROM benefit_basis WHERE key=?", &[json!(key)])?
        .first()
        .map_or(Value::Null, |r| benefit::parse_json(&r["items"])))
}
fn qualify_assignment(db: &Store, a: &mut Value, row: &Value, facts: Option<&Map<String, Value>>) -> Result<()> {
    let conditions = benefit::parse_json(&row["conditions"]);
    if let Some(f) = facts
        && conditions.is_object()
    {
        let (state, needs, states) = benefit::evaluate(&conditions, f);
        a["conditions"] = json!(states);
        a["condition_status"] = json!(state);
        if !needs.is_empty() {
            a["needs"] = json!(needs.iter().map(|n| benefit::source_fact(n)).collect::<Vec<_>>());
        }
    }
    if !row["supervision_type"].is_null() {
        a["supervision_type"] = row["supervision_type"].clone();
    }
    let basis = legal_basis(db, &row["legal_basis"])?;
    if let Some(list) = basis.as_array() {
        a["legal_basis"] = basis.clone();
        a["statutory_basis"] = json!({"status":"recorded","source":"competence.legal_basis","citations":list.iter().map(|b|b["norm"].clone()).collect::<Vec<_>>(),"legal_effect_verified":list.iter().all(|b|b["verified"]==true)});
    }
    Ok(())
}
fn supervision_types(rows: &[Value], id: i64) -> Vec<Value> {
    let mut out = vec![];
    for r in rows.iter().filter(|r| r["rank"] != 0 && r["authority_id"] == id && !r["supervision_type"].is_null()) {
        let t = json!({"kind":r["kind"],"type":r["supervision_type"]});
        if !out.contains(&t) {
            out.push(t)
        }
    }
    out
}
struct Ctx<'a> {
    snap: Value,
    day: String,
    s: &'a Value,
    op: &'a str,
    kind: &'a str,
    constraints: Value,
}
impl Ctx<'_> {
    fn response(&self, ags: &str, status: &str, extra: Value) -> Value {
        envelope(
            self.op,
            status,
            self.s,
            self.snap["snapshot_id"].clone(),
            merged(json!({"kind":self.kind,"ags":ags,"applied_constraints":self.constraints}), extra),
        )
    }
}
/// Bezirk of a Berlin or Hamburg address: the postcode decides when it lies in one Bezirk; else the
/// street (all its numbers in one Bezirk), else the house number. Null when the address does not
/// decide; the answer then needs "address".
fn district(db: &Store, ags: &str, given: &Map<String, Value>) -> Result<Value> {
    if !matches!(ags, "11000000" | "02000000") || !has_table(db, "plz_district")? {
        return Ok(Value::Null);
    }
    let Some(plz) = given.get("plz").and_then(Value::as_str) else {
        return Ok(json!({"plz":null,"plz_bezirke":[],"matched_by":null,"bezirk":null}));
    };
    let bez = db
        .rows("SELECT bezirke FROM plz_district WHERE city_ags=? AND plz=?", &[json!(ags), json!(plz)])?
        .first()
        .map_or(json!([]), |r| benefit::parse_json(&r["bezirke"]));
    let list = bez.as_array().cloned().unwrap_or_default();
    let (mut matched, mut bezirk) = (Value::Null, Value::Null);
    if list.len() == 1 {
        (matched, bezirk) = (json!("plz"), list[0].clone());
    } else if let Some(street) = given.get("street").and_then(Value::as_str) {
        let st = norm_street(street);
        if let Some(r) = db.rows("SELECT bezirk FROM address_district WHERE city_ags=? AND plz=? AND street=? AND hnr IS NULL", &[json!(ags), json!(plz), json!(st)])?.first() {
            (matched, bezirk) = (json!("street"), r["bezirk"].clone());
        } else if let Some(h) = given.get("house_number").and_then(Value::as_str) {
            let rows = db.rows("SELECT DISTINCT bezirk FROM address_district WHERE city_ags=? AND plz=? AND street=? AND hnr=?", &[json!(ags), json!(plz), json!(st), json!(norm_hnr(h))])?;
            if rows.len() == 1 {
                (matched, bezirk) = (json!("house_number"), rows[0]["bezirk"].clone());
            }
        }
    }
    Ok(json!({"plz":plz,"plz_bezirke":list,"matched_by":matched,"bezirk":bezirk}))
}
fn benefit_kind(db: &Store, kind: &str) -> Result<Option<Value>> {
    if !has_table(db, "benefit_kind")? {
        return Ok(None);
    }
    Ok(db.rows("SELECT * FROM benefit_kind WHERE kind=?", &[json!(kind)])?.into_iter().next())
}
pub fn authority(db: &Store, s: &Value, op: &str) -> Result<Value> {
    let kind = text(&s["kind"]);
    let snap = db.snapshot();
    let day = today(db)?;
    let asked: Vec<&str> = benefit::FACTS.iter().copied().filter(|f| s.get(*f).is_some()).collect();
    let bk = if asked.is_empty() { None } else { benefit_kind(db, kind)? };
    if !asked.is_empty() && bk.is_none() {
        let times: Vec<&str> = asked.iter().copied().filter(|f| *f == "as_of").collect();
        if !times.is_empty() {
            return Err(Error::new(
                "unsupported_temporal_request",
                format!("this resolver is current_only; historical arguments are not implemented and are never ignored: {}", times.join(", ")),
                json!({"unknown_arguments":times,"repeated_arguments":[],"temporal_arguments":times}),
            ));
        }
        return Err(Error::invalid(
            format!("request facts ({}) apply to benefit kinds only (see /capabilities benefit_kinds); '{kind}' is not one", asked.join(", ")),
            &asked,
        ));
    }
    if LABELS["court_kinds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == kind)
    {
        return Err(Error::invalid(
            "court kinds resolve via /resolve/court (competence is matter-specific)",
            &["kind"],
        ));
    }
    if has_table(db, "authority_kind")?
        && db.count(
            "SELECT count(*) FROM authority_kind WHERE kind=?",
            &[json!(kind)],
        )? == 0
    {
        return Err(Error::invalid(
            format!("unknown authority kind '{kind}'"),
            &["kind"],
        ));
    }
    let (ags, mut constraints) = municipality(s)?;
    constraints["kind"] = json!(kind);
    let given = if asked.is_empty() { Map::new() } else { benefit::parse(s, &day)? };
    for (k, v) in &given {
        constraints[k.as_str()] = v.clone();
    }
    // a benefit kind asked without facts answers from its own rows; a legacy alias without facts
    // answers exactly as before
    let bk = match bk {
        Some(b) => Some(b),
        None if asked.is_empty() => benefit_kind(db, kind)?.filter(|b| b["alias"] == 0),
        None => None,
    };
    let ctx = Ctx { snap, day, s, op, kind, constraints };
    let municipalities = db.rows("SELECT * FROM gemeinde WHERE ags=?", &[json!(ags)])?;
    let Some(location) = municipalities.first() else {
        return Ok(ctx.response(
            ags,
            "not_found_in_searched_scope",
            json!({"total":0,"searched":[ask("gemeinde",0)],"warnings":["unknown AGS"],"resolved":null,"candidates":[],"supervisory":[],"caveats":[],"inactive_caveats":[],"critical_warning":null}),
        ));
    };
    let place = Place { ags, municipality: location, kreis: location["kreis_ags"].clone(), land: ags.chars().take(2).collect() };
    match bk {
        None => legacy(db, &ctx, &place, location),
        Some(b) => benefit_answer(db, &ctx, &place, location, &b, &given),
    }
}
fn legacy(db: &Store, ctx: &Ctx, place: &Place, location: &Value) -> Result<Value> {
    let kind = ctx.kind;
    let rows = place.rows(db, kind)?;
    let mut ranks = BTreeMap::new();
    for r in &rows {
        let id = r["authority_id"].as_i64().unwrap();
        let rank = r["rank"].as_i64().unwrap();
        ranks.entry(id).and_modify(|v: &mut i64| *v = (*v).min(rank)).or_insert(rank);
    }
    let primary: Vec<i64> = ranks.iter().filter(|(_, r)| **r == 0).map(|(i, _)| *i).collect();
    let supervisory: Vec<i64> = ranks.iter().filter(|(_, r)| **r > 0).map(|(i, _)| *i).collect();
    finish(db, ctx, place, location, &rows, &primary, &supervisory, None, json!({}), None)
}
#[allow(clippy::too_many_arguments)]
fn finish(
    db: &Store,
    ctx: &Ctx,
    place: &Place,
    location: &Value,
    rows: &[Value],
    primary: &[i64],
    supervisory: &[i64],
    facts: Option<&std::collections::HashMap<String, Map<String, Value>>>,
    extra_in: Value,
    forced: Option<(&str, Vec<String>)>,
) -> Result<Value> {
    let kind = ctx.kind;
    let ags = place.ags;
    let mut scopes = geo_scopes(db, ags)?;
    for zip in db.rows("SELECT plz FROM gemeinde_plz WHERE ags=?", &[json!(ags)])? {
        scopes.push(("plz", display(&zip["plz"]), "place"))
    }
    let narrowing = extra_in["resolved_kind"].as_str().unwrap_or(kind).to_owned();
    let statutory = statutes(db, "authority_kind", &narrowing)?;
    let mut assignments = vec![];
    let mut filing = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for r in rows {
        let mut a = office_assignment(r, &ctx.snap, &statutory, &scopes, &ctx.day);
        qualify_assignment(db, &mut a, r, facts.and_then(|f| f.get(text(&r["kind"]))))?;
        seen.insert(r["authority_id"].as_i64().unwrap());
        let intakes = r["intake_rows"].as_array();
        if intakes.is_some() {
            wohngeld::evidence(&mut a, &r["decision_source"], false);
        }
        assignments.push(a);
        for intake in intakes.into_iter().flatten() {
            let mut receipt = office_assignment(intake, &ctx.snap, &[], &scopes, &ctx.day);
            wohngeld::evidence(&mut receipt, &r["decision_source"], true);
            if let Some(url) = intake["office_identity_source"].as_str() {
                let id = receipt["assignment_id"].as_str().unwrap_or("");
                let identity = json!({"evidence_id":format!("evidence:wohngeld-intake-office:{id}"),"kind":"curated_source_review",
                    "source_url":url,"reviewed_on":"2026-12-03","supports":["office_identity"]});
                receipt["evidence"].as_array_mut().unwrap().push(identity);
            }
            seen.insert(intake["authority_id"].as_i64().unwrap());
            let mut contact = card(db, &intake["authority_id"])?;
            contact["assignment_id"] = receipt["assignment_id"].clone();
            filing.push(contact);
            assignments.push(receipt);
        }
    }
    scopes.push(("matter", narrowing.clone(), "matter"));
    for id in &seen {
        scopes.push(("authority", id.to_string(), "authority"))
    }
    for a in &assignments {
        scopes.push(("assignment", display(&a["assignment_id"]), "assignment"))
    }
    let caveats = Caveats::read(db, &scopes, Some(&narrowing), &ctx.day)?;
    caveats.qualify(&mut assignments);
    let mut warnings = caveats.warnings();
    let mut cards = vec![];
    for id in primary {
        let mut c = card(db, &json!(id))?;
        if let Some(kinds) = extra_in["for_kinds"].get(id.to_string()) {
            c["for_kinds"] = kinds.clone();
        }
        cards.push(c);
    }
    let mut sup = vec![];
    for id in supervisory {
        let mut c = card(db, &json!(id))?;
        let types = supervision_types(rows, *id);
        if !types.is_empty() {
            c["supervision_types"] = json!(types);
        }
        sup.push(c);
    }
    let mut extra = json!({});
    if !filing.is_empty() { extra["filing_offices"] = json!(filing); }
    let status = match (forced, cards.len()) {
        (Some((_, needs)), _) => {
            warnings.insert(0, format!("the competent office depends on facts not given: {}; candidates are listed, none is selected", needs.join(", ")));
            extra["ambiguity"] = json!("missing_facts");
            extra["needs"] = json!(needs);
            "ambiguous_identity"
        }
        (None, 1) => "ok",
        (None, 0) if sup.is_empty() => {
            warnings.insert(0, format!("no {kind} is recorded for this municipality"));
            "not_found_in_searched_scope"
        }
        (None, 0) => {
            warnings.insert(0, "only higher-level/supervisory bodies are known for this municipality and kind".into());
            extra["reason"] = json!("no_primary_assignment");
            "partial"
        }
        (None, n) => {
            warnings.insert(0, format!("{n} offices are listed as competent; none is selected implicitly"));
            extra["ambiguity"] = json!("competent_authority");
            "ambiguous_identity"
        }
    };
    let inferred = assignments.iter().filter(|a| a["assignment_basis"] == "inferred").count();
    if inferred > 0 {
        warnings.push(format!("{inferred} assignment(s) rest on an inference (see assignments[].derivations), not on a direct register statement"));
    }
    let mut searched = vec![ask("gemeinde", 1), ask("competence (register observations)", assignments.len())];
    if let Some(n) = extra_in["routes_evaluated"].as_u64() {
        searched.push(ask("benefit_route", n as usize));
    }
    searched.push(ask("caveat", caveats.active.len() + caveats.inactive.len()));
    for w in extra_in["warnings"].as_array().into_iter().flatten() {
        warnings.push(text(w).into());
    }
    let mut extra_out = extra_in.clone();
    if let Some(m) = extra_out.as_object_mut() {
        for k in ["for_kinds", "routes_evaluated", "warnings"] {
            m.remove(k);
        }
    }
    let single = status == "ok";
    Ok(ctx.response(
        ags,
        status,
        merged(
            merged(extra, extra_out),
            json!({"total":cards.len(),"searched":searched,"warnings":warnings,"evidence":all_evidence(&assignments),"place_id":format!("place:ags:{ags}"),"gemeinde":location["name_simple"],"resolved":if single{cards.first()}else{None},"candidates":if single{&[][..]}else{&cards[..]},"supervisory":sup,"assignments":assignments,"caveats":caveats.active,"inactive_caveats":caveats.inactive,"critical_warning":caveats.critical()}),
        ),
    ))
}
struct Router<'a> {
    db: &'a Store,
    place: &'a Place<'a>,
    implied: std::collections::HashMap<String, Value>,
    evaluated: usize,
}
impl Router<'_> {
    fn kind_facts(&self, kind: &str, facts: &Map<String, Value>) -> Map<String, Value> {
        let mut f = facts.clone();
        if let Some(m) = self.implied.get(kind).and_then(Value::as_object) {
            for (k, v) in m {
                f.entry(k.clone()).or_insert(v.clone());
            }
        }
        f
    }
    fn targets(&mut self, kinds: &[String], facts: &Map<String, Value>, rules: &[Value]) -> Result<Vec<benefit::Alternative>> {
        let mut out = vec![];
        for k in kinds {
            let rows = self.place.rows(self.db, k)?;
            let o = benefit::kind_outcome(&rows, &self.kind_facts(k, facts));
            out.extend(benefit::kind_alternatives(k, &o, rules));
            if !o.satisfied.is_empty() {
                break;
            }
        }
        Ok(out)
    }
    fn route(&mut self, family: &str, facts: &Map<String, Value>, depth: usize, rules: &[Value]) -> Result<Vec<benefit::Alternative>> {
        let mut out = vec![];
        if depth > 3 {
            return Ok(out);
        }
        for r in self.db.rows("SELECT * FROM benefit_route WHERE family=? ORDER BY seq", &[json!(family)])? {
            self.evaluated += 1;
            let (state, needs, _) = benefit::evaluate(&benefit::parse_json(&r["conditions"]), facts);
            if state == "excluded" {
                continue;
            }
            let optional = benefit::text_list(&r["optional"]);
            // a missing gate fact (the requested kind already asserts it) skips the rule
            if state == "needs" && needs.iter().any(|n| optional.contains(n)) {
                continue;
            }
            let next = benefit::with_sets(facts, &r);
            let mut path = rules.to_vec();
            path.push(benefit::route_rule(&r));
            let mut sub = if let Some(f) = r["to_family"].as_str() {
                self.route(f, &next, depth + 1, &path)?
            } else {
                self.targets(&benefit::text_list(&r["to_kinds"]), &next, &path)?
            };
            if state == "needs" {
                for a in &mut sub {
                    benefit::add_needs(&mut a.needs, &needs);
                    a.definite = false;
                }
                out.extend(sub);
                continue;
            }
            out.extend(sub);
            break;
        }
        Ok(out)
    }
}
fn benefit_answer(db: &Store, ctx: &Ctx, place: &Place, location: &Value, bk: &Value, given: &Map<String, Value>) -> Result<Value> {
    let kind = ctx.kind;
    let mut implied = std::collections::HashMap::new();
    for r in db.rows("SELECT kind,implied FROM benefit_kind", &[])? {
        implied.insert(text(&r["kind"]).to_owned(), benefit::parse_json(&r["implied"]));
    }
    let own = benefit::parse_json(&bk["implied"]);
    let mut facts = benefit::effective(given, &own, &ctx.day);
    let address = district(db, place.ags, given)?;
    if let Some(b) = address.get("bezirk").filter(|b| !b.is_null()) {
        facts.insert("bezirk".into(), b.clone());
    }
    let routed = given.keys().any(|k| k != "as_of");
    let mut router = Router { db, place, implied, evaluated: 0 };
    let alts = if routed {
        router.route(text(&bk["family"]), &facts, 0, &[])?
    } else {
        router.targets(&[kind.to_owned()], &facts, &[])?
    };
    // the same alternative reached on two paths (a status rule that needs a missing date leads
    // back into the other family) is listed once
    let mut alts = alts;
    let mut keys = vec![];
    alts.retain(|a| {
        let mut n = a.needs.clone();
        n.sort();
        let k = (a.kind.clone(), a.ids.clone(), n, a.definite);
        if keys.contains(&k) {
            false
        } else {
            keys.push(k);
            true
        }
    });
    // an alternative that yields the same offices as a definite one changes nothing: its
    // missing facts are not needed
    let definite: Vec<_> = alts.iter().filter(|a| a.definite).map(|a| a.ids.clone()).collect();
    let pruned: Vec<benefit::Alternative> = alts.iter().filter(|a| a.definite || !definite.contains(&a.ids)).cloned().collect();
    let decided = !pruned.is_empty() && benefit::same_answer(&pruned);
    let chosen = alts.iter().find(|a| a.definite).or(alts.first()).cloned();
    let resolved_kind = if decided { chosen.as_ref().map(|a| a.kind.clone()) } else { None };
    // rows shown: the offices of every alternative of its kind, and the supervisory rows of those kinds
    let mut shown: Vec<(String, std::collections::BTreeSet<i64>)> = vec![];
    let list: Vec<benefit::Alternative> = if decided { chosen.clone().into_iter().collect() } else { pruned.clone() };
    for a in &list {
        match shown.iter_mut().find(|(k, _)| *k == a.kind) {
            Some((_, ids)) => ids.extend(a.ids.iter().copied()),
            None => shown.push((a.kind.clone(), a.ids.clone())),
        }
    }
    if shown.is_empty() {
        shown.push((kind.to_owned(), Default::default()));
    }
    let mut rows = vec![];
    let mut kfacts = std::collections::HashMap::new();
    let mut primary: Vec<i64> = vec![];
    let mut supervisory: Vec<i64> = vec![];
    let mut for_kinds = json!({});
    for (k, ids) in &shown {
        let f = router.kind_facts(k, &facts);
        for r in place.rows(db, k)? {
            let id = r["authority_id"].as_i64().unwrap();
            let state = benefit::evaluate(&benefit::parse_json(&r["conditions"]), &f).0;
            if r["rank"] == 0 {
                if !ids.contains(&id) {
                    continue;
                }
                if !primary.contains(&id) {
                    primary.push(id)
                }
                let entry = for_kinds[id.to_string()].as_array().cloned().unwrap_or_default();
                if !entry.contains(&json!(k)) {
                    let mut e = entry;
                    e.push(json!(k));
                    for_kinds[id.to_string()] = json!(e);
                }
            } else {
                if state == "excluded" {
                    continue;
                }
                if !supervisory.contains(&id) {
                    supervisory.push(id)
                }
            }
            rows.push(r);
        }
        kfacts.insert(k.clone(), f);
    }
    supervisory.sort();
    supervisory.retain(|id| !primary.contains(id));
    let needs = benefit::needs_of(&pruned);
    let rules: Vec<Value> = chosen.as_ref().map(|a| a.rules.clone()).unwrap_or_default();
    let mut warnings = vec![];
    let observed = ctx.snap["source_snapshots"].as_object().and_then(|m| m.values().filter_map(Value::as_str).max()).unwrap_or("").to_owned();
    if let Some(at) = given.get("as_of").and_then(Value::as_str)
        && !observed.is_empty()
        && at < observed.as_str()
    {
        warnings.push(json!(format!("as_of {at} precedes the register observation ({observed}): offices are as observed then; only the dated rules were evaluated for as_of")));
    }
    let mut derived = Map::new();
    for (k, src) in [("phase", "facility"), ("chapter_group", "benefit_chapter"), ("months_since_status", "status_since")] {
        if given.contains_key(src)
            && let Some(v) = facts.get(k)
        {
            derived.insert(k.into(), v.clone());
        }
    }
    if !given.contains_key("as_of") {
        derived.insert("as_of".into(), facts["as_of"].clone());
    }
    if let Some(b) = facts.get("bezirk") {
        derived.insert("bezirk".into(), b.clone());
    }
    let alternatives: Vec<Value> = alts.iter().map(|a| json!({"kind":a.kind,"authority_ids":a.ids.iter().collect::<Vec<_>>(),"needs":a.needs.iter().map(|n|benefit::source_fact(n)).collect::<Vec<_>>(),"rules":a.rules.iter().map(|r|r["rule_id"].clone()).collect::<Vec<_>>()})).collect();
    let target = resolved_kind.clone().unwrap_or_else(|| kind.to_owned());
    let mut extra = json!({
        "resolved_kind": resolved_kind,
        "facts": {"given": given, "implied": own, "derived": derived},
        "routing": {"mode": if routed {"routed"} else {"direct"}, "requested_kind": kind, "resolved_kind": resolved_kind, "kind_changed": resolved_kind.as_deref().is_some_and(|k| k != kind), "rules": rules},
        "alternatives": alternatives,
        "place_rule": benefit::place_rule(db, &target)?,
        "for_kinds": for_kinds,
        "routes_evaluated": router.evaluated,
        "address_match": address,
        "warnings": warnings,
    });
    if resolved_kind.is_none() {
        extra["resolved_kind"] = Value::Null;
    }
    // one kind, several offices, each tied to a fact not given (e.g. the Bezirk of an address):
    // the missing fact is named, the offices are candidates
    // (routed: a rule chose this kind only under a condition the request leaves open)
    let open_choice = decided && chosen.as_ref().is_some_and(|a| !a.definite && (a.ids.len() > 1 || routed) && !a.needs.is_empty());
    let forced = ((!decided && !pruned.is_empty() && !needs.is_empty()) || open_choice).then(|| ("missing_facts", needs.clone()));
    let mut out = finish(db, ctx, place, location, &rows, &primary, &supervisory, Some(&kfacts), extra, forced)?;
    if out["status"] == "not_found_in_searched_scope" && alts.is_empty() && routed {
        out["warnings"].as_array_mut().unwrap().insert(1, json!("no routing rule and no office of the routed kinds matches these facts here"));
    }
    Ok(out)
}
pub fn resolve(db: &Store, s: &Value) -> Result<Value> {
    let place = parse_id(text(&s["place_id"]))?;
    let court = s.get("matter").is_some();
    let office = s.get("kind").is_some();
    if court == office {
        return Err(Error::invalid(
            "give exactly one of matter (court) or kind (office)",
            &["matter", "kind"],
        ));
    }
    if court {
        let asked: Vec<&str> = benefit::FACTS.iter().copied().filter(|f| s.get(*f).is_some()).collect();
        if asked.contains(&"as_of") {
            return Err(Error::new(
                "unsupported_temporal_request",
                "this resolver is current_only; historical arguments are not implemented and are never ignored: as_of",
                json!({"unknown_arguments":["as_of"],"repeated_arguments":[],"temporal_arguments":["as_of"]}),
            ));
        }
        if !asked.is_empty() {
            return Err(Error::invalid(
                format!("request facts ({}) apply to benefit kinds only (see /capabilities benefit_kinds); a court matter takes none", asked.join(", ")),
                &asked,
            ));
        }
        if !matches!(place, PlaceId::Court(..)) {
            return Err(Error::invalid(
                "court competence needs a court-register place (place:jz:...)",
                &["place_id"],
            ));
        }
        let mut body = court_chain(db, s, "competence_resolve")?;
        let mut firsts = body["chain"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["role"] == "court" && c["position"] == 1);
        let first = firsts.next().cloned();
        body["resolved"] = if firsts.next().is_none() {
            first.unwrap_or_default()
        } else {
            Value::Null
        };
        body["subject"] = json!("court_matter");
        Ok(body)
    } else {
        if !matches!(place, PlaceId::Municipality(..)) {
            return Err(Error::invalid(
                "office competence needs a municipality (place:ags:...)",
                &["place_id"],
            ));
        }
        let mut body = authority(db, s, "competence_resolve")?;
        body["subject"] = json!("authority_kind");
        Ok(body)
    }
}
