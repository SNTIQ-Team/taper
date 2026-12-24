mod service_reviews;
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
    if derivations.iter().any(|d| d["method"] == "pvog_jobcenter_district_review")
        && let Some(review) = crate::ingest::jobcenter_routes::proof(row)
    {
        item["content_hash"] = json!(format!("sha256:{}", text(&review["sha256"])));
        item["content_hash_status"] = json!("recorded");
        item["derived_by"] = json!("territory_review");
        item["territory_review"] = json!({
            "observed_at":review["observed_at"], "service":review["service"], "leika":review["leika"],
            "ba_traeger":review["provider"], "pvog_oe":review["office"],
            "other_pvog_oe":review["old"], "independent_source":review["checked_by"]
        });
    }
    if derivations.iter().any(|d| d["method"] == crate::ingest::bayern_asyl::METHOD)
        && let Some(review) = crate::ingest::bayern_asyl::proof(row)
    {
        let primary = review.get("local_source").unwrap_or(&review["service_directory"]);
        if primary["url"] == row["source_url"] {
            item["content_hash"] = json!(format!("sha256:{}", text(&primary["sha256"])));
            item["content_hash_status"] = json!("recorded");
        }
        item["derived_by"] = json!("territory_review");
        item["territory_review"] = review;
    }
    if derivations.iter().any(|d| d["method"] == crate::ingest::local_reviews::METHOD)
        && let Some(review) = crate::ingest::local_reviews::proof(row)
    {
        if review["resolution_level"] == "administration" {
            item["does_not_establish"] = json!(["department_or_filing_address", "validity_interval", "case_specific_applicability"]);
        }
        if let Some(hash) = review["source"]["sha256"].as_str() {
            item["content_hash"] = json!(format!("sha256:{hash}"));
            item["content_hash_status"] = json!("recorded");
        }
        item["derived_by"] = json!("territory_review");
        item["territory_review"] = review;
    }
    let trade = derivations.iter().any(|d| d["method"] == crate::ingest::TRADE_METHOD);
    if trade {
        item["does_not_establish"] = json!(["special_permit", "department_or_filing_address", "validity_interval", "case_specific_applicability"]);
        if let Some(review) = crate::ingest::trade_review(row) {
            item["derived_by"] = json!("territory_review");
            item["territory_review"] = json!({
                "scope":"Gewerbeanzeige (§ 14 GewO)", "norm":review["norm"],
                "supporting_sources":review["supporting_sources"], "authority_directory":row["a_url"]
            });
        }
    }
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
    if evidence[0]["territory_review"]["delegated_scope"] == true {
        facts.push(json!({"code":"delegated_benefit_scope",
            "text":"Check the requested benefit and the exceptions in the local delegation ordinance. The district retains the tasks outside the delegation.",
            "text_de":evidence[0]["territory_review"]["scope"]}));
    }
    if overdue {
        facts.push(json!({"code":"curated_review_overdue","text":format!("The curated correction was due for re-check on {due}.")}))
    }
    if provider_only(row) {
        facts.push(json!({"code":"local_branch","text":"The provider is known. The responsible branch and filing address are not recorded."}));
    }
    if trade {
        facts.push(json!({"code":"administration_contact","text":"General administration contact for the municipality of the business premises. Check the responsible department, filing channel and any permit requirements separately."}));
    }
    json!({"assignment_id":format!("assignment:competence:{key}"),"relation":"competent_for","function":if row["rank"]==0{"primary_office"}else{"higher_level_or_supervisory"},"authority_id":row["authority_id"],"matter":{"code":row["kind"],"type":"authority_kind"},"territory":{"level":row["level"],"key":row["area"]},"rank":row["rank"],"conditions":[],"temporal":{"mode":"current_only","valid_from":null,"valid_until_exclusive":null,"interval_status":"not_recorded","observed_on":observed},"assignment_basis":if curated{"curated"}else if derivations.is_empty(){"observed"}else{"inferred"},"derivations":derivations,"exceptions":[],"unresolved_facts":facts,"evidence":evidence,"statutory_basis":basis(&evidence),"legal_effect_verified":false})
}
fn provider_only(row: &Value) -> bool {
    row["a_source"] == "ba" && matches!(row["kind"].as_str(), Some("jobcenter" | "sgb2_traeger"))
}
const ROWS_SQL: &str = "SELECT c.*, a.name AS office_name, a.email AS office_email, a.source AS a_source, a.source_url AS a_url FROM competence c JOIN authority a ON a.id=c.authority_id WHERE c.kind=? AND a.valid_to IS NULL AND ((c.level='gemeinde' AND c.area=?) OR (c.level='kreis' AND c.area=?) OR (c.level='land' AND c.area=?) OR (c.level='plz' AND c.area IN (SELECT plz FROM gemeinde_plz WHERE ags=?))) ORDER BY c.rank,c.authority_id,c.level,c.area";
struct Place<'a> {
    ags: &'a str,
    municipality: &'a Value,
    kreis: Value,
    land: String,
}

