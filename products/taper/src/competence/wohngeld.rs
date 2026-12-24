//! PVOG may label both the deciding authority and a municipal intake desk "02".
//! Keep the territorial relation for both offices and qualify their functions
//! only when an official source settles which body decides.
use crate::ingest::REF;
use serde_json::{Value, json};

fn pvog_id(row: &Value) -> Option<&str> {
    if row["source"] == "override" && row["level"] == "gemeinde" && row["conditions"].is_null() {
        return crate::ingest::local_reviews::former_intake(row)
            .or_else(|| crate::ingest::local_reviews::retained_housing(row).map(|(oe, _, _)| oe));
    }
    let source = row["source_ref"].as_str()?.strip_prefix("pvog-wohngeld:")?;
    let (_, oe) = source.split_once(':')?;
    (row["source"] == "pvog" && row["level"] == "gemeinde" && row["conditions"].is_null())
        .then_some(oe)
}

fn office_named(title: &str, prefix: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let Some(rest) = title
        .strip_prefix(prefix)
        .and_then(|s| s.strip_prefix(name))
    else {
        return false;
    };
    rest.is_empty() || rest.starts_with(" -") || rest.starts_with(" (")
}

fn county_rule(ags: &str, kind: &str) -> Option<&'static Value> {
    let rule = REF["wohngeld_roles"]["land_rules"].get(ags.get(..2)?)?;
    (kind != "Kreisfreie Stadt" && !ags.ends_with("000") && rule["city_decides"].get(ags).is_none())
        .then_some(rule)
}

fn review(place: &Value, county: &str, decision: &Value, filing: &Value) -> Option<&'static str> {
    let ags = place["ags"].as_str()?;
    let (a, b) = (pvog_id(decision)?, pvog_id(filing)?);
    let known = REF["wohngeld_roles"]["office_reviews"]
        .as_array()?
        .iter()
        .find(|r| {
            r["deciding_oe"] == a
                && place[r["territory"].as_str().unwrap()]
                    .as_str()
                    .is_some_and(|id| id.starts_with(r["prefix"].as_str().unwrap()))
        });
    if let Some(record) = known.filter(|r| r["intake_oe"] == b) {
        return record["source"].as_str();
    }

    let rule = county_rule(ags, place["kind"].as_str()?)?;
    let name = place["name_simple"].as_str()?;
    let title = filing["office_name"].as_str()?;
    let municipal_office = [
        "Stadt ",
        "Stadtverwaltung ",
        "Gemeinde ",
        "Gemeindeverwaltung ",
        "Magistrat der Stadt ",
    ]
    .iter()
    .any(|prefix| office_named(title, prefix, name));
    // The PVOG relates this exact VG to the Wohngeld service for this AGS.
    // § 1(2) of the RP ordinance permits municipal or VG intake outside the online service.
    let vg = rule["filing_law"].is_string()
        && ["Verbandsgemeinde ", "Verbandsgemeindeverwaltung "]
            .iter()
            .any(|prefix| {
                title
                    .strip_prefix(prefix)
                    .is_some_and(|name| !name.trim().is_empty())
            });
    if !municipal_office && !vg {
        return None;
    }
    if let Some(record) = known.filter(|r| r["intake_oe"].is_null()) {
        return record["source"].as_str();
    }
    // A generic PVOG title can still identify a county desk through its
    // institutional mail domain and the Land's directory for this Kreis.
    if let Some(url) = rule["county_directory"]
        .get(ags.get(..5)?)
        .and_then(Value::as_str)
        && let Some(host) = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
        && let Some((_, domain)) = decision["office_email"]
            .as_str()
            .and_then(|v| v.rsplit_once('@'))
        && domain
            .trim()
            .eq_ignore_ascii_case(host.strip_prefix("www.").unwrap_or(&host))
    {
        return Some(url);
    }
    let deciding_title = decision["office_name"].as_str()?;
    let county_office = ["Landkreis ", "Kreisverwaltung ", "Kreis "]
        .iter()
        .any(|prefix| office_named(deciding_title, prefix, county))
        || (county.to_lowercase().ends_with("kreis") && office_named(deciding_title, "", county));
    if county_office {
        rule["source"].as_str()
    } else {
        None
    }
}

