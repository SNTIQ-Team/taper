//! Interpret an intact service review, while preserving all source rows
//! and keeping filing points and related offices separate from decisions.
use super::*;

fn entry<'a>(plan: &'a Value, row: &Value) -> Option<&'a Value> {
    plan["offices"].as_array()?.iter().find(|o| {
        ["authority_id", "source_ref", "level", "area", "conditions"]
            .iter()
            .all(|key| o[key] == row[key])
    })
}

fn qualify(rows: &mut Vec<Value>, plan: &Value, count: i64) -> bool {
    let Some(offices) = plan["offices"].as_array() else {
        return false;
    };
    let active: Vec<_> = rows.iter().filter(|row| row["rank"] == 0).collect();
    if active.len() != offices.len()
        || count < 1
        || offices
            .iter()
            .filter(|o| o["function"] == "primary_office")
            .count() as i64
            != count
        || active.iter().any(|r| entry(plan, r).is_none())
        || offices
            .iter()
            .any(|o| !active.iter().any(|r| entry(plan, r) == Some(o)))
    {
        return false;
    }
    let mut others = vec![];
    rows.retain_mut(|r| {
        if r["rank"] != 0 {
            return true;
        }
        let office = entry(plan, r).unwrap();
        if office["function"] == "primary_office" {
            r["service_review"] = plan.clone();
            true
        } else {
            others.push(r.take());
            false
        }
    });
    if !others.is_empty() {
        // Only unconditional plans can have secondary offices. They are
        // emitted once even if two branches remain primary.
        if let Some(first) = rows.iter_mut().find(|r| r["rank"] == 0) {
            first["related_rows"] = json!(others);
        }
    }
    true
}

pub(super) fn apply(db: &Store, ags: &str, kind: &str, rows: &mut Vec<Value>) -> Result<bool> {
    if !matches!(
        kind,
        "wohngeldstelle" | "asylblg_behoerde" | "asylblg_grund" | "asylblg_analog"
    ) || rows.iter().filter(|r| r["rank"] == 0).take(2).count() < 2
        || !has_table(db, "service_review")?
    {
        return Ok(false);
    }
    let stored = db.rows(
        "SELECT plan,primary_count FROM service_review WHERE ags=? AND kind=?",
        &[json!(ags), json!(kind)],
    )?;
    let Some(r) = stored.first() else {
        return Ok(false);
    };
    let p = benefit::parse_json(&r["plan"]);
    Ok(p["ags"] == ags
        && p["kind"] == kind
        && qualify(rows, &p, r["primary_count"].as_i64().unwrap_or(0)))
}

pub(super) fn assignment(a: &mut Value, row: &Value, plan: &Value, day: &str) {
    let Some(office) = entry(plan, row) else {
        return;
    };
    let function = &office["function"];
    a["function"] = function.clone();
    a["service_role"] = office["role"].clone();
    a["relation"] = json!(match (text(function), text(&office["role"])) {
        ("application_intake", _) => "accepts_application_for",
        ("related_office", "provider") => "provider_for",
        ("related_office", _) => "also_listed_for",
        ("primary_office", "casework") => "handles_case_for",
        ("primary_office", "delegate") => "delegated_for",
        _ => "competent_for",
    });
    if office["role"] == "casework" {
        a["unresolved_facts"].as_array_mut().unwrap().push(json!({
            "code":"decision_scope",
            "text":"This office handles the case. Check service_review.scope_de and the cited sources before identifying the legal decision maker."
        }));
    }
    if a["statutory_basis"]["status"] == "not_recorded" {
        a["statutory_basis"]["note"] = json!(
            "The register observation and the local service review describe the office. No statutory assignment is recorded for this relation."
        );
    }
    let index = office["additional_source"].as_u64().unwrap_or(0) as usize;
    let source = &plan["sources"][index];
    if office.get("additional_source").is_some()
        && let Some(entry) = a["evidence"].as_array_mut().and_then(|items| {
            items.iter_mut().find(|it| {
                it["source_url"] == source["url"] && it["source_ref"] == office["source_ref"]
            })
        })
    {
        entry["content_hash"] = json!(format!("sha256:{}", text(&source["sha256"])));
        entry["content_hash_status"] = json!("recorded");
        entry["derived_by"] = json!("service_desk_review");
    }
    let due = text(&plan["review_due"]);
    let overdue = day > due;
    let id = display(&a["assignment_id"]);
    let proof = json!({"evidence_id":format!("evidence:service-review:{}:{id}",text(&plan["ags"])),
        "kind":"curated_source_review","source_url":source["url"],"reviewed_on":plan["reviewed_on"],
        "content_hash":format!("sha256:{}",text(&source["sha256"])),"content_hash_status":"recorded",
        "supports":["service_role","local_scope"],"review_due":due,
        "review_status":if overdue{"overdue"}else{"current"},"legal_effect_verified":false,
        "service_review":{"ags":plan["ags"],"kind":plan["kind"],"classification":plan["classification"],
        "role":office["role"],"function":function,"source_index":index,
        "source_count":plan["sources"].as_array().map(Vec::len)}});
    a["evidence"].as_array_mut().unwrap().push(proof);
    if overdue
        && !a["unresolved_facts"]
            .as_array()
            .is_some_and(|facts| facts.iter().any(|f| f["code"] == "curated_review_overdue"))
    {
        a["unresolved_facts"].as_array_mut().unwrap().push(json!({
            "code":"curated_review_overdue","text":format!("The local service review was due for re-check on {due}.")
        }));
    }
}

