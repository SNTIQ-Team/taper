use crate::{registry::LABELS, store::*};
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}
pub fn display(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        v => v.to_string(),
    }
}
pub fn fields(item: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for k in keys {
        out[*k] = item[*k].clone()
    }
    out
}
pub fn has_table(db: &Store, name: &str) -> Result<bool> {
    Ok(db.count(
        "SELECT count(*) FROM sqlite_master WHERE name=? AND type='table'",
        &[json!(name)],
    )? > 0)
}
pub fn ask(source: &str, count: usize) -> Value {
    json!({"source":source,"status":"ok","count":count})
}
pub fn today(db: &Store) -> Result<String> {
    Ok(text(&db.rows("SELECT date('now','localtime') AS day", &[])?[0]["day"]).into())
}

// An office id can occur in more than one territory. A card has no request
// territory, so retain every candidate instead of exposing the last SQL row.
fn attach_identifiers(card: &mut Value, rows: Vec<Value>) {
    let mut groups = std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for row in rows {
        groups.entry(text(&row["scheme"]).into()).or_default().insert(text(&row["value"]).into());
    }
    let mut unique = json!({});
    let mut choices = serde_json::Map::new();
    for (scheme, values) in groups {
        if values.len() == 1 {
            unique[scheme] = json!(values.first());
        } else {
            choices.insert(scheme, json!(values));
        }
    }
    card["external_ids"] = unique;
    if !choices.is_empty() {
        card["external_id_candidates"] = Value::Object(choices);
    }
}

#[test]
fn external_numbers_do_not_depend_on_sql_row_order() {
    let mut rows = vec![
        json!({"scheme":"ba_traeger","value":"67402"}),
        json!({"scheme":"pvog_oe","value":"A"}),
        json!({"scheme":"ba_traeger","value":"62704"}),
    ];
    let mut card = json!({});
    attach_identifiers(&mut card, rows.clone());
    assert_eq!(card["external_ids"], json!({"pvog_oe":"A"}));
    assert_eq!(card["external_id_candidates"]["ba_traeger"], json!(["62704","67402"]));
    let mut reverse = json!({});
    rows.reverse();
    attach_identifiers(&mut reverse, rows);
    assert_eq!(reverse, card);
}

#[test]
fn shared_municipal_email_is_labelled_even_if_the_office_supplied_it() {
    let db = Store { db: rusqlite::Connection::open_in_memory().unwrap() };
    db.db.execute_batch(include_str!("ingest/schema.sql")).unwrap();
    db.db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO administration VALUES ('09123001','Ort','Markt 1','91234','Ort','info@example.org','2026-12-23');
        INSERT INTO authority(id,kind,name,name_norm,email,source,fetched_at)
            VALUES(1,'sozialamt','Sozialamt','sozialamt','Info@Example.org','pvog','2026-12-23');
        INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
            VALUES(1,'Ort','09123001','Sozialamt','[\"address\"]','2026-12-23');").unwrap();
    let read = || card(&db, &json!(1)).unwrap();
    let shared = read();
    assert_eq!(shared["email"], "Info@Example.org");
    assert_eq!(shared["email_scope"], "administration");
    assert_eq!(shared["body"]["administration"]["email"], "info@example.org");
    db.db.execute("UPDATE authority SET email='help@example.org'", []).unwrap();
    assert!(read().get("email_scope").is_none());
    db.db.execute("UPDATE authority SET email=NULL", []).unwrap();
    assert!(read().get("email_scope").is_none());
    assert!(read()["email"].is_null());
    db.db.execute("UPDATE administration SET email=NULL", []).unwrap();
    assert!(read().get("email_scope").is_none());
}

