//! Narrow corrections where current municipal service pages differ from a
//! register entry or from the general rule for the municipality. Keep the
//! original office number for any unaffected work it still does.
use super::{pvog, s};
use crate::store::normalize;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

static DATA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("local_reviews.json")).unwrap());
pub(crate) const METHOD: &str = "local_service_review";

// A municipal service page may close a gap in one town while PVOG already
// lists the same department for a neighbouring town. Only share a card when
// the identity, administration and published contact agree.
fn matching_department(db: &Connection, office: &Value) -> Result<Option<i64>> {
    let Some(oe) = office["preferred_pvog_oe"].as_str() else {
        return Ok(None);
    };
    let cards = db
        .prepare_cached(
            "SELECT a.id, a.source='pvog' AND a.name=? AND a.street=? AND a.plz=?
            AND a.city=? AND a.email=? AND b.body_key=?
         FROM authority a JOIN authority_external_id x ON a.id=x.authority_id
         LEFT JOIN authority_body b ON a.id=b.authority_id
         WHERE x.scheme='pvog_oe' AND x.value=? AND a.valid_to IS NULL",
        )?
        .query_map(
            params![
                s(office, "name"),
                s(office, "street"),
                s(office, "plz"),
                s(office, "city"),
                s(office, "email"),
                s(office, "body"),
                oe
            ],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<bool>>(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    match cards.as_slice() {
        [] => Ok(None),
        [(id, Some(true))] => Ok(Some(*id)),
        _ => anyhow::bail!("conflicting office identity or published contact for {oe}"),
    }
}

// A service page may correct just one field. Bind the correction to the
// observed old value and never move coordinates along with a street address.
pub(super) fn reconcile_contact(db: &Connection, id: i64, office: &Value) -> Result<()> {
    let before = &office["previous_contact"];
    let mut changes = Vec::new();
    for field in [
        "street",
        "city",
        "plz",
        "postal_address",
        "phone",
        "fax",
        "email",
    ] {
        // A retained assignment uses plz to identify the predecessor.
        // Only a separate, explicit field correction can change a ZIP code.
        if field == "plz" && office["pvog_oe"].is_string() {
            continue;
        }
        let new = office[field].as_str();
        if field == "postal_address" && office["withhold_postal_address"] == true {
            ensure!(
                new.is_none()
                    && before[field].is_string()
                    && s(&office["contact_source"], "url").starts_with("https://")
                    && s(&office["contact_source"], "sha256").len() == 64,
                "missing evidence for withholding address of {id}"
            );
        } else if new.is_none() {
            continue;
        }
        let Some(old) = before.get(field) else {
            anyhow::bail!("missing previous {field} for office {id}");
        };
        ensure!(old.is_null() || old.is_string(), "invalid previous {field}");
        let sql = format!("SELECT {field} IS ? FROM authority WHERE id=? AND valid_to IS NULL");
        ensure!(
            db.query_row(&sql, params![old.as_str(), id], |r| r.get::<_, bool>(0))?,
            "changed {field} for office {id}"
        );
        changes.push((field, new, old.as_str()));
    }
    for (field, new, old) in changes {
        let coordinates = if matches!(field, "street" | "city" | "plz") && new != old {
            ",lat=NULL,lon=NULL"
        } else {
            ""
        };
        db.execute(
            &format!("UPDATE authority SET {field}=?{coordinates} WHERE id=?"),
            params![new, id],
        )?;
    }
    Ok(())
}

/// The rule establishes the territorial responsibility of the municipality
/// only. Derive its *general* contact from the dated directory, as for the
/// other statutory assignments, without asserting a departmental mailbox.
fn municipal_contact(db: &Connection, rule: &Value) -> Result<i64> {
    let office = &rule["office"];
    let key = s(office, "body");
    let name = s(office, "name");
    let plz = s(office, "plz");
    let kind = s(office, "kind");
    let family = match kind {
        "asylblg_behoerde" => json!(["asylblg_behoerde", "asylblg_grund", "asylblg_analog"]),
        "sozialamt" => json!([
            "sozialamt",
            "sgb12_kap3_ortlich",
            "sgb12_kap4",
            "sgb12_kap5_9_ortlich"
        ]),
        "wohngeldstelle" if !s(rule, "requires_housing_service").is_empty() => {
            json!(["wohngeldstelle"])
        }
        _ => anyhow::bail!("unsupported municipal office type {kind}"),
    };
    // For a joint administration an exact match to one member is insufficient.
    // Require a reviewed delegation and the entire current set of member towns.
    let territory = match key.len() {
        8 => rule["areas"] == json!([key]),
        9 if key.as_bytes()[5] == b'5'
            && kind == "asylblg_behoerde"
            && rule["delegated_scope"] == true
            && !s(rule, "requires_service").is_empty() =>
        {
            let members = db
                .prepare_cached("SELECT ags FROM gemeinde WHERE substr(ars,1,9)=? ORDER BY ags")?
                .query_map([key], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            !members.is_empty() && rule["areas"] == json!(members)
        }
        _ => false,
    };
    ensure!(
        territory
            && key.bytes().all(|c| c.is_ascii_digit())
            && rule["kinds"] == family
            && rule.get("share_office_with").is_none()
            && office
                == &json!({"municipal_address":true,"body":key,"plz":plz,"name":name,"kind":kind}),
        "invalid municipal office for {key}"
    );
    let inserted = db.prepare_cached(
        "INSERT INTO authority(kind,name,name_norm,street,plz,city,postal_address,email,source,source_url,fetched_at)
         SELECT ?,name,?,street,plz,city,
                CASE WHEN street IS NULL THEN name||', '||plz||' '||city END,email,'destatis',?,observed_on
         FROM administration WHERE key=? AND name=? AND plz=? AND observed_on=?"
    )?.execute(params![kind,normalize(name),super::competent_bodies::ADDRESS_DIRECTORY,key,name,plz,s(&DATA,"read_on")])?;
    ensure!(
        inserted == 1,
        "missing reviewed municipal address for {key}"
    );
    let id = db.last_insert_rowid();
    db.prepare_cached(
        "INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
        VALUES(?,?,?,?,?,?)",
    )?
    .execute(params![
        id,
        name,
        key,
        name,
        json!(["competent_body_by_law"]).to_string(),
        s(&DATA, "read_on")
    ])?;
    Ok(id)
}

// A direct page can already have supplied the card of the joint Sozialamt
// for one member town. Reuse that public identity only for the same body.
fn check_social_areas(db: &Connection, rule: &Value) -> Result<()> {
    let office = &rule["office"];
    if office["published_administration"] == true {
        // The published town hall may have a more precise street than the
        // directory. It establishes a general address only. Check membership
        // even on reuse, as the previous service may vary by municipality.
        let body = s(office, "body");
        let contact = &office["contact_source"];
        let areas = rule["areas"].as_array().cloned().unwrap_or_default();
        let mut belongs = db.prepare_cached(
            "SELECT 1 FROM gemeinde g JOIN administration a ON a.key=substr(g.ars,1,9)
             WHERE g.ags=? AND a.key=? AND a.name=? AND a.plz=? AND a.city=? AND a.observed_on=?",
        )?;
        ensure!(
            body.len() == 9
                && body.as_bytes()[5] == b'5'
                && rule["delegated_scope"] == true
                && !s(rule, "requires_service").is_empty()
                && !areas.is_empty()
                && !s(office, "street").is_empty()
                && s(contact, "url").starts_with("https://")
                && s(contact, "sha256").len() == 64
                && office.get("pvog_oe").is_none(),
            "unverified administration {body}"
        );
        for area in areas {
            ensure!(
                belongs.exists([
                    area.as_str().unwrap_or_default(),
                    body,
                    s(office, "name"),
                    s(office, "plz"),
                    s(office, "city"),
                    s(&DATA, "read_on"),
                ])?,
                "wrong administration {body} for {area}"
            );
        }
        return Ok(());
    }
    let Some(anchor) = office["social_office_page"].as_str() else {
        return Ok(());
    };
    let key = s(office, "body");
    let mut member = db
        .prepare_cached("SELECT 1 FROM gemeinde WHERE ags=?1 AND (ags=?2 OR substr(ars,1,9)=?2)")?;
    ensure!(
        member.exists([anchor, key])?,
        "wrong administration for {anchor}"
    );
    for area in rule["areas"].as_array().unwrap() {
        ensure!(
            member.exists([area.as_str().unwrap(), key])?,
            "unrelated municipality for {anchor}"
        );
    }
    Ok(())
}

fn social_office(db: &Connection, rule: &Value) -> Result<i64> {
    check_social_areas(db, rule)?;
    let a = &rule["office"];
    let src = &a["contact_source"];
    let anchor = s(a, "social_office_page");
    let body = s(a, "body");
    let name = s(a, "name");
    let plz = s(a, "plz");
    ensure!(
        a["kind"] == "sozialamt" && s(src, "sha256").len() == 64,
        "unverified office for {anchor}"
    );
    let ids = db.prepare_cached(
        "SELECT a.id FROM competence c JOIN authority a ON a.id=c.authority_id
         LEFT JOIN authority_body b ON b.authority_id=a.id
         WHERE c.level='gemeinde' AND c.rank=0 AND c.area=?1 AND c.source_ref='sozialamt:'||?1
           AND c.kind='sozialamt' AND c.derivation='social_office_page' AND c.source='override'
           AND a.kind=c.kind AND a.source='override' AND a.valid_to IS NULL AND b.authority_id IS NULL
           AND a.source_url=?2 AND a.name=?3 AND a.street=?4 AND a.plz=?5 AND a.city=?6"
    )?.query_map([anchor,s(src,"url"),name,s(a,"street"),plz,s(a,"city")], |r|r.get::<_,i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let [id] = ids.as_slice() else {
        anyhow::bail!("missing or changed municipal card for {anchor}")
    };
    let added = db.execute(
        "INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
         SELECT ?1,name,key,?2,?3,?4 FROM administration
         WHERE key=?5 AND plz=?6 AND observed_on=?4 AND substr(?2,1,length(name)+3)=name||' - '",
        params![
            id,
            name,
            json!(["published_department"]).to_string(),
            s(&DATA, "read_on"),
            body,
            plz
        ],
    )?;
    ensure!(added == 1, "missing administration for {name}");
    db.execute(
        "INSERT INTO authority_body_source(authority_id,url,observed_at,sha256) VALUES(?,?,?,?)",
        params![id, s(src, "url"), s(src, "observed_at"), s(src, "sha256")],
    )?;
    Ok(*id)
}

fn target(db: &Connection, rule: &Value, retained: Option<i64>) -> Result<i64> {
    let a = &rule["office"];
    if a["published_administration"] == true {
        check_social_areas(db, rule)?;
        ensure!(retained.is_none(), "cannot replace a retained office with a town hall");
    }
    if a["municipal_address"] == true {
        ensure!(
            retained.is_none(),
            "a municipal address cannot stand in for a retained department"
        );
        return municipal_contact(db, rule);
    }
    let source = &rule["source"];
    let name = s(a, "name");
    let date = s(&DATA, "read_on");
    let key = s(a, "body");
    let id = if a["social_office_page"].is_string() {
        ensure!(
            retained.is_none(),
            "cannot replace a retained office with a different service"
        );
        social_office(db, rule)?
    } else if let Some(id) = matching_department(db, a)? {
        id
    } else if let Some(oe) = a["pvog_oe"].as_str() {
        let original = a["name_in_register"].as_str();
        let ids = db
            .prepare_cached(
                "SELECT a.id FROM authority a
                JOIN authority_external_id x ON a.id=x.authority_id
                LEFT JOIN authority_body b ON a.id=b.authority_id
                WHERE x.scheme='pvog_oe' AND x.value=? AND a.name=? AND a.plz=?
                  AND coalesce(b.body_key,'')=? AND a.valid_to IS NULL
                  AND (?5 IS NULL OR a.id=?5) AND a.source=?6
                  AND (?7 IS NULL OR a.kind=?7)",
            )?
            .query_map(
                params![
                    oe,
                    original.unwrap_or(name),
                    s(a, "plz"),
                    if original.is_some() { "" } else { key },
                    retained,
                    a["register_source"].as_str().unwrap_or("pvog"),
                    a["registered_kind"].as_str()
                ],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        let [id] = ids.as_slice() else {
            anyhow::bail!("review lost the unique card for {oe}")
        };
        reconcile_contact(db, *id, a)?;
        if let Some(raw) = original {
            let added = db.execute(
                "INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
                 SELECT ?,name,key,?,?,? FROM administration
                 WHERE key=? AND plz=? AND ?=name||' - '||?",
                params![id,raw,json!([METHOD]).to_string(),date,key,s(a,"plz"),name,raw])?;
            ensure!(added == 1, "unexpected administration for {oe}");
            db.execute(
                "UPDATE authority SET name=?,name_norm=? WHERE id=?",
                params![name, normalize(name), id],
            )?;
        }
        *id
    } else {
        db.execute("INSERT INTO authority(kind,name,name_norm,street,plz,city,phone,fax,email,postal_address,source,source_url,fetched_at)
                    VALUES(?,?,?,?,?,?,?,?,?,?,'override',?,?)",
            params![s(a,"kind"),name,normalize(name),s(a,"street"),s(a,"plz"),s(a,"city"),a["phone"].as_str(),
                a["fax"].as_str(),a["email"].as_str(),a["postal_address"].as_str(),s(source,"url"),date])?;
        let id = db.last_insert_rowid();
        let evidence = if a["published_administration"] == true {
            json!(["published_administration"])
        } else {
            json!([METHOD])
        };
        let added = db.execute("INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
            SELECT ?,name,key,?,?,? FROM administration WHERE key=? AND plz=?",
            params![id,name,evidence.to_string(),date,key,a["body_plz"].as_str().unwrap_or_else(||s(a,"plz"))])?;
        ensure!(added == 1, "missing administration for {name}");
        if let Some(number) = rule["requires_ba_provider"].as_str() {
            ensure!(
                rule["kinds"] == json!(["jobcenter"])
                    && a["kind"] == "jobcenter"
                    && s(source, "sha256").len() == 64,
                "unverified Jobcenter branch"
            );
            let linked = db.execute(
                "INSERT INTO authority_external_id(authority_id,scheme,value)
                 SELECT ?1,'ba_traeger',p.number FROM ba_single_district d
                 JOIN ba_provider p ON p.number=d.number WHERE d.kreis_ags=?2 AND d.number=?3",
                params![id, key, number],
            )?;
            ensure!(linked == 1, "missing provider for {name}");
            db.execute(
                "UPDATE authority SET legal_form=(SELECT legal_form FROM ba_provider WHERE number=?1) WHERE id=?2",
                params![number, id],
            )?;
        }
        id
    };
    if rule["intake_for"].is_string() {
        db.execute("INSERT INTO authority_external_id(authority_id,scheme,value) VALUES(?,'former_pvog_oe',?)",
            params![id,s(rule,"withdrawn")])?;
    }
    record_contact(db, id, a, source)?;
    Ok(id)
}

pub(super) fn record_contact(db: &Connection, id: i64, a: &Value, source: &Value) -> Result<()> {
    let mut fields = [
        "street",
        "plz",
        "city",
        "postal_address",
        "phone",
        "fax",
        "email",
    ]
    .into_iter()
    .filter(|f| a[*f].is_string() && (!a["pvog_oe"].is_string() || *f != "plz"))
    .collect::<Vec<_>>();
    if a["withhold_postal_address"] == true {
        fields.push("postal_address");
    }
    if let Some(sites) = a["service_locations"].as_array() {
        ensure!(
            sites.len() > 1
                && sites.iter().all(|site| ["street", "plz", "city"]
                    .iter()
                    .all(|key| !s(site, key).is_empty())),
            "incomplete service locations for {id}"
        );
        fields.push("service_locations");
    }
    // A verified service desk can be the only addition. An empty field list
    // deliberately makes no claim about the authority's general contact.
    if !fields.is_empty() || a["service_contacts"].as_object().is_some_and(|c| !c.is_empty()) {
        let contact = a.get("contact_source").unwrap_or(source);
        db.execute(
            "INSERT INTO office_contact_source(authority_id,url,observed_at,sha256,fields,service_locations)
                    VALUES(?,?,?,?,?,?)",
            params![
                id,
                s(contact, "url"),
                s(contact, "observed_at"),
                contact["sha256"].as_str(),
                json!(fields).to_string(),
                a.get("service_locations").map(Value::to_string)
            ],
        )?;
    }
    Ok(())
}

// An exact predecessor is required. Never overwrite new departments, a
// conditional benefit, a supervisory assignment, or a decision of another body.
fn predecessors(
    db: &Connection,
    area: &str,
    kind: &str,
    rule: &Value,
) -> Result<Option<(i64, Vec<i64>)>> {
    let rows = db.prepare_cached(
        "SELECT a.id, CASE WHEN c.source='pvog' THEN x.value WHEN c.source='destatis' THEN c.source_ref END,
                c.conditions, c.source_ref
         FROM competence c JOIN authority a ON a.id=c.authority_id
         LEFT JOIN authority_external_id x INDEXED BY idx_ext_auth ON x.authority_id=a.id AND x.scheme='pvog_oe'
         WHERE c.level='gemeinde' AND c.rank=0 AND c.area=? AND c.kind=? AND a.valid_to IS NULL")?
        .query_map([area,kind], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected = rule["replaces"].as_array().unwrap();
    let mut additional: BTreeSet<_> = rule["also_remove"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut keep = None;
    let mut alongside: BTreeSet<_> = rule["also_retain"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut decider = rule["intake_for"].as_str();
    let mut duplicates = Vec::new();
    for (id, key, conditions, reference) in rows {
        if conditions.is_some() {
            return Ok(None);
        }
        let key = key.unwrap_or_default();
        if let Some(service) = rule["requires_housing_service"].as_str()
            && (kind != "wohngeldstelle"
                || key.is_empty()
                || reference.as_deref() != Some(&format!("pvog-wohngeld:{service}:{key}")))
        {
            return Ok(None);
        }
        if !key.is_empty() && expected.iter().any(|v| v == &key) {
            if keep.replace(id).is_some() {
                return Ok(None);
            }
        } else if decider == Some(&key) {
            decider = None;
        } else if additional.remove(key.as_str()) {
            duplicates.push(id);
        } else if alongside.remove(key.as_str()) {
            continue;
        } else if rule["branch"] != true {
            return Ok(None);
        }
    }
    if !additional.is_empty() || !alongside.is_empty() || decider.is_some() {
        return Ok(None);
    }
    if let (Some(id), Some(service)) = (keep, rule["requires_service"].as_str()) {
        let mut check = db.prepare_cached(
            "SELECT count(*)=1 FROM competence c JOIN gemeinde g ON c.area=g.ags
             WHERE c.level='gemeinde' AND c.rank=0 AND c.area=? AND c.kind=?
               AND c.authority_id=? AND c.source='pvog' AND c.source_ref=?||'@'||g.ars",
        )?;
        let removed = duplicates
            .iter()
            .copied()
            .filter(|_| rule["delegated_scope"] == true || rule["same_service_sites"] == true);
        for office in std::iter::once(id).chain(removed) {
            let matches = check.query_row(params![area, kind, office, service], |r| {
                r.get::<_, bool>(0)
            })?;
            if !matches {
                return Ok(None);
            }
        }
    }
    if let (Some(id), Some(number)) = (keep, rule["requires_ba_provider"].as_str()) {
        // A branch can only refine the very same local service and provider.
        // The separate SGB II assignment keeps the public provider identity.
        let body = s(&rule["office"], "body");
        let service = s(rule, "requires_service");
        let matching = db.prepare_cached(
            "SELECT 1 FROM gemeinde g
             JOIN ba_single_district d ON d.kreis_ags=g.kreis_ags
             JOIN ba_provider p ON p.number=d.number
             JOIN authority a ON a.id=?1 AND a.legal_form=p.legal_form
             JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='ba_traeger' AND e.value=p.number
             JOIN competence c ON c.area=g.ags AND c.level='gemeinde' AND c.rank=0
                AND c.authority_id=a.id AND c.kind='sgb2_traeger' AND c.conditions IS NULL
                AND c.source='pvog' AND c.source_ref=?2||'@'||g.ars
             WHERE g.ags=?3 AND p.number=?4 AND (?5='sgb2_traeger' OR g.kreis_ags=?6)
               AND (SELECT count(*) FROM authority_external_id x
                    WHERE x.authority_id=a.id AND x.scheme='ba_traeger')=1
               AND (SELECT count(*) FROM competence q WHERE q.kind='sgb2_traeger'
                    AND q.rank=0 AND q.level='gemeinde' AND q.area=g.ags)=1",
        )?.exists(params![id, service, area, number, kind, body])?;
        if !matching || service.is_empty() || !matches!(kind, "jobcenter" | "sgb2_traeger") {
            return Ok(None);
        }
    }
    Ok(keep.map(|id| (id, duplicates)))
}

// A multi-purpose department may have a name that the general benefit
// filter normally excludes. Only accept the reviewed office and exact
// local service, with no competing, conditional or non-local answer.
fn reviewed_base(db: &Connection, rule: &Value, area: &str, kind: &str) -> Result<bool> {
    let Some(service) = rule["requires_asyl_service"].as_str() else {
        return Ok(false);
    };
    if !matches!(kind, "asylblg_grund" | "asylblg_analog") {
        return Ok(false);
    }
    // Enumerate the scopes first so all three fields of idx_comp_area are
    // usable. A correlated OR here scanned every AsylbLG row for every town.
    Ok(db.prepare_cached(
        "WITH scopes(level,area) AS MATERIALIZED (
            SELECT 'gemeinde',?1
            UNION ALL SELECT 'kreis',kreis_ags FROM gemeinde WHERE ags=?1
            UNION ALL SELECT 'land',substr(?1,1,2)
            UNION ALL SELECT 'plz',plz FROM gemeinde_plz WHERE ags=?1
         )
         SELECT count(*)=1 AND max(coalesce(c.level='gemeinde' AND c.conditions IS NULL
          AND c.source='pvog' AND x.value=?2 AND c.source_ref=?3||'@'||(SELECT ars FROM gemeinde WHERE ags=?1)
          AND c.observed_on IN ('2026-06-10','2026-12-23'),0))
         FROM scopes s CROSS JOIN competence c ON c.kind='asylblg_behoerde' AND c.rank=0
          AND c.level=s.level AND c.area=s.area
         JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
         LEFT JOIN authority_external_id x INDEXED BY idx_ext_auth ON x.authority_id=a.id AND x.scheme='pvog_oe'")?.query_row(
        params![area, s(&rule["office"], "pvog_oe"), service],
        |r| r.get(0),
    )?)
}

pub(super) fn apply(
    db: &Connection,
    sources: &Value,
    withdrawn: &BTreeSet<String>,
    stamp: &str,
) -> Result<()> {
    if sources["pvog"] != "2026-06-10"
        || sources["pvog-contacts"] != DATA["read_on"]
        || sources["destatis-addresses"] != DATA["read_on"]
    {
        return Ok(());
    }
    let mut previous = BTreeSet::new();
    let mut gaps = BTreeMap::<&str, BTreeSet<String>>::new();
    let mut shared = BTreeMap::new();
    let entries = DATA["reviews"].as_object().unwrap();
    // Validate the branches against the original provider assignment before
    // annotating the provider itself, independent of JSON key order.
    let provider = |r: &Value| r["kinds"][0] == "sgb2_traeger";
    for (key, rule) in entries
        .iter()
        .filter(|(_, rule)| !provider(rule))
        .chain(entries.iter().filter(|(_, rule)| provider(rule)))
    {
        if (rule["requires_relations"] == true && sources["pvog-relations"] != DATA["read_on"])
            || rule["withdrawn"]
                .as_str()
                .is_some_and(|oe| !withdrawn.contains(oe))
            || rule["office"]["pvog_oe"]
                .as_str()
                .is_some_and(|oe| withdrawn.contains(oe))
            || (rule["requires_ba_provider"].is_string() && sources["ba"] != "2026-12-21")
            || (rule["kinds"][0] == "wohngeldstelle" && sources["pvog-wohngeld"] != "2026-12-02")
        {
            continue;
        }
        let shared_key = rule["share_office_with"].as_str().unwrap_or(key);
        if shared_key != key {
            check_social_areas(db, rule)?;
        }
        ensure!(
            DATA["reviews"][shared_key]["office"] == rule["office"],
            "different departments in {key}"
        );
        let mut current = None;
        let url = s(&rule["source"], "url");
        for area in rule["areas"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
        {
            for kind in rule["kinds"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
            {
                if rule["when_uncovered"] == true {
                    if sources["pvog-relations"] != DATA["read_on"]
                        || (!rule["withdrawn"]
                            .as_str()
                            .is_some_and(|oe| withdrawn.contains(oe))
                            && !reviewed_base(db, rule, area, kind)?)
                    {
                        continue;
                    }
                    let remaining = match gaps.entry(kind) {
                        std::collections::btree_map::Entry::Vacant(e) => {
                            e.insert(super::geo::uncovered(db, kind)?)
                        }
                        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    };
                    if !remaining.remove(area) {
                        continue;
                    }
                    let id = match current {
                        Some(id) => id,
                        None => *current.insert(match shared.get(shared_key) {
                            Some(id) => *id,
                            None => target(db, rule, None)?,
                        }),
                    };
                    db.execute(
                        "INSERT INTO competence(authority_id,kind,level,area,rank,source,
                            source_ref,source_url,derivation,observed_on,review_due,legal_basis)
                        VALUES(?,?,'gemeinde',?,0,'override',?,?,?,?,?,?)",
                        params![
                            id,
                            kind,
                            area,
                            format!("service:{key}"),
                            url,
                            METHOD,
                            s(&DATA, "read_on"),
                            s(&DATA, "review_due"),
                            super::benefits::reviewed_basis(db, kind, area)?
                        ],
                    )?;
                    continue;
                }
                let Some((old, duplicates)) = predecessors(db, area, kind, rule)? else {
                    continue;
                };
                let retained = (rule["retain_primary"] == true).then_some(old);
                let id = match current {
                    Some(id) => id,
                    None => *current.insert(match shared.get(shared_key) {
                        Some(id) => *id,
                        None => target(db, rule, retained)?,
                    }),
                };
                ensure!(
                    retained.is_none_or(|prior| prior == id),
                    "changed primary in {key}"
                );
                for other in duplicates {
                    let removed = db
                        .prepare_cached(
                            "DELETE FROM competence
                        WHERE authority_id=? AND level='gemeinde' AND area=? AND kind=?
                          AND rank=0 AND source='pvog' AND conditions IS NULL",
                        )?
                        .execute(params![other, area, kind])?;
                    ensure!(removed == 1, "unexpected listing for {area}/{kind}");
                    previous.insert(other);
                }
                let count = db.prepare_cached("UPDATE competence SET authority_id=?,source='override',source_ref=?,
                    source_url=?,observed_on=?,derivation=?,review_due=?
                    WHERE authority_id=? AND level='gemeinde' AND area=? AND kind=? AND rank=0 AND conditions IS NULL")?
                    .execute(params![id,format!("service:{key}"),url,s(&DATA,"read_on"),METHOD,s(&DATA,"review_due"),old,area,kind])?;
                ensure!(count == 1, "service review mismatch for {area}/{kind}");
                previous.insert(old);
                let access = &rule["local_access"];
                if access["area"] == area {
                    db.execute(
                        "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
                                VALUES('gemeinde',?,?,'info',?,?)",
                        params![area, kind, s(access, "note"), s(&access["source"], "url")],
                    )?;
                }
            }
        }
        if let Some(id) = current {
            shared.insert(shared_key, id);
        }
        if let Some(id) = current
            && rule["show_scope"] == true
        {
            db.execute(
                "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
                        SELECT 'authority',?,value,'info',?,? FROM json_each(?)",
                params![
                    id.to_string(),
                    s(rule, "scope"),
                    url,
                    rule["kinds"].to_string()
                ],
            )?;
        }
    }
    let ids = previous.into_iter().collect::<Vec<_>>();
    pvog::retire_unused(db, &ids, stamp)?;
    for id in ids {
        db.prepare_cached("UPDATE authority SET valid_to=?1 WHERE id=?2 AND source='destatis'
            AND NOT EXISTS (SELECT 1 FROM competence WHERE authority_id=?2)
            AND NOT EXISTS (SELECT 1 FROM authority_edge WHERE from_authority=?2 OR to_authority=?2)")?
            .execute(params![stamp,id])?;
    }
    Ok(())
}

fn review_for(row: &Value) -> Option<&'static Value> {
    let key = s(row, "source_ref").strip_prefix("service:")?;
    let rule = DATA["reviews"].get(key)?;
    if row["source"] != "override"
        || row["observed_on"] != DATA["read_on"]
        || row["source_url"] != rule["source"]["url"]
        || row["office_name"] != rule["office"]["name"]
        || !rule["areas"].as_array()?.contains(&row["area"])
        || !rule["kinds"].as_array()?.contains(&row["kind"])
    {
        return None;
    }
    Some(rule)
}

/// Match a reviewed intake desk to the original two-office role model.
/// The former register number is never advertised as a live PVOG card.
pub(crate) fn former_intake(row: &Value) -> Option<&'static str> {
    let rule = review_for(row)?;
    rule["intake_for"].as_str()?;
    rule["withdrawn"].as_str()
}

// A retained, currently registered decision desk may have lost a duplicate
// in this municipality. Only the exact remaining intake set was reviewed.
pub(crate) fn retained_housing(
    row: &Value,
) -> Option<(&'static str, &'static [Value], &'static str)> {
    let rule = review_for(row)?;
    let office = &rule["office"];
    let oe = office["pvog_oe"].as_str()?;
    let service = rule["requires_housing_service"].as_str()?;
    let intake = rule["also_retain"].as_array()?;
    (row["kind"] == "wohngeldstelle"
        && row["derivation"] == METHOD
        && row["body_key"].is_string()
        && row["body_key"] == office["body"]
        && row["current_pvog_oe"] == oe
        && rule["retain_primary"] == true
        && rule["replaces"] == json!([oe])
        && !intake.is_empty())
    .then_some((oe, intake, service))
}

pub(crate) fn proof(row: &Value) -> Option<Value> {
    if s(row, "source_ref").starts_with("reception:") {
        return super::service_reviews::reception_proof(row);
    }
    let rule = review_for(row)?;
    let mut review = json!({"area":row["area"],"scope":rule["scope"],"source":rule["source"],
        "supporting_sources":rule["supporting_sources"],
        "reviewed_register_entries":rule["replaces"].as_array()?.iter().chain(rule["also_remove"].as_array().into_iter().flatten()).collect::<Vec<_>>()});
    if rule["office"]["municipal_address"] == true {
        review["resolution_level"] = json!("administration");
        review["authority_directory"] = json!(super::competent_bodies::ADDRESS_DIRECTORY);
    }
    if rule["office"]["published_administration"] == true {
        review["resolution_level"] = json!("administration");
        review["address_source"] = rule["office"]["contact_source"].clone();
    }
    if rule["delegated_scope"] == true {
        review["delegated_scope"] = json!(true);
        if let Some(note) = rule["source_note"].as_str() {
            review["source_note"] = json!(note);
        }
        // A retained district function is evidence about the exception,
        // never the normal filing address of the delegated service.
        if let Some(contact) = rule.get("exception_contact") {
            review["exception_contact"] = contact.clone();
        }
    }
    if let Some(contact) = rule.get("service_contact") {
        review["service_contact"] = contact.clone();
        review["service_contact"]["kind"] = row["kind"].clone();
    }
    if let Some(others) = rule.get("also_retain") {
        review["additional_retained_entries"] = others.clone();
    }
    Some(review)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde VALUES ('09123001','091230001001','09123','Ort','Ort','ort',NULL,100);
            INSERT INTO gemeinde_plz VALUES ('09123001','91234');
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at,street,phone,lat,lon) VALUES
                (1,'asylblg_behoerde','Amt','amt','pvog','2026-06-10','Alt 1','111',49,11),
                (2,'asylblg_behoerde','Kreis','kreis','pvog','2026-06-10',NULL,NULL,NULL,NULL),
                (3,'asylblg_behoerde','Land','land','pvog','2026-06-10',NULL,NULL,NULL,NULL);
            INSERT INTO authority_external_id VALUES
                (1,'pvog_oe','A'),(2,'pvog_oe','B'),(3,'pvog_oe','C');
            INSERT INTO competence(authority_id,kind,level,area,source,source_ref,observed_on)
                VALUES(1,'asylblg_behoerde','gemeinde','09123001','pvog','local@091230001001','2026-06-10');").unwrap();
        db
    }

    #[test]
    fn a_reviewed_social_office_is_shared_only_with_its_own_municipalities() {
        let db = setup();
        db.execute_batch("INSERT INTO administration VALUES
            ('091230001','Verwaltung Ort','Rathaus 1','91234','Ort',NULL,'2026-12-23');
            INSERT INTO authority(id,kind,name,name_norm,source,source_url,fetched_at,street,plz,city)
            VALUES(4,'sozialamt','Verwaltung Ort - Amt','amt','override','https://example.org/amt',
                    '2026-12-21','Rathaus 1','91234','Ort');
            INSERT INTO competence(authority_id,kind,level,area,source,source_ref,derivation,observed_on)
            VALUES(4,'sozialamt','gemeinde','09123001','override','sozialamt:09123001',
                    'social_office_page','2026-12-21');").unwrap();
        let rule = json!({"areas":["09123001"],"kinds":["asylblg_behoerde","asylblg_grund","asylblg_analog"],
            "office":{"social_office_page":"09123001","body":"091230001","kind":"sozialamt",
                "name":"Verwaltung Ort - Amt","plz":"91234","street":"Rathaus 1","city":"Ort",
                "contact_source":{"url":"https://example.org/amt","observed_at":"2026-12-23T12:00:00Z",
                                  "sha256":"a".repeat(64)}},
            "source":{"url":"https://example.org/delegation"}});
        let mut other = rule.clone();
        other["areas"] = json!(["09123002"]);
        assert!(target(&db, &other, None).is_err());
        let mut moved = rule.clone();
        moved["office"]["street"] = json!("Rathaus 9");
        assert!(target(&db, &moved, None).is_err());
        assert_eq!(target(&db, &rule, None).unwrap(), 4);
        assert!(
            db.prepare(
                "SELECT 1 FROM authority_body WHERE authority_id=4 AND body_key='091230001'"
            )
            .unwrap()
            .exists([])
            .unwrap()
        );
    }

    #[test]
    fn a_jobcenter_branch_needs_the_same_single_ba_provider_and_paired_service() {
        let db = setup();
        db.execute_batch(
            "UPDATE authority SET kind='jobcenter',legal_form='zkT' WHERE id=1;
            UPDATE competence SET kind='jobcenter';
            INSERT INTO authority_external_id VALUES(1,'ba_traeger','12345');
            INSERT INTO ba_provider VALUES('12345','Provider','zkT','2026-12-21','https://example.org/');
            INSERT INTO ba_single_district VALUES('09123','12345');",
        )
        .unwrap();
        let rule = json!({"office":{"kind":"jobcenter","body":"09123"},
            "replaces":["A"],"requires_service":"local","requires_ba_provider":"12345"});
        let check = || predecessors(&db, "09123001", "jobcenter", &rule).unwrap();
        assert_eq!(check(), None);
        db.execute_batch(
            "INSERT INTO competence(authority_id,kind,level,area,source,source_ref,observed_on)
             VALUES(1,'sgb2_traeger','gemeinde','09123001','pvog','local@091230001001','2026-06-10');",
        )
        .unwrap();
        assert_eq!(check(), Some((1, vec![])));
        db.execute_batch("UPDATE competence SET source_ref='different' WHERE kind='sgb2_traeger'").unwrap();
        assert_eq!(check(), None);
        db.execute_batch(
            "UPDATE competence SET source_ref='local@091230001001' WHERE kind='sgb2_traeger';
             UPDATE ba_single_district SET number='12346';",
        )
        .unwrap();
        assert_eq!(check(), None);
        db.execute_batch(
            "UPDATE ba_single_district SET number='12345';
             INSERT INTO authority_external_id VALUES(1,'ba_traeger','12346');",
        )
        .unwrap();
        assert_eq!(check(), None);
    }

    #[test]
    fn an_unconfirmed_postal_address_cannot_be_hidden_after_a_change() {
        let db = setup();
        db.execute_batch("UPDATE authority SET postal_address='New box' WHERE id=1").unwrap();
        let rule = json!({"withhold_postal_address":true,
            "previous_contact":{"postal_address":"Old box"},
            "contact_source":{"url":"https://example.org","sha256":"a".repeat(64)}});
        assert!(reconcile_contact(&db, 1, &rule).is_err());
        db.execute_batch("UPDATE authority SET postal_address='Old box' WHERE id=1").unwrap();
        reconcile_contact(&db, 1, &rule).unwrap();
        assert!(db.prepare("SELECT 1 FROM authority WHERE id=1 AND postal_address IS NULL AND street='Alt 1'")
            .unwrap().exists([]).unwrap());
    }

    #[test]
    fn a_reused_register_id_requires_the_reviewed_office_type() {
        let db = setup();
        db.execute_batch(
            "UPDATE authority SET name='Amt',plz='91234' WHERE id IN (1,2);
             UPDATE authority SET kind='sonstige' WHERE id=2;
             UPDATE authority_external_id SET value='A' WHERE authority_id=2;",
        )
        .unwrap();
        let mut rule = json!({"office":{"name":"Amt","pvog_oe":"A","body":"","plz":"91234"}});
        assert!(target(&db, &rule, None).is_err());
        rule["office"]["registered_kind"] = json!("sonstige");
        assert_eq!(target(&db, &rule, None).unwrap(), 2);
        assert!(target(&db, &rule, Some(1)).is_err());
        rule["office"]["registered_kind"] = json!("sozialamt");
        assert!(target(&db, &rule, None).is_err());
    }

    #[test]
    fn a_published_general_contact_requires_a_matching_body_and_reviewed_member() {
        let db = setup();
        db.execute_batch(
            "INSERT INTO administration VALUES
            ('091235123','VG Test','Markt 2','91234','Ort','info@example.org','2026-12-23');
            INSERT INTO gemeinde VALUES ('09123002','091235123002','09123','B','B','b',NULL,100);",
        )
        .unwrap();
        let mut rule = json!({"areas":["09123002"],"kinds":["sozialamt"],
            "office":{"published_administration":true,"body":"091235123","plz":"91234",
            "name":"VG Test","kind":"sozialamt","street":"Markt 2-4","city":"Ort",
            "contact_source":{"url":"https://example.org/kontakt","observed_at":"2026-12-23T09:00:00Z",
            "sha256":"a".repeat(64)}},
            "source":{"url":"https://example.org/kontakt"},
            "requires_service":"local","delegated_scope":true});
        rule["areas"] = json!(["09123001"]);
        assert!(target(&db, &rule, None).is_err());
        rule["areas"] = json!(["09123002"]);
        rule["office"]["name"] = json!("VG Test - Sozialamt");
        assert!(target(&db, &rule, None).is_err());
        rule["office"]["name"] = json!("VG Test");
        assert!(target(&db, &rule, None).is_ok());
        rule["areas"] = json!(["09123002","09123001"]);
        assert!(check_social_areas(&db, &rule).is_err());
    }

    #[test]
    fn a_site_review_cannot_discard_a_listing_for_a_different_service() {
        let db = setup();
        let rule = json!({"replaces":["A"],"also_remove":["B"],
            "requires_service":"local","same_service_sites":true});
        db.execute_batch(
            "INSERT INTO competence(authority_id,kind,level,area,source,source_ref)
            VALUES(2,'asylblg_behoerde','gemeinde','09123001','pvog','other@091230001001');",
        )
        .unwrap();
        assert_eq!(predecessors(&db, "09123001", "asylblg_behoerde", &rule).unwrap(), None);
    }

    #[test]
    fn a_delegated_joint_administration_requires_all_and_only_its_members() {
        let db = setup();
        db.execute_batch(
            "INSERT INTO administration VALUES
            ('091235123','VG Test','Markt 2','91234','Ort','info@example.org','2026-12-23');
            INSERT INTO gemeinde VALUES
            ('09123002','091235123002','09123','B','B','b',NULL,100),
            ('09123003','091235123003','09123','C','C','c',NULL,100);",
        )
        .unwrap();
        let mut rule = json!({"areas":["09123002","09123003"],
            "kinds":["asylblg_behoerde","asylblg_grund","asylblg_analog"],
            "office":{"municipal_address":true,"body":"091235123","plz":"91234","name":"VG Test","kind":"asylblg_behoerde"},
            "requires_service":"local", "delegated_scope":true});
        let id = target(&db, &rule, None).unwrap();
        assert!(
            db.prepare(
                "SELECT 1 FROM authority_body WHERE authority_id=? AND body_key='091235123'"
            )
            .unwrap()
            .exists([id])
            .unwrap()
        );
        for areas in [
            json!([]),
            json!(["09123002"]),
            json!(["09123001", "09123003"]),
            json!(["09123003", "09123003"]),
            json!(["09123001", "09123002", "09123003"]),
        ] {
            rule["areas"] = areas;
            assert!(target(&db, &rule, None).is_err());
        }
        rule["areas"] = json!(["09123002", "09123003"]);
        rule["delegated_scope"] = json!(false);
        assert!(target(&db, &rule, None).is_err());
        rule["delegated_scope"] = json!(true);
        rule["requires_service"] = Value::Null;
        assert!(target(&db, &rule, None).is_err());
    }

    #[test]
    fn a_municipal_fallback_preserves_the_directory_source_and_cannot_cross_a_town_boundary() {
        let db = setup();
        db.execute_batch(
            "INSERT INTO administration VALUES
            ('09123001','Stadt Ort','Rathaus 1','91234','Ort','info@example.org','2026-12-23')",
        )
        .unwrap();
        let mut rule = json!({"areas":["09123001"],"kinds":["asylblg_behoerde","asylblg_grund","asylblg_analog"],
            "office":{"municipal_address":true,"body":"09123001","plz":"91234","name":"Stadt Ort","kind":"asylblg_behoerde"},
            "source":{"url":"https://example.org/law"}});
        let id = target(&db, &rule, None).unwrap();
        assert!(db.prepare("SELECT 1 FROM authority a JOIN authority_body b ON b.authority_id=a.id
            WHERE a.id=? AND a.name='Stadt Ort' AND a.street='Rathaus 1' AND a.email='info@example.org'
              AND a.source='destatis' AND a.source_url LIKE 'https://www.destatis.de/%'
              AND b.body_key='09123001' AND json_extract(b.evidence,'$[0]')='competent_body_by_law'")
            .unwrap().exists([id]).unwrap());
        rule["areas"] = json!(["09123002"]);
        assert!(target(&db, &rule, None).is_err());
        rule["areas"] = json!(["09123001"]);
        rule["office"]["name"] = json!("Fachamt");
        assert!(target(&db, &rule, None).is_err());
        rule["office"]["name"] = json!("Stadt Ort");
        rule["kinds"] = json!([
            "sozialamt",
            "sgb12_kap3_ortlich",
            "sgb12_kap4",
            "sgb12_kap5_9_ortlich"
        ]);
        assert!(target(&db, &rule, None).is_err());
        rule["office"]["kind"] = json!("sozialamt");
        let social = target(&db, &rule, None).unwrap();
        assert!(
            db.prepare(
                "SELECT 1 FROM authority WHERE id=? AND kind='sozialamt' AND source='destatis'"
            )
            .unwrap()
            .exists([social])
            .unwrap()
        );
        rule["kinds"] = json!(["sozialamt", "jobcenter"]);
        assert!(target(&db, &rule, None).is_err());
        rule["kinds"] = json!([
            "sozialamt",
            "sgb12_kap3_ortlich",
            "sgb12_kap4",
            "sgb12_kap5_9_ortlich"
        ]);
        rule["office"]["email"] = json!("office@example.org");
        assert!(target(&db, &rule, None).is_err());
        rule["office"].as_object_mut().unwrap().remove("email");
        rule["office"]["kind"] = json!("wohngeldstelle");
        rule["kinds"] = json!(["wohngeldstelle"]);
        assert!(target(&db, &rule, None).is_err());
        rule["requires_housing_service"] = json!("L100040.LB.123");
        assert!(target(&db, &rule, Some(99)).is_err());
        let housing = target(&db, &rule, None).unwrap();
        assert!(
            db.prepare(
                "SELECT 1 FROM authority WHERE id=? AND kind='wohngeldstelle'
            AND name='Stadt Ort' AND street='Rathaus 1' AND source='destatis'"
            )
            .unwrap()
            .exists([housing])
            .unwrap()
        );
        rule["kinds"] = json!(["wohngeldstelle", "sozialamt"]);
        assert!(target(&db, &rule, None).is_err());
    }

    #[test]
    fn a_stale_contact_blocks_the_whole_revision_and_moving_clears_the_pin() {
        let db = setup();
        let mut office = json!({"street":"Neu 2","phone":"222","email":"a@example.org",
            "previous_contact":{"street":"Alt 1","phone":"000","email":null}});
        let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert!(reconcile_contact(&db, 1, &office).is_err());
        assert_eq!(
            count(
                "SELECT count(*) FROM authority WHERE id=1 AND street='Alt 1'
             AND lat=49 AND lon=11 AND phone='111' AND email IS NULL"
            ),
            1
        );
        assert!(reconcile_contact(&db, 1, &json!({"phone":"222"})).is_err());
        office["previous_contact"]["phone"] = json!("111");
        reconcile_contact(&db, 1, &office).unwrap();
        assert_eq!(
            count(
                "SELECT count(*) FROM authority WHERE id=1 AND street='Neu 2'
             AND lat IS NULL AND lon IS NULL AND phone='222' AND email='a@example.org'"
            ),
            1
        );
    }

    #[test]
    fn a_housing_review_requires_the_same_registered_service_for_every_desk() {
        let db = setup();
        db.execute_batch(
            "INSERT INTO competence(authority_id,kind,level,area,source,source_ref)
            VALUES(1,'wohngeldstelle','gemeinde','09123001','pvog','pvog-wohngeld:svc:A'),
                  (2,'wohngeldstelle','gemeinde','09123001','pvog','pvog-wohngeld:svc:B'),
                  (3,'wohngeldstelle','gemeinde','09123001','pvog','pvog-wohngeld:svc:C')",
        )
        .unwrap();
        let rule = json!({"replaces":["A"],"also_remove":["B"],"also_retain":["C"],"requires_housing_service":"svc"});
        let check = || predecessors(&db, "09123001", "wohngeldstelle", &rule).unwrap();
        assert_eq!(check(), Some((1, vec![2])));
        for id in 1..=3 {
            db.execute("UPDATE competence SET source_ref='pvog-wohngeld:other:B' WHERE authority_id=? AND kind='wohngeldstelle'", [id]).unwrap();
            assert_eq!(check(), None);
            db.execute("UPDATE competence SET source_ref='pvog-wohngeld:svc:'||char(64+?) WHERE authority_id=? AND kind='wohngeldstelle'", [id,id]).unwrap();
        }
        db.execute_batch(
            "UPDATE competence SET source_ref='pvog-wohngeld:svc:C' WHERE authority_id=1",
        )
        .unwrap();
        assert_eq!(check(), None);
    }

    #[test]
    fn a_delegation_cannot_remove_an_office_registered_for_a_different_service() {
        let db = setup();
        let rule = json!({"replaces":["A"],"also_remove":["B"],
            "requires_service":"local","delegated_scope":true});
        let check = || predecessors(&db, "09123001", "asylblg_behoerde", &rule).unwrap();
        db.execute_batch(
            "INSERT INTO competence(authority_id,kind,level,area,source,source_ref)
            VALUES(2,'asylblg_behoerde','gemeinde','09123001','pvog','other@091230001001');",
        )
        .unwrap();
        assert_eq!(check(), None);
        db.execute_batch(
            "UPDATE competence SET source_ref='local@091230001001' WHERE authority_id=2",
        )
        .unwrap();
        assert_eq!(check(), Some((1, vec![2])));
    }

    #[test]
    fn the_exact_set_includes_offices_that_stay_and_the_registered_service() {
        let db = setup();
        let check = |rule: &Value| predecessors(&db, "09123001", "asylblg_behoerde", rule).unwrap();
        let mut rule = json!({"replaces":["A"],"also_retain":["B"],"requires_service":"local"});
        assert_eq!(check(&rule), None);
        db.execute_batch(
            "INSERT INTO competence(authority_id,kind,level,area,source)
            VALUES(2,'asylblg_behoerde','gemeinde','09123001','pvog');",
        )
        .unwrap();
        assert_eq!(check(&rule), Some((1, vec![])));
        rule["requires_service"] = json!("other");
        assert_eq!(check(&rule), None);
        rule["requires_service"] = json!("local");
        db.execute_batch(
            "INSERT INTO competence(authority_id,kind,level,area,source)
            VALUES(3,'asylblg_behoerde','gemeinde','09123001','pvog');",
        )
        .unwrap();
        assert_eq!(check(&rule), None);
        rule["also_remove"] = json!(["C"]);
        assert_eq!(check(&rule), Some((1, vec![3])));
        db.execute_batch("UPDATE competence SET conditions='{}' WHERE authority_id=3")
            .unwrap();
        assert_eq!(check(&rule), None);
        db.execute_batch(
            "DELETE FROM competence WHERE authority_id=3;
            UPDATE competence SET source_ref='local@091230001002' WHERE authority_id=1",
        )
        .unwrap();
        rule["also_remove"] = json!([]);
        assert_eq!(check(&rule), None);
    }

    #[test]
    fn a_gap_requires_one_unconditional_eligible_base_across_all_scopes() {
        let db = setup();
        let item = json!({"office":{"pvog_oe":"A"},"requires_asyl_service":"local"});
        let ok = |kind| reviewed_base(&db, &item, "09123001", kind).unwrap();
        assert!(ok("asylblg_grund") && ok("asylblg_analog"));
        assert!(!ok("sozialamt"));
        for (level, area) in [
            ("kreis", "09123"),
            ("plz", "91234"),
            ("land", "09"),
            ("gemeinde", "09123001"),
        ] {
            db.execute(
                "INSERT INTO competence(authority_id,kind,level,area,source)
                VALUES(2,'asylblg_behoerde',?,?,'override')",
                [level, area],
            )
            .unwrap();
            assert!(!ok("asylblg_grund"), "{level}");
            db.execute_batch("UPDATE competence SET rank=1 WHERE authority_id=2")
                .unwrap();
            assert!(ok("asylblg_grund"));
            db.execute_batch("DELETE FROM competence WHERE authority_id=2")
                .unwrap();
        }
        db.execute_batch("UPDATE competence SET conditions='{}'")
            .unwrap();
        assert!(!ok("asylblg_grund"));
        db.execute_batch("UPDATE competence SET conditions=NULL, source_ref='other@091230001001'")
            .unwrap();
        assert!(!ok("asylblg_grund"));
    }
}