pub(super) fn decorate(card: &mut Value, plan: &Value) {
    if let Some(office) = plan["offices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o["authority_id"] == card["id"])
    {
        card["service_role"] = office["role"].clone();
        if let Some(c) = office.get("contact").filter(|c| c["kind"] == plan["kind"]) {
            card["service_contact"] = c.clone();
        }
    }
}

pub(super) fn describe(extra: &mut Value, warnings: &mut Vec<String>, plans: &[&Value], day: &str) {
    if plans.is_empty() {
        return;
    }
    if let [plan] = plans {
        extra["service_review"] = (*plan).clone();
    } else {
        extra["service_reviews"] = json!(plans);
    }
    for p in plans {
        let scope = text(&p["scope_de"]).to_owned();
        if !warnings.contains(&scope) {
            warnings.push(scope);
        }
        let due = text(&p["review_due"]);
        if day > due {
            warnings.push(format!("Die örtliche Zuordnung war bis {due} erneut zu prüfen. Bitte vor Antragstellung bestätigen lassen."));
        }
    }
}

#[test]
fn state_the_review_deadline_only_when_it_has_elapsed() {
    let plan = json!({"review_due":"2027-03-24","scope_de":"Nur diese Gemeinde."});
    for (day, expired) in [
        ("2026-12-24", false),
        ("2027-03-24", false),
        ("2027-03-25", true),
    ] {
        let mut extra = json!({});
        let mut warnings = vec![];
        describe(&mut extra, &mut warnings, &[&plan], day);
        assert_eq!(extra["service_review"], plan);
        assert_eq!(warnings[0], "Nur diese Gemeinde.");
        assert_eq!(warnings.iter().any(|w| w.contains("2027-03-24")), expired);
    }
}

#[test]
fn does_not_use_a_plan_after_an_observation_changes() {
    let rows = vec![
        json!({"authority_id":1,"rank":0}),
        json!({"authority_id":2,"rank":0}),
        json!({"authority_id":3,"rank":1}),
    ];
    let p = json!({"offices":[{"authority_id":2,"function":"primary_office"},{"authority_id":1,"function":"application_intake"}]});
    let mut active = rows.clone();
    assert!(qualify(&mut active, &p, 1));
    assert_eq!(active.len(), 2);
    assert_eq!(active[0]["related_rows"][0]["authority_id"], 1);
    assert_eq!(active[1], rows[2]);
    for key in ["authority_id", "level", "area", "source_ref", "conditions"] {
        let mut drift = rows.clone();
        drift[0][key] = json!("changed");
        let saved = drift.clone();
        assert!(!qualify(&mut drift, &p, 1));
        assert_eq!(drift, saved);
    }
}