#[test]
fn provider_identity_is_distinct_from_an_office_and_requires_one_known_number() {
    let db = Store { db: rusqlite::Connection::open_in_memory().unwrap() };
    db.db.execute_batch(
        "CREATE TABLE authority(id INTEGER PRIMARY KEY, kind TEXT, name TEXT, source TEXT, street TEXT);
         INSERT INTO authority VALUES (1,'jobcenter','Local office','pvog','Office street');
         CREATE TABLE authority_external_id(authority_id INTEGER, scheme TEXT, value TEXT);
         INSERT INTO authority_external_id VALUES (1,'ba_traeger','01234');"
    ).unwrap();
    let read = || card(&db, &json!(1)).unwrap();
    let original = read();
    assert!(original.get("ba_provider").is_none()); // old database
    db.db.execute_batch(
        "CREATE TABLE ba_provider(number TEXT PRIMARY KEY, name TEXT, legal_form TEXT,
                                   observed_on TEXT, source_url TEXT);
         INSERT INTO ba_provider VALUES ('01234','Registered provider','gE','2026-12-21','https://example.org/');
         INSERT INTO ba_provider VALUES ('05678','Second provider','zkT','2026-12-21','https://example.org/');"
    ).unwrap();
    let mut enriched = read();
    let provider = enriched.as_object_mut().unwrap().remove("ba_provider").unwrap();
    assert_eq!(enriched, original);
    assert_eq!(provider["name"], "Registered provider");
    assert_eq!(provider["number"], "01234");
    assert_eq!(provider["observed_on"], "2026-12-21");
    assert_eq!(provider["source_ref"], "traeger:01234");
    assert!(provider.get("street").is_none());
    db.db.execute("INSERT INTO authority_external_id VALUES (1,'ba_traeger','05678')", []).unwrap();
    assert!(read().get("ba_provider").is_none()); // ambiguous
    db.db.execute_batch("DELETE FROM authority_external_id;
                         INSERT INTO authority_external_id VALUES (1,'ba_traeger','00000');").unwrap();
    assert!(read().get("ba_provider").is_none()); // unknown
}

pub fn card(db: &Store, id: &Value) -> Result<Value> {
    card_for(db, id, None)
}