// A reviewed district office can have several municipal intake entries. Resolve
// only the exact registered set. An additional department needs its own review.
struct Offices {
    decision: usize,
    source: &'static str,
    filing: Vec<(usize, Option<&'static str>)>,
}

fn district_review(place: &Value) -> Option<(&'static Value, &'static Value)> {
    let ags = place["ags"].as_str()?;
    // A VG identifier cannot override a city's own statutory competence.
    if ags.starts_with("07") && county_rule(ags, place["kind"].as_str()?).is_none() {
        return None;
    }
    let district = REF["wohngeld_roles"]["reviewed_districts"].get(ags.get(..5)?)?;
    let territories = &district["filing_by_territory"];
    let receipts = territories.get(ags).or_else(|| {
        place["ars"]
            .as_str()?
            .get(..9)
            .and_then(|vg| territories.get(vg))
    })?;
    Some((district, receipts))
}

fn reviewed_offices(
    primary: &[(usize, &Value)],
    district: &'static Value,
    receipts: &'static Value,
) -> Option<Offices> {
    let receipts = receipts.as_object()?;
    if primary.len() != receipts.len() + 1 {
        return None;
    }
    let mut decision = None;
    let mut filing = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &(i, row) in primary {
        let oe = pvog_id(row)?;
        if !seen.insert(oe) {
            return None;
        }
        if district["deciding_oe"] == oe {
            if district["deciding_body"].is_string() && district["deciding_body"] != row["body_key"] {
                return None;
            }
            decision = Some(i);
        } else {
            if district["filing_body"].is_string() && district["filing_body"] != row["body_key"] {
                return None;
            }
            if let Some(bodies) = district.get("filing_bodies")
                && bodies.get(oe)?.as_str()? != row["body_key"].as_str()?
            {
                return None;
            }
            filing.push((i, receipts.get(oe)?.as_str()));
        }
    }
    Some(Offices {
        decision: decision?,
        source: district["source"].as_str()?,
        filing,
    })
}

fn paired_offices(primary: &[(usize, &Value)], place: &Value, county: &str) -> Option<Offices> {
    let &[(i, first), (j, second)] = primary else {
        return None;
    };
    if first["authority_id"] == second["authority_id"] {
        return None;
    }
    [(i, first, j, second), (j, second, i, first)]
        .iter()
        .find_map(|&(i, a, j, b)| {
            Some(Offices {
                decision: i,
                source: review(place, county, a, b)?,
                filing: vec![(j, None)],
            })
        })
}

/// Where the law of the Land gives the decision to the Kreis, its one office decides, and those of the municipality or
/// its association take the application. Whose office it is comes from the register (`authority_body`), not from a title.
fn offices_by_body(primary: &[(usize, &Value)], place: &Value) -> Option<Offices> {
    let ags = place["ags"].as_str()?;
    let rule = county_rule(ags, place["kind"].as_str()?)?;
    let association = place["ars"].as_str()?.get(..9)?;
    let (mut decision, mut filing) = (None, Vec::new());
    for &(i, row) in primary {
        pvog_id(row)?;
        match row["body_key"].as_str()? {
            key if Some(key) == ags.get(..5) => {
                if decision.replace(i).is_some() {
                    return None;
                }
            }
            key if key == ags || key == association => filing.push((i, None)),
            _ => return None,
        }
    }
    (!filing.is_empty()).then_some(Offices { decision: decision?, source: rule["source"].as_str()?, filing })
}

pub(super) fn qualify(rows: &mut Vec<Value>, place: &Value, county: &str) {
    let primary: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row["rank"] == 0)
        .collect();
    let mut ids = std::collections::HashSet::new();
    let mut offices_seen = std::collections::HashSet::new();
    if primary.len() < 2 || primary.iter().any(|(_, row)| {
        row["authority_id"].is_null()
            || !ids.insert(&row["authority_id"])
            || !pvog_id(row).is_some_and(|oe| !oe.is_empty() && offices_seen.insert(oe))
    }) {
        return;
    }
    for (_, row) in &primary {
        if row["source"] == "override"
            && let Some((_, retained, service)) = crate::ingest::local_reviews::retained_housing(row)
            && (offices_seen.len() != retained.len() + 1
                || !retained.iter().all(|oe| oe.as_str().is_some_and(|id| {
                    let reference = format!("pvog-wohngeld:{service}:{id}");
                    primary.iter().any(|(_, desk)| desk["source"] == "pvog"
                        && desk["area"] == row["area"] && desk["source_ref"] == reference)
                })))
        {
            return;
        }
    }
    // A changed set in a reviewed territory requires another review. The body
    // match alone does not establish that the new desk accepts applications.
    let offices = match district_review(place) {
        Some((district, receipts)) => reviewed_offices(&primary, district, receipts),
        None => paired_offices(&primary, place, county).or_else(|| offices_by_body(&primary, place)),
    };
    let Some(offices) = offices else {
        return;
    };
    let mut filing = Vec::new();
    for (index, identity_source) in offices.filing {
        let mut row = rows[index].clone();
        if let Some(url) = identity_source {
            row["office_identity_source"] = json!(url);
        }
        filing.push(row);
    }
    rows[offices.decision]["decision_source"] = json!(offices.source);
    rows[offices.decision]["intake_rows"] = json!(filing);
    rows.retain(|row| row["rank"] != 0 || row.get("intake_rows").is_some());
}