// Return the independent BA district observation only if the selected
// office has no BA identifier. Never use it to pick or renumber an office.
fn unlinked_district(
    db: &Store, place: &Place, kind: &str, office: &Value,
) -> Result<Option<Value>> {
    if !matches!(kind, "jobcenter" | "sgb2_traeger")
        || !office["external_ids"]["ba_traeger"].is_null()
        || !office["external_id_candidates"]["ba_traeger"].is_null()
        // See ingest::ba::correct_hanau. A register built without the list of changes has the old membership.
        || (place.ags == "06435014" && place.kreis == "06435")
        || !has_table(db, "ba_single_district")?
    {
        return Ok(None);
    }
    let rows = db.rows(
        "SELECT d.kreis_ags, p.number, p.name, p.legal_form, p.observed_on, p.source_url,
                'ba' AS source, 'kreis:' || d.kreis_ags || '/traeger:' || p.number AS source_ref
         FROM ba_single_district d JOIN ba_provider p ON d.number=p.number WHERE d.kreis_ags=?",
        std::slice::from_ref(&place.kreis),
    )?;
    let [row] = rows.as_slice() else { return Ok(None) };
    let mut observation = row.clone();
    observation["office_link_verified"] = json!(false);
    observation["filing_address_verified"] = json!(false);
    observation["legal_effect_verified"] = json!(false);
    Ok(Some(observation))
}

#[test]
fn district_context_never_disambiguates_offices_or_replaces_known_providers() {
    let db = Store { db: rusqlite::Connection::open_in_memory().unwrap() };
    let loc = Value::Null;
    let p = Place { ags: "09123001", municipality: &loc, kreis: json!("09123"), land: "09".into() };
    let read = |place: &Place, kind, office: Value| unlinked_district(&db, place, kind, &office).unwrap();
    assert!(read(&p, "jobcenter", json!({})).is_none());
    db.db.execute_batch(
        "CREATE TABLE ba_single_district(kreis_ags TEXT, number TEXT);
         CREATE TABLE ba_provider(number TEXT, name TEXT, legal_form TEXT, observed_on TEXT, source_url TEXT);
         INSERT INTO ba_provider VALUES ('01234','Regional provider','gE','2026-12-21','https://example.org/');
         INSERT INTO ba_single_district VALUES ('09123','01234'),('06435','01234');"
    ).unwrap();
    let context = read(&p, "jobcenter", json!({})).unwrap();
    assert_eq!(context["office_link_verified"], false);
    assert_eq!(context["number"], "01234");
    assert!(context.get("authority_id").is_none());
    assert!(read(&p, "sgb2_traeger", json!({})).is_some());
    assert!(read(&p, "buergeramt", json!({})).is_none());
    assert!(read(&p, "jobcenter", json!({"external_ids":{"ba_traeger":"12345"}})).is_none());
    assert!(read(&p, "jobcenter", json!({"external_id_candidates":{"ba_traeger":["01234","12345"]}})).is_none());
    let old = Place { ags: "06435014", municipality: &loc, kreis: json!("06435"), land: "06".into() };
    assert!(read(&old, "jobcenter", json!({})).is_none());
    db.db.execute("INSERT INTO ba_single_district VALUES ('09123','01234')", []).unwrap();
    assert!(read(&p, "jobcenter", json!({})).is_none());
}