pub fn card_for(db: &Store, id: &Value, matter: Option<&str>) -> Result<Value> {
    let rows = db.rows(
        "SELECT * FROM authority WHERE id=?",
        std::slice::from_ref(id),
    )?;
    let Some(row) = rows.first() else {
        return Err(Error::new(
            "integrity_check_failed",
            "referenced authority is absent",
            json!({}),
        ));
    };
    let mut card = row.clone();
    card.as_object_mut()
        .unwrap()
        .retain(|k, _| !k.starts_with("source"));
    let identifiers = db.rows(
        "SELECT scheme,value FROM authority_external_id WHERE authority_id=?",
        std::slice::from_ref(id),
    )?;
    attach_identifiers(&mut card, identifiers);
    if has_table(db, "office_contact_source")?
        && let [source] = db.rows(
            "SELECT * FROM office_contact_source WHERE authority_id=?",
            std::slice::from_ref(id),
        )?.as_slice()
    {
        let contact_list = |raw: &str| serde_json::from_str::<Vec<Value>>(raw)
            .map(Value::Array).map_err(|_| Error::new("unavailable",
                "invalid office contact evidence", json!({"failed_components":["office_contact_source"]})));
        // A service-only source must stay out of generic and unrelated cards.
        let fields = contact_list(text(&source["fields"]))?;
        if fields.as_array().is_some_and(|f| !f.is_empty()) || source["original_name"].is_string() {
            card["contact_source"] = json!({
                "url":source["url"], "observed_at":source["observed_at"], "sha256":source["sha256"],
                "fields":fields
            });
        }
        if let Some(sites) = source["service_locations"].as_str() {
            card["service_locations"] = contact_list(sites)?;
        }
        if let Some(name) = source["original_name"].as_str() {
            card["contact_source"]["original_name"] = json!(name);
            card["contact_source"]["fields"].as_array_mut().unwrap().push(json!("name"));
        }
        if let (Some(kind), Some(contacts)) = (matter, source["service_contacts"].as_str()) {
            let by_kind = serde_json::from_str::<Value>(contacts).map_err(|_| Error::new("unavailable",
                "invalid service contact evidence", json!({"failed_components":["office_contact_source"]})))?;
            if let Some(contact) = by_kind.get(kind) && contact["kind"] == kind {
                card["service_contact"] = contact.clone();
            }
        }
    }
    // Keep the office label intact. Only a unique BA number can name its
    // provider. Do not select among competing IDs or guess by district.
    if let Some(number) = card["external_ids"].get("ba_traeger")
        && has_table(db, "ba_provider")?
        && let [provider] = db.rows(
            "SELECT number, name, legal_form, observed_on, source_url,
                    'ba' AS source, 'traeger:' || number AS source_ref
             FROM ba_provider WHERE number=?",
            std::slice::from_ref(number),
        )?.as_slice()
    {
        let mut provider = provider.clone();
        if has_table(db, "ba_contact")?
            && let [contact] = db.rows("SELECT street,plz,city,postal_address,phone,fax,email,issued_on,source_url FROM ba_contact WHERE number=?", std::slice::from_ref(number))?.as_slice()
        {
            provider["contact"] = contact.clone();
        }
        card["ba_provider"] = provider;
    }
    // Whose office it is was inferred, and the answer shows from what. The body can be written to where the office
    // has no mail of its own.
    if has_table(db, "administration")?
        && let [body] = db.rows(
            "SELECT b.body,b.body_key,b.source_name,b.evidence,b.observed_on,d.street,d.plz,d.city,d.email FROM authority_body b LEFT JOIN administration d ON d.key=b.body_key WHERE b.authority_id=?",
            std::slice::from_ref(id),
        )?.as_slice()
    {
        if body["source_name"] != card["name"] {
            card["name_in_register"] = body["source_name"].clone();
        }
        card["body"] = json!({"name":body["body"],"key":body["body_key"],"assignment_basis":"inferred",
            "evidence":serde_json::from_str::<Value>(text(&body["evidence"])).unwrap_or_default(),"observed_on":body["observed_on"],
            "administration":{"street":body["street"],"plz":body["plz"],"city":body["city"],"email":body["email"],
                "note":"General address and mail of the administration. Departmental contacts can differ."}});
        let line = text(&body["street"]).trim();
        if let Some(first) = crate::ingest::post_box(line, false) {
            let admin = &mut card["body"]["administration"];
            admin["postal_address"] = json!(format!("{first}, {} {}", text(&body["plz"]), text(&body["city"])));
            admin["street"] = Value::Null;
        } else if line.eq_ignore_ascii_case("Postfach") {
            let admin = &mut card["body"]["administration"];
            admin["street"] = Value::Null;
            admin["postal_address_incomplete"] = json!(true);
        }
        // An office listing can repeat the administration's common inbox.
        // Keep the published spelling and indicate the scope even on a
        // departmental card. Matching only the domain is insufficient.
        let inbox = text(&card["email"]).trim();
        if !inbox.is_empty() && inbox.eq_ignore_ascii_case(text(&body["email"]).trim()) {
            card["email_scope"] = json!("administration");
        }
        if card["body"]["evidence"] == json!(["local_service_review"]) {
            card["body"]["assignment_basis"] = json!("local_service_review");
        }
        if card["body"]["evidence"] == json!(["published_department"])
            && has_table(db, "authority_body_source")?
            && let [review] = db.rows(
                "SELECT url,observed_at,sha256,note FROM authority_body_source WHERE authority_id=?",
                std::slice::from_ref(id),
            )?.as_slice()
        {
            card["body"]["assignment_basis"] = json!("published_department");
            card["body"]["source"] = review.clone();
        }
        if row["source"] == "override" && card["body"]["evidence"] == json!(["published_administration"]) {
            card["resolution_level"] = json!("administration");
            card["body"]["assignment_basis"] = json!("published_administration");
            if card["email"].is_string() {
                card["email_scope"] = json!("administration");
            }
        }
        if row["source"] == "destatis" && card["body"]["evidence"] == json!(["competent_body_by_law"]) {
            card["resolution_level"] = json!("administration");
            card["body"]["assignment_basis"] = json!("competent_body_by_law");
            if card["email"].is_string() {
                card["email_scope"] = json!("administration");
            }
        }
        if has_table(db, "administration_contact_source")?
            && let [review] = db.rows(
                "SELECT email_source,street_source,note FROM administration_contact_source WHERE body_key=?",
                std::slice::from_ref(&body["body_key"]),
            )?.as_slice()
        {
            let admin = &mut card["body"]["administration"];
            for key in ["email_source", "street_source"] {
                if let Ok(source) = serde_json::from_str::<Value>(text(&review[key])) {
                    admin[key] = source;
                }
            }
            if review["note"].is_string() {
                admin["note_de"] = review["note"].clone();
            }
        }
    }
    if row["source"] == "ba" && row["kind"] == "jobcenter" {
        card["resolution_level"] = json!("provider");
    }
    card["provenance"] =
        json!({"source":row["source"],"url":row["source_url"],"fetched_at":row["fetched_at"]});
    Ok(card)
}
pub fn court_for(db: &Store, id: &Value) -> Result<Value> {
    if !has_table(db, "court_authority")? {
        return Ok(Value::Null);
    }
    Ok(db
        .rows(
            "SELECT court_id FROM court_authority WHERE authority_id=?",
            std::slice::from_ref(id),
        )?
        .last()
        .map_or(Value::Null, |r| r["court_id"].clone()))
}
pub type Scope = (&'static str, String, &'static str);
pub fn geo_scopes(db: &Store, ags: &str) -> Result<Vec<Scope>> {
    if ags.is_empty() {
        return Ok(vec![]);
    }
    let mut result = vec![("gemeinde", ags.into(), "municipality")];
    if let Some(k) = db
        .rows("SELECT kreis_ags FROM gemeinde WHERE ags=?", &[json!(ags)])?
        .first()
        .and_then(|r| r["kreis_ags"].as_str())
        .filter(|x| !x.is_empty())
    {
        result.push(("kreis", k.into(), "district"));
    }
    result.push(("land", ags.chars().take(2).collect(), "land"));
    Ok(result)
}
pub struct Caveats {
    pub active: Vec<Value>,
    pub inactive: Vec<Value>,
}
impl Caveats {
    pub fn read(db: &Store, scopes: &[Scope], matter: Option<&str>, day: &str) -> Result<Self> {
        // Only the rows of the requested scopes (idx_caveat_scope) and the global ones, as the
        // Python service read them; scanning the whole table cost most of a resolution's time.
        let mut keys: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
        for (level, key, _) in scopes {
            let list = keys.entry(level).or_default();
            if !list.contains(&key.as_str()) {
                list.push(key);
            }
        }
        let mut rows = Vec::new();
        for (level, list) in keys {
            for chunk in list.chunks(400) {
                let marks = vec!["?"; chunk.len()].join(",");
                let mut args = vec![json!(level)];
                args.extend(chunk.iter().map(|k| json!(k)));
                rows.extend(db.rows(
                    &format!("SELECT * FROM caveat WHERE scope_level=? AND scope_key IN ({marks})"),
                    &args,
                )?);
            }
        }
        rows.extend(db.rows("SELECT * FROM caveat WHERE scope_level='global'", &[])?);
        let mut seen = std::collections::HashSet::new();
        rows.retain(|r| seen.insert(r["id"].as_i64()));
        let mut items = Vec::new();
        for row in rows {
            if matter.is_some() && !row["matter"].is_null() && row["matter"].as_str() != matter {
                continue;
            }
            let mut via = Vec::new();
            for (level, key, role) in scopes {
                if row["scope_level"] == *level && row["scope_key"] == *key {
                    let entry = json!({"scope_level":level,"scope_key":key,"role":role});
                    if !via.contains(&entry) {
                        via.push(entry)
                    }
                }
            }
            if row["scope_level"] == "global" {
                via.push(
                    json!({"scope_level":"global","scope_key":row["scope_key"],"role":"global"}),
                );
            }
            if via.is_empty() {
                continue;
            }
            let mut item = fields(
                &row,
                &[
                    "id",
                    "scope_level",
                    "scope_key",
                    "matter",
                    "severity",
                    "text_de",
                    "source",
                    "valid_from",
                    "valid_until_exclusive",
                ],
            );
            let reason = if row["valid_from"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && day < s)
            {
                Some("not_yet_valid")
            } else if row["valid_until_exclusive"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && day >= s)
            {
                Some("expired")
            } else {
                None
            };
            item["active"] = json!(reason.is_none());
            item["inactive_reason"] = json!(reason);
            item["applies_via"] = json!(via);
            items.push(item);
        }
        items.sort_by_key(|r| {
            (
                match text(&r["severity"]) {
                    "block" => 0,
                    "warn" => 1,
                    "info" => 2,
                    _ => 9,
                },
                r["id"].as_i64(),
            )
        });
        let (active, inactive) = items.into_iter().partition(|r| r["active"] == true);
        Ok(Self { active, inactive })
    }
    pub fn warnings(&self) -> Vec<String> {
        let mut out: Vec<_> = self
            .active
            .iter()
            .map(|v| format!("[{}] {}", text(&v["severity"]), text(&v["text_de"])))
            .collect();
        if !self.inactive.is_empty() {
            out.push(format!("{} caveat(s) outside their validity interval are listed in inactive_caveats and do not qualify this current answer",self.inactive.len()));
        }
        out
    }
    pub fn critical(&self) -> Option<String> {
        let critical: Vec<_> = self
            .active
            .iter()
            .filter(|r| matches!(text(&r["severity"]), "warn" | "block"))
            .map(|r| {
                format!(
                    "[{}] {}",
                    text(&r["severity"]).to_uppercase(),
                    text(&r["text_de"])
                )
            })
            .collect();
        (!critical.is_empty()).then(|| {
            format!(
                "ACHTUNG. {} Vorbehalt(e) zu diesem Ergebnis: {}",
                critical.len(),
                critical.join(" | ")
            )
        })
    }
    pub fn qualify(&self, assignments: &mut [Value]) {
        for a in assignments {
            let id = display(&a["authority_id"]);
            let mut matched = vec![];
            for r in &self.active {
                let hit = r["applies_via"].as_array().is_some_and(|via| {
                    via.iter().any(|v| match text(&v["scope_level"]) {
                        "authority" => v["scope_key"] == id,
                        "court" => !a["court_id"].is_null() && v["scope_key"] == a["court_id"],
                        "assignment" => v["scope_key"] == a["assignment_id"],
                        _ => false,
                    })
                });
                if hit {
                    matched.push(json!({"caveat_id":r["id"],"severity":r["severity"],"text_de":r["text_de"]}))
                }
            }
            a["exceptions"] = json!(matched);
        }
    }
}
pub fn statutes(db: &Store, subject: &str, matter: &str) -> Result<Vec<Value>> {
    if !has_table(db, "assignment_evidence")? {
        return Ok(vec![]);
    }
    db.rows(
        "SELECT * FROM assignment_evidence WHERE subject=? AND matter=?",
        &[json!(subject), json!(matter)],
    )
}
pub fn add_statutes(
    out: &mut Vec<Value>,
    rows: &[Value],
    territory: &[Scope],
    court: &Value,
    day: &str,
) {
    for r in rows {
        if !territory
            .iter()
            .any(|(l, k, _)| r["territory_level"] == *l && r["territory_key"] == *k)
        {
            continue;
        }
        if !r["court_id"].is_null() && r["court_id"] != *court {
            continue;
        }
        let from = text(&r["valid_from"]);
        let until = text(&r["valid_until_exclusive"]);
        let active = (from.is_empty() || from <= day) && (until.is_empty() || day < until);
        let base = fields(
            r,
            &[
                "citation",
                "norm_id",
                "passage",
                "source_url",
                "observed_on",
                "valid_from",
                "valid_until_exclusive",
                "derived_by",
                "note",
            ],
        );
        out.push(merged(base,json!({"evidence_id":format!("evidence:curated:{}",display(&r["id"])),"kind":r["evidence_kind"],"interval_status":if active{"current"}else{"not_current"},"territory":{"level":r["territory_level"],"key":r["territory_key"]},"legal_effect_verified":r["legal_effect_verified"].as_i64().unwrap_or(0)!=0})));
    }
}
pub fn basis(evidence: &[Value]) -> Value {
    let entries: Vec<_> = evidence
        .iter()
        .filter(|r| r["kind"] == "statutory_assignment")
        .collect();
    if entries.is_empty() {
        json!({"status":"not_recorded","evidence_ids":[],"note":"No statutory assignment is recorded for this relation; the register observation is the only evidence."})
    } else {
        json!({"status":"recorded","evidence_ids":entries.iter().map(|r|&r["evidence_id"]).collect::<Vec<_>>(),"legal_effect_verified":entries.iter().all(|r|r["legal_effect_verified"]==true)})
    }
}
pub fn all_evidence(items: &[Value]) -> Vec<Value> {
    let mut ids = HashSet::new();
    items
        .iter()
        .filter_map(|r| r["evidence"].as_array())
        .flatten()
        .filter(|r| ids.insert(display(&r["evidence_id"])))
        .cloned()
        .collect()
}
pub struct CourtObservation<'a> {
    pub place: &'a Value,
    pub matter: &'a str,
    pub label: &'a Value,
    pub snapshot: &'a Value,
    pub statutory: &'a [Value],
    pub territory: &'a [Scope],
    pub day: &'a str,
}
pub fn court_assignment(observation: &CourtObservation<'_>, row: &Value, court: &Value) -> Value {
    let CourtObservation {
        place,
        matter,
        label,
        snapshot: snap,
        statutory,
        territory,
        day,
    } = *observation;
    let (plz, ortk, ort) = (
        text(&place["plz"]),
        text(&place["ortk"]),
        text(&place["ort"]),
    );
    let role = text(&row["role"]);
    let pos = row["position"].as_i64().unwrap_or(0);
    let observed = &snap["source_snapshots"]["justiz"];
    let register = &LABELS["registers"]["justizadressen"];
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([("plz", plz), ("ort", ort), ("ang", matter)])
        .finish();
    let mut evidence = vec![
        json!({"evidence_id":format!("evidence:register:justizadressen:{}:{plz}:{ortk}:{matter}",display(observed)),"kind":"register_observation","register":{"id":"justizadressen","name":register["name"]},"observed_on":observed,"snapshot":observed.as_str().map(|v|format!("justiz/{v}")),"query":{"plz":plz,"ort":ort,"ang":matter},"source_url":format!("{}?{query}",text(&register["url"])),"record_locator":{"table":"court_chain","plz":plz,"ortk":ortk,"matter":matter,"role":role,"position":pos},"supports":["matter","territory","instance_position"],"does_not_establish":["statutory_basis","validity_interval","case_specific_applicability","appeal_availability"],"content_hash":null,"content_hash_status":"not_retained","derived_by":"parser","legal_effect_verified":false}),
    ];
    add_statutes(&mut evidence, statutory, territory, court, day);
    let facts = &LABELS["court_unresolved"];
    let mut unresolved = vec![&facts["case_specific_applicability"]];
    if role == "court" && pos == 1 && matter == "zivil" {
        unresolved.push(&facts["first_instance_by_value_or_assignment"])
    }
    if role == "court" && pos > 1 {
        unresolved.push(&facts["appeal_availability_not_assessed"])
    }
    let function = match (role, pos) {
        ("court", 1) => "first_instance_listed",
        ("court", _) => "higher_instance_listed",
        ("prosecution", _) => "prosecution_listed",
        _ => "listed",
    };
    json!({"assignment_id":format!("assignment:court:{plz}:{ortk}:{matter}:{role}:{pos}"),"relation":"competent_for","function":function,"authority_id":row["authority_id"],"court_id":court,"matter":{"code":matter,"label_de":label},"territory":{"place_id":format!("place:jz:{plz}:{ortk}"),"type":"court_register_place","plz":plz,"ortk":ortk,"ort":ort},"conditions":row["note"].as_str().filter(|v|!v.is_empty()).into_iter().collect::<Vec<_>>(),"role":role,"position":pos,"temporal":{"mode":"current_only","valid_from":null,"valid_until_exclusive":null,"interval_status":"not_recorded","observed_on":observed},"assignment_basis":"observed","derivations":[],"exceptions":[],"unresolved_facts":unresolved,"evidence":evidence,"statutory_basis":basis(&evidence),"legal_effect_verified":false})
}