pub(super) fn reviewed_on(ags: &str, url: &Value) -> &'static str {
    let rules = &REF["wohngeld_roles"];
    rules["reviewed_districts"].get(ags.get(..5).unwrap_or(""))
        .into_iter().chain(rules["office_reviews"].as_array().into_iter().flatten())
        .find(|review| review["source"] == *url && review["reviewed_on"].is_string())
        .and_then(|review| review["reviewed_on"].as_str())
        .unwrap_or("2026-12-03")
}

pub(super) fn evidence(assignment: &mut Value, url: &Value, intake: bool) {
    let role = if intake {
        "application_intake"
    } else {
        "primary_office"
    };
    let id = assignment["assignment_id"].as_str().unwrap_or("");
    let ags = assignment["territory"]["key"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let land = ags.get(..2).unwrap_or("");
    let reviewed = reviewed_on(&ags, url);
    let review = json!({"evidence_id":format!("evidence:wohngeld-role:{id}"),"kind":"curated_source_review",
        "source_url":url,"reviewed_on":reviewed,"supports":["deciding_body"]});
    let state = &REF["wohngeld_roles"]["land_rules"][land];
    let evidence = assignment["evidence"].as_array_mut().unwrap();
    evidence.push(review);
    if state["source"].is_string() && state["source"] != *url {
        evidence.push(json!({"evidence_id":format!("evidence:wohngeld-deciding-body:{land}"),"kind":"curated_source_review",
            "source_url":state["source"],"supports":["deciding_body"]}));
    }
    if intake {
        evidence.push(json!({"evidence_id":"evidence:sgb-1-16-filing","kind":"statutory_evidence",
            "source_url":REF["wohngeld_roles"]["application_receipt"]["source"],"norm":REF["wohngeld_roles"]["application_receipt"]["norm"],"supports":["receipt_and_forwarding"]}));
        if let Some(law) = state["filing_law"].as_str()
            && state["city_decides"].get(&ags).is_none()
        {
            evidence.push(json!({"evidence_id":format!("evidence:wohngeld-filing-law:{land}"),"kind":"statutory_evidence",
                "source_url":law,"norm":"§ 1 Abs. 2 Landesverordnung über die Zuständigkeiten nach dem Wohngeldgesetz (Rheinland-Pfalz)","supports":["receipt_and_forwarding_outside_online_service"]}));
        }
        assignment["relation"] = json!("accepts_application_for");
        assignment["function"] = json!(role);
    }
    assignment["assignment_basis"] = json!("curated");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_kreis_decides_and_the_town_takes_the_application() {
        let office = |oe: &str, key: Value| json!({"source":"pvog","level":"gemeinde","rank":0,"authority_id":oe,"source_ref":format!("pvog-wohngeld:L1:{oe}"),"body_key":key});
        let place = |ags: &str, ars: &str| json!({"ags":ags,"ars":ars,"kind":"Kreisangehörige Gemeinde","name_simple":"Ort"});
        let ask = |rows: &[Value], ags: &str, ars: &str| {
            let mut rows = rows.to_vec();
            qualify(&mut rows, &place(ags, ars), "Altenkirchen (Westerwald)");
            rows.iter().map(|r| (r["authority_id"].as_str().unwrap().to_owned(), r["intake_rows"].as_array().map_or(0, Vec::len))).collect::<Vec<_>>()
        };
        let (kreis, association, village) = (office("K", json!("07132")), office("V", json!("071325009")), office("G", json!("07132001")));
        assert_eq!(ask(&[association.clone(), kreis.clone()], "07132001", "071325009001"), [("K".to_owned(), 1)]);
        assert_eq!(ask(&[association.clone(), kreis.clone(), village.clone()], "07132001", "071325009001"), [("K".to_owned(), 2)]);
        let open = |rows: &[Value], ags: &str, ars: &str| assert!(ask(rows, ags, ars).len() == rows.len());
        open(&[association.clone(), village.clone()], "07132001", "071325009001"); // no Kreis among them
        open(&[kreis.clone(), office("K2", json!("07132")), village.clone()], "07132001", "071325009001"); // two of the Kreis
        open(&[kreis.clone(), office("X", json!("07137"))], "07132001", "071325009001"); // a body from elsewhere
        open(&[kreis.clone(), office("X", Value::Null)], "07132001", "071325009001"); // nobody knows whose
        open(&[kreis.clone(), village.clone(), village.clone()], "07132001", "071325009001");
        let mut alias = office("Alias", json!("07132001"));
        alias["source_ref"] = village["source_ref"].clone();
        open(&[kreis.clone(), village.clone(), alias], "07132001", "071325009001");
        let mut same_card = office("Alias", json!("07132001"));
        same_card["authority_id"] = kreis["authority_id"].clone();
        open(&[kreis.clone(), same_card], "07132001", "071325009001");
        open(&[office("K", json!("01053")), office("G", json!("01053001"))], "01053001", "010530001001"); // no rule for this Land
        open(&[office("K", json!("06532")), office("G", json!("06532023"))], "06532023", "065320023023"); // Wetzlar decides itself
    }
    #[test]
    fn a_municipal_counter_is_bound_to_its_own_body() {
        let row = |oe: &str, body: &str| {
            json!({"source":"pvog","level":"gemeinde","body_key":body,
                   "source_ref":format!("pvog-wohngeld:test:{oe}")})
        };
        static RULE: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| json!({
            "district":{"deciding_oe":"A","deciding_body":"12061",
                "filing_bodies":{"B":"12061020"},"source":"https://example.org/housing"},
            "receipts":{"B":null}, "other":{"C":null}
        }));
        let district = &RULE["district"];
        let receipts = &RULE["receipts"];
        let county = row("A", "12061");
        let allowed = |body: &str| {
            reviewed_offices(&[(0, &county), (1, &row("B", body))], district, receipts)
                .is_some()
        };
        assert!(allowed("12061020"));
        assert!(!allowed("12061444"));
        assert!(!allowed("12061"));
        assert!(reviewed_offices(&[(0, &county), (1, &row("C", "12061020"))],
                                 district, &RULE["other"]).is_none());
    }

    #[test]
    fn reviewed_territory_requires_the_entire_distinct_card_set() {
        let row = |oe: &str| {
            json!({"source": "pvog", "level": "gemeinde",
            "source_ref": format!("pvog-wohngeld:test:{oe}")})
        };
        let district = row("L100039.OE.316890755");
        let vg = row("L100039.OE.228806920");
        let department = row("L100039.OE.228806942");
        let unknown = row("L100039.OE.999");
        let place = json!({"ags":"07137218","ars":"071375007218","kind":"Gemeinde"});
        let cards = [(0, &vg), (1, &district), (2, &department)];
        let (scope, receipts) = district_review(&place).unwrap();
        let offices = reviewed_offices(&cards, scope, receipts).unwrap();
        assert_eq!(offices.decision, 1);
        assert_eq!(offices.filing.len(), 2);
        for third in [&vg, &unknown] {
            assert!(
                reviewed_offices(&[(0, &vg), (1, &district), (2, third)], scope, receipts)
                    .is_none()
            );
        }
        assert!(reviewed_offices(&cards[..2], scope, receipts).is_none());
        assert!(
            district_review(&json!({"ags":"07137218","ars":"071375008218","kind":"Gemeinde"}))
                .is_none()
        );
    }

    #[test]
    fn a_body_match_cannot_override_a_reviewed_set() {
        let row = |oe: &str, body: &str| {
            json!({"source":"pvog","level":"gemeinde","rank":0,"authority_id":oe,
                "source_ref":format!("pvog-wohngeld:test:{oe}"),"body_key":body})
        };
        let place = json!({"ags":"07137218","ars":"071375007218","kind":"Gemeinde"});
        let district = row("L100039.OE.316890755", "07137");
        let vg = row("L100039.OE.228806920", "071375007");
        let department = row("L100039.OE.228806942", "071375007");
        let other = row("L100039.OE.999", "071375007");
        for mut rows in [
            vec![district.clone(), vg.clone()],
            vec![district.clone(), vg.clone(), vg.clone()],
            vec![district.clone(), vg.clone(), other.clone()],
            vec![district.clone(), vg.clone(), department.clone(), other],
        ] {
            let original = rows.clone();
            qualify(&mut rows, &place, "Mayen-Koblenz");
            assert_eq!(rows, original);
        }
        let mut complete = vec![district, vg, department];
        qualify(&mut complete, &place, "Mayen-Koblenz");
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0]["intake_rows"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_reviewed_decision_team_accepts_only_its_registered_filing_partner() {
        let place = json!({"ags":"06534011","ars":"065340011011","kind":"Stadt"});
        let team = json!({
            "authority_id":20815,"rank":0,"kind":"wohngeldstelle","level":"gemeinde",
            "area":"06534011","body_key":"06534","source":"override",
            "office_name":"Landkreis Marburg-Biedenkopf - Team Wohngeld und BAföG",
            "derivation":"local_service_review","source_ref":"service:wohngeld-marburg-kreis-06534011",
            "source_url":"https://verwaltungsportal.hessen.de/behoerde?org_id=L100001_392562279",
            "observed_on":"2026-12-23","current_pvog_oe":"L100001.OE.392562279"
        });
        let city = json!({"authority_id":5629,"rank":0,"kind":"wohngeldstelle","level":"gemeinde",
            "area":"06534011","body_key":"06534011","source":"pvog",
            "source_ref":"pvog-wohngeld:L100001.LB.8967519:L100001.OE.9056123"});
        let count = |a: Value, b: Value| {
            let mut rows = vec![a,b];
            qualify(&mut rows, &place, "Marburg-Biedenkopf");
            rows.len()
        };
        assert_eq!(count(team.clone(),city.clone()), 1);
        let mut changed = city.clone();
        changed["source_ref"] = json!("pvog-wohngeld:L100001.LB.8967519:OTHER");
        assert_eq!(count(team.clone(),changed), 2);
        let mut changed = team.clone();
        changed["current_pvog_oe"] = json!("OTHER");
        assert_eq!(count(changed,city.clone()), 2);
        let mut changed = city;
        changed["source_ref"] = json!("pvog-wohngeld:other:L100001.OE.9056123");
        assert_eq!(count(team,changed), 2);
    }

    #[test]
    fn large_district_cities_and_unidentified_desks_are_not_downgraded() {
        assert!(county_rule("07339005", "Stadt").is_none()); // Bingen
        assert!(county_rule("06534014", "Stadt").is_none()); // Marburg
        assert!(county_rule("12064472", "Stadt").is_none()); // state allows delegated offices
        assert!(office_named(
            "Gemeinde Beispiel - Bürgerbüro",
            "Gemeinde ",
            "Beispiel"
        ));
        assert!(!office_named(
            "Gemeinde Beispielhausen",
            "Gemeinde ",
            "Beispiel"
        ));
        assert!(!office_named("Wohngeldstelle", "Gemeinde ", "Beispiel"));
    }
}