impl Place<'_> {
    fn rows(&self, db: &Store, kind: &str) -> Result<Vec<Value>> {
        let mut rows = db.rows(ROWS_SQL, &[json!(kind), json!(self.ags), self.kreis.clone(), json!(self.land), json!(self.ags)])?;
        if service_reviews::apply(db, self.ags, kind, &mut rows)? {
            return Ok(rows);
        }
        // The reviewed territories, individual offices and Land rules are the
        // allowlist. A separate list of Länder silently hides local reviews.
        if kind == "wohngeldstelle" && rows.len() >= 2 {
            if has_table(db, "authority_body")? {
                for row in &mut rows {
                    let body = db.rows("SELECT body_key FROM authority_body WHERE authority_id=?", std::slice::from_ref(&row["authority_id"]))?;
                    row["body_key"] = body.first().map_or(Value::Null, |b| b["body_key"].clone());
                    if row["source"] == "override" && row["derivation"] == crate::ingest::local_reviews::METHOD
                        && let [unit] = db.rows(
                            "SELECT value FROM authority_external_id WHERE authority_id=? AND scheme='pvog_oe'",
                            std::slice::from_ref(&row["authority_id"])
                        )?.as_slice()
                    {
                        row["current_pvog_oe"] = unit["value"].clone();
                    }
                }
            }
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
const ADDRESS: [&str; 3] = ["plz", "street", "house_number"];
/// Berlin and Hamburg have an office of this kind in each district.
fn by_district(db: &Store, ags: &str, kind: &str) -> Result<bool> {
    Ok(has_table(db, "plz_district")?
        && db.count("SELECT count(*) FROM competence WHERE kind=? AND level='gemeinde' AND area=? AND conditions LIKE '%\"bezirk\"%'", &[json!(kind), json!(ags)])? > 0)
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
    // a kind outside the benefits takes an address where each district has an office of its own
    let district_only = !asked.is_empty() && bk.is_none() && asked.iter().all(|f| ADDRESS.contains(f)) && by_district(db, municipality(s)?.0, kind)?;
    if !asked.is_empty() && bk.is_none() && !district_only {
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
    let ctx = Ctx { snap, day, s, op, kind, constraints };
    let municipalities = db.rows("SELECT * FROM gemeinde WHERE ags=?", &[json!(ags)])?;
    if municipalities.is_empty() && let Some(former) = crate::places::successor(db, ags)? {
        let mut today = s.clone();
        let (field, id) = if s["place_id"].is_string() { ("place_id", format!("place:ags:{}", text(&former["successor"]))) } else { ("ags", text(&former["successor"]).to_owned()) };
        today[field] = json!(id);
        let mut body = authority(db, &today, op)?;
        body["request_scope"] = s.clone();
        crate::places::note_former(&mut body, &former);
        return Ok(body);
    }
    let Some(location) = municipalities.first() else {
        return Ok(ctx.response(
            ags,
            "not_found_in_searched_scope",
            json!({"total":0,"searched":[ask("gemeinde",0)],"warnings":["unknown AGS"],"resolved":null,"candidates":[],"supervisory":[],"caveats":[],"inactive_caveats":[],"critical_warning":null}),
        ));
    };
    let place = Place { ags, municipality: location, kreis: location["kreis_ags"].clone(), land: ags.chars().take(2).collect() };
    // a benefit kind asked without facts answers from its own rows; a legacy alias without facts
    // answers exactly as before, unless its office depends on the district
    let by_district = by_district(db, ags, kind)?;
    let bk = match bk {
        Some(b) => Some(b),
        None if asked.is_empty() => benefit_kind(db, kind)?.filter(|b| b["alias"] == 0 || by_district),
        None => None,
    };
    match bk {
        None if by_district => district_answer(db, &ctx, &place, location, &given),
        None => legacy(db, &ctx, &place, location),
        Some(b) => benefit_answer(db, &ctx, &place, location, &b, &given),
    }
}
// A service relationship is scoped to the municipal assignment. The same
// authority can supply other services elsewhere under a different mandate.
fn identity_evidence(db: &Store, a: &mut Value, row: &Value, ags: &str) -> Result<()> {
    let rows = db.rows(
        "SELECT proof FROM identity_observation WHERE authority_id=? AND ags=?",
        &[row["authority_id"].clone(), json!(ags)],
    )?;
    let proof = rows.first().map_or(Value::Null, |v| benefit::parse_json(&v["proof"]));
    if proof["leika"] != "99008001012000"
        || proof["relation_url"] != row["source_url"]
        || proof["relation_sha256"].as_str().is_none_or(|s| s.len() != 64)
        || row["kind"] != "buergeramt" || row["level"] != "gemeinde" || row["area"] != ags
    {
        return Err(Error::new("integrity_check_failed", "identity-card service observation is missing or inconsistent", json!({})));
    }
    let item = &mut a["evidence"][0];
    item["supports"] = json!(["service", "territory", "office_role"]);
    item["does_not_establish"] = json!(["general_municipal_services", "filing_address", "statutory_basis", "validity_interval", "case_specific_applicability"]);
    item["content_hash"] = json!(format!("sha256:{}", text(&proof["relation_sha256"])));
    item["content_hash_status"] = json!("recorded");
    item["derived_by"] = json!("parser");
    item["record_locator"]["oe"] = proof["oe"].clone();
    item["record_locator"]["service_id"] = proof["service_id"].clone();
    a["assignment_basis"] = json!("observed");
    a["resolution_level"] = json!("service");
    a["service"] = proof;
    a["unresolved_facts"].as_array_mut().unwrap().push(json!({
        "code":"other_services","text":"The observation covers only identity-card applications. Other municipal services and filing addresses require separate verification."
    }));
    Ok(())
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
/// The offices of the districts the address can lie in, one if it is certain.
fn district_answer(db: &Store, ctx: &Ctx, place: &Place, location: &Value, given: &Map<String, Value>) -> Result<Value> {
    let address = district(db, place.ags, given)?;
    let known = match &address["bezirk"] {
        Value::Null => address["plz_bezirke"].as_array().cloned().unwrap_or_default(),
        one => vec![one.clone()],
    };
    let mut rows = place.rows(db, ctx.kind)?;
    rows.retain(|r| {
        let of = &benefit::parse_json(&r["conditions"])["bezirk"];
        of.is_null() || known.is_empty() || known.contains(of)
    });
    let ids = |primary: bool| rows.iter().filter(|r| (r["rank"] == 0) == primary).filter_map(|r| r["authority_id"].as_i64()).collect::<std::collections::BTreeSet<_>>();
    let (primary, supervisory): (Vec<i64>, Vec<i64>) = (ids(true).into_iter().collect(), ids(false).into_iter().collect());
    let forced = (primary.len() > 1).then(|| ("missing_facts", vec!["address".to_owned()]));
    finish(db, ctx, place, location, &rows, &primary, &supervisory, None, json!({"address_match":address}), forced)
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
    let attempted = extra_in["routing"]["attempted_kind"].as_str();
    let narrowing = extra_in["resolved_kind"].as_str().or(attempted).unwrap_or(kind).to_owned();
    let statutory = statutes(db, "authority_kind", &narrowing)?;
    let mut assignments = vec![];
    let mut filing = vec![];
    let mut related = vec![];
    let mut reviews: Vec<&Value> = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for r in rows {
        let mut a = office_assignment(r, &ctx.snap, &statutory, &scopes, &ctx.day);
        if provider_only(r) {
            a["resolution_level"] = json!("provider");
        }
        if r["derivation"] == "pvog_domestic_id" {
            identity_evidence(db, &mut a, r, ags)?;
        }
        qualify_assignment(db, &mut a, r, facts.and_then(|f| f.get(text(&r["kind"]))))?;
        seen.insert(r["authority_id"].as_i64().unwrap());
        let intakes = r["intake_rows"].as_array();
        if intakes.is_some() {
            wohngeld::evidence(&mut a, &r["decision_source"], false);
        }
        let review = r.get("service_review");
        if let Some(plan) = review {
            if !reviews.contains(&plan) { reviews.push(plan); }
            service_reviews::assignment(&mut a, r, plan, &ctx.day);
        }
        assignments.push(a);
        for other in r["related_rows"].as_array().into_iter().flatten() {
            let plan = &r["service_review"];
            let mut relation = office_assignment(other, &ctx.snap, &[], &scopes, &ctx.day);
            service_reviews::assignment(&mut relation, other, plan, &ctx.day);
            let id = other["authority_id"].as_i64().unwrap();
            seen.insert(id);
            if primary.contains(&id) || related.iter().any(|c: &Value| c["id"] == id) {
                // In a different benefit alternative this office is already
                // a candidate. Keep both assignments, present its card once.
                assignments.push(relation);
                continue;
            }
            let mut contact = card_for(db, &other["authority_id"], Some(text(&plan["kind"])))?;
            contact["assignment_id"] = relation["assignment_id"].clone();
            service_reviews::decorate(&mut contact, plan);
            if relation["function"] == "application_intake" {
                filing.push(contact);
            } else {
                related.push(contact);
            }
            assignments.push(relation);
        }
        for intake in intakes.into_iter().flatten() {
            let mut receipt = office_assignment(intake, &ctx.snap, &[], &scopes, &ctx.day);
            wohngeld::evidence(&mut receipt, &r["decision_source"], true);
            if let Some(url) = intake["office_identity_source"].as_str() {
                let id = receipt["assignment_id"].as_str().unwrap_or("");
                let identity = json!({"evidence_id":format!("evidence:wohngeld-intake-office:{id}"),"kind":"curated_source_review",
                    "source_url":url,"reviewed_on":wohngeld::reviewed_on(ags, &r["decision_source"]),"supports":["office_identity"]});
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
        let mut c = card_for(db, &json!(id), Some(&narrowing))?;
        if let Some(kinds) = extra_in["for_kinds"].get(id.to_string()) {
            c["for_kinds"] = kinds.clone();
        }
        // A service mailbox belongs to the reviewed assignment, never to the
        // authority as a whole or to a different service of the same office.
        if let Some(contact) = assignments.iter()
            .filter(|a| a["authority_id"] == *id && a["matter"]["code"] == narrowing)
            .filter_map(|a| a["evidence"].as_array()).flatten()
            .filter_map(|e| e["territory_review"].get("service_contact"))
            .find(|c| c["kind"] == narrowing && c["email"].is_string())
        {
            c["service_contact"] = contact.clone();
        }
        if let Some(service) = assignments.iter().find(|a|
            a["authority_id"] == *id && a["resolution_level"] == "service"
        ) {
            c["resolution_level"] = json!("service");
            c["leika"] = service["service"]["leika"].clone();
            c["service_name"] = service["service"]["name"].clone();
        }
        if let Some(r) = rows.iter().find(|r| r["rank"] == 0 && r["kind"] == narrowing
            && r["authority_id"] == *id && r["service_review"].is_object()) {
            service_reviews::decorate(&mut c, &r["service_review"]);
        }
        cards.push(c);
    }
    if cards.iter().any(|c| c["resolution_level"] == "service") {
        warnings.push("PVOG confirms only identity-card applications (Personalausweis). Other services and filing addresses are unverified.".into());
    }
    if let Some(provider) = cards.iter().find(|c| c["resolution_level"] == "provider") {
        warnings.push(if provider["street"].is_null() {
            "The BA district register identifies Jobcenter providers. It does not specify a local branch or filing address."
        } else {
            "The office is the Jobcenter as a whole, with the address the BA directory gives for it. Local branches are not listed."
        }.into());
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
    if !related.is_empty() { extra["related_offices"] = json!(related); }
    service_reviews::describe(&mut extra, &mut warnings, &reviews, &ctx.day);
    let status = match (forced, cards.len()) {
        (Some((_, needs)), _) => {
            warnings.insert(0, format!("the competent office depends on facts not given: {}; candidates are listed, none is selected", needs.join(", ")));
            extra["ambiguity"] = json!("missing_facts");
            extra["needs"] = json!(needs);
            "ambiguous_identity"
        }
        (None, 1) => "ok",
        (None, 0) if sup.is_empty() => {
            let missing = match attempted {
                Some("asylblg_aufnahme") => "Für die Landesaufnahme (asylblg_aufnahme) ist hier keine passende Leistungsbehörde verzeichnet. Bitte den Standort der Aufnahmeeinrichtung prüfen.".to_owned(),
                Some(k) => format!("no {k} matches these facts in this municipality"),
                None if extra_in["routing"]["mode"] == "routed" => "no office matches the supplied facts in this municipality".to_owned(),
                None => format!("no {kind} is recorded for this municipality"),
            };
            warnings.insert(0, missing);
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
            // Two units of one Landratsamt are no question of competence: a letter to it reaches the right house.
            if let Some(body) = cards[0].get("body").filter(|b| b["key"].is_string() && cards.iter().all(|c| c["body"]["key"] == b["key"])) {
                extra["ambiguity"] = json!("unit_of_one_body");
                extra["competent_body"] = json!({"name":body["name"],"key":body["key"],"administration":body["administration"]});
                warnings.push(format!("all candidates are units of one body: {}. Address a letter to it and name the matter", text(&body["name"])));
            }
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
    if single && let [office] = cards.as_slice()
        && let Some(area) = unlinked_district(db, place, kind, office)?
    {
        extra["ba_district"] = area;
        searched.push(ask("ba_single_district", 1));
        warnings.push("BA lists a provider for the district. Its link to the local office and the filing address are unverified.".into());
    }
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
    // Preserve a rule that definitely chose one kind even if there is
    // no corresponding office. Never use a conditional path as a match.
    unmatched: Option<(String, Vec<Value>)>,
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
                let kinds = benefit::text_list(&r["to_kinds"]);
                let targets = self.targets(&kinds, &next, &path)?;
                if depth == 0 && state == "satisfied" && targets.is_empty() && out.is_empty()
                    && let [k] = kinds.as_slice()
                {
                    self.unmatched = Some((k.clone(), path));
                }
                targets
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
    } else if let Some(b) = address.get("plz_bezirke").filter(|b| b.as_array().is_some_and(|b| !b.is_empty())) {
        facts.insert("bezirke".into(), b.clone());
    }
    // An address chooses the district and says nothing about the person: the Sozialamt there, which is the
    // same for all chapters, needs no question about the benefit.
    let address_only = given.keys().all(|k| k == "as_of" || ADDRESS.contains(&k.as_str()));
    let routed = given.keys().any(|k| k != "as_of") && !(kind == "sozialamt" && address_only && by_district(db, place.ags, kind)?);
    let mut router = Router { db, place, implied, evaluated: 0, unmatched: None };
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
    let attempted = router.unmatched.as_ref().map(|(k, _)| k.clone());
    if shown.is_empty() {
        shown.push((attempted.clone().unwrap_or_else(|| kind.to_owned()), Default::default()));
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
    let target = resolved_kind.clone().or_else(|| attempted.clone()).unwrap_or_else(|| kind.to_owned());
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
    if let Some((unmatched, path)) = router.unmatched {
        // routing.rules only describes a returned alternative. Keep a
        // rule that found no office separate, just like resolved_kind.
        extra["routing"]["attempted_kind"] = json!(unmatched);
        extra["routing"]["attempted_rules"] = json!(path);
    }
    // one kind, several offices, each tied to a fact not given (e.g. the Bezirk of an address):
    // the missing fact is named, the offices are candidates
    // (routed: a rule chose this kind only under a condition the request leaves open)
    let open_choice = decided && chosen.as_ref().is_some_and(|a| !a.definite && (a.ids.len() > 1 || routed) && !a.needs.is_empty());
    let forced = ((!decided && !pruned.is_empty() && !needs.is_empty()) || open_choice).then(|| ("missing_facts", needs.clone()));
    finish(db, ctx, place, location, &rows, &primary, &supervisory, Some(&kfacts), extra, forced)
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

/// Berlin has a Sozialamt in each district. An address in one names its office without a question about the
/// benefit, a postcode in two leaves these two, and without an address the answer asks for one.
#[test]
fn an_address_alone_chooses_the_office_of_the_district() {
    let db = Store { db: rusqlite::Connection::open_in_memory().unwrap() };
    db.db.execute_batch(include_str!("ingest/schema.sql")).unwrap();
    db.db.execute_batch(r#"PRAGMA foreign_keys=OFF;
        INSERT INTO build_info VALUES ('built_at','2026-12-23T03:00:00+01:00'),('schema_version','2'),('snapshots','{"pvog": "2026-06-10"}');
        INSERT INTO kreis(ags,land_code,name,kind) VALUES ('11000','11','Berlin','Kreisfreie Stadt');
        INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES ('11000000','110000000000','11000','Berlin, Stadt','Berlin','berlin');
        INSERT INTO authority_kind VALUES ('sgb12_kap3_ortlich','Kapitel 3'),('sgb12_kap4','Kapitel 4');
        INSERT INTO benefit_kind(kind,family,alias,implied) VALUES ('sozialamt','existenz',1,'{"ewf":false}'),
            ('sgb12_kap3_ortlich','existenz',0,'{"chapter_group":"3","ewf":false}'),('sgb12_kap4','existenz',0,'{"chapter_group":"4","ewf":false}');
        INSERT INTO benefit_route(family,seq,rule_id,conditions,to_kinds,text_de,legal_basis) VALUES
            ('existenz',70,'existenz-chapter-4','{"chapter_group":"4","ewf":false}','["sgb12_kap4"]','x','[]'),
            ('existenz',80,'existenz-chapter-3','{"chapter_group":"3","ewf":false}','["sgb12_kap3_ortlich"]','x','[]');
        INSERT INTO plz_district VALUES ('11000000','13347','["Mitte"]'),('11000000','12059','["Neukölln","Treptow-Köpenick"]');
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (1,'sozialamt','Mitte','mitte','override','x'),
            (2,'sozialamt','Neukölln','neukoelln','override','x'),(3,'sozialamt','Treptow-Köpenick','treptow-koepenick','override','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,conditions)
            SELECT a.id,k.kind,'gemeinde','11000000',0,'override','{"bezirk":"'||a.name||'"}' FROM authority a, benefit_kind k;"#).unwrap();
    let ask = |kind: &str, facts: Value| {
        let body = resolve(&db, &merged(json!({"place_id":"place:ags:11000000","kind":kind}), facts)).unwrap();
        let names = body["candidates"].as_array().unwrap().iter().map(|c| text(&c["name"]).to_owned()).collect::<Vec<_>>();
        (text(&body["status"]).to_owned(), text(&body["resolved"]["name"]).to_owned(), names, body["needs"].clone())
    };
    let all: Vec<String> = ["Mitte", "Neukölln", "Treptow-Köpenick"].map(String::from).to_vec();
    for kind in ["sozialamt", "sgb12_kap3_ortlich"] {
        assert_eq!(ask(kind, json!({"plz":"13347"})), ("ok".into(), "Mitte".into(), vec![], Value::Null), "{kind}");
        assert_eq!(ask(kind, json!({"plz":"12059"})), ("ambiguous_identity".into(), String::new(), all[1..].to_vec(), json!(["address"])), "{kind}");
        assert_eq!(ask(kind, json!({})), ("ambiguous_identity".into(), String::new(), all.clone(), json!(["address"])), "{kind}");
    }
    // Another kind with an office in each district takes the address too, and nothing else.
    db.db.execute_batch("INSERT INTO competence(authority_id,kind,level,area,rank,source,conditions)
        SELECT authority_id,'gewerbeamt',level,area,rank,source,conditions FROM competence WHERE kind='sozialamt'").unwrap();
    assert_eq!(ask("gewerbeamt", json!({"plz":"13347"})), ("ok".into(), "Mitte".into(), vec![], Value::Null));
    assert_eq!(ask("gewerbeamt", json!({"plz":"12059"})), ("ambiguous_identity".into(), String::new(), all[1..].to_vec(), json!(["address"])));
    assert_eq!(ask("gewerbeamt", json!({})), ("ambiguous_identity".into(), String::new(), all.clone(), json!(["address"])));
    for refused in [json!({"place_id":"place:ags:11000000","kind":"gewerbeamt","benefit_chapter":"4"}), json!({"place_id":"place:ags:11000000","kind":"standesamt","plz":"13347"})] {
        assert!(resolve(&db, &refused).is_err());
    }
    // A fact about the benefit still leads to the kind that decides about it.
    let body = resolve(&db, &json!({"place_id":"place:ags:11000000","kind":"sozialamt","plz":"13347","benefit_chapter":"4"})).unwrap();
    assert_eq!((&body["status"], &body["resolved_kind"]), (&json!("ok"), &json!("sgb12_kap4")));
}

/// Kusel has two units for one task. The answer selects neither, but the body that is competent is certain.
#[test]
fn units_of_one_body_name_the_body() {
    let db = Store { db: rusqlite::Connection::open_in_memory().unwrap() };
    db.db.execute_batch(include_str!("ingest/schema.sql")).unwrap();
    db.db.execute_batch(r#"PRAGMA foreign_keys=OFF;
        INSERT INTO build_info VALUES ('built_at','2026-12-23T03:00:00+01:00'),('schema_version','2'),('snapshots','{}');
        INSERT INTO kreis(ags,land_code,name,kind) VALUES ('01053','01','Herzogtum Lauenburg','Kreis');
        INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES ('01053001','010535308001','01053','Albsfelde','Albsfelde','albsfelde');
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (1,'sozialamt','Kreis X - Soziales','x','pvog','x'),(2,'sozialamt','Kreis X - Hilfen','x','pvog','x'),(3,'sozialamt','Amt Y','x','pvog','x');
        INSERT INTO administration VALUES ('01053','Kreis X','Barlachstr. 2','23909','Ratzeburg','info@example.org','2026-12-23');
        INSERT INTO authority_body VALUES (1,'Kreis X','01053','Soziales','["mail"]','2026-12-23'),(2,'Kreis X','01053','Hilfen','["mail"]','2026-12-23'),(3,'Amt Y','010535308','Amt Y','["name"]','2026-12-23');
        INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (1,'standesamt','gemeinde','01053001',0,'pvog'),(2,'standesamt','gemeinde','01053001',0,'pvog');"#).unwrap();
    let ask = || authority(&db, &json!({"ags":"01053001","kind":"standesamt"}), "authority_resolve").unwrap();
    let one = ask();
    assert_eq!((&one["status"], &one["ambiguity"], &one["resolved"]), (&json!("ambiguous_identity"), &json!("unit_of_one_body"), &Value::Null));
    assert_eq!((&one["competent_body"]["name"], &one["competent_body"]["administration"]["email"]), (&json!("Kreis X"), &json!("info@example.org")));
    db.db.execute("INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (3,'standesamt','gemeinde','01053001',0,'pvog')", []).unwrap();
    let two = ask();
    assert!(two["ambiguity"] == "competent_authority" && two["competent_body"].is_null());
}
