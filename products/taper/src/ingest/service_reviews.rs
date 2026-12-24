//! Dated local findings about the functions of offices listed together.
//! These are scoped to a municipality, a service and the complete set of
//! active observations. Never overwrite an observation or merge office IDs.
//! A municipal desk missing from a service feed can be added only when
//! its identity and every other observation in the plan still match.
use super::s;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const DATA: &str = include_str!("service_reviews.json");
const WOHN: &str = "wohngeldstelle";
const ASYL: [&str; 3] = ["asylblg_behoerde", "asylblg_grund", "asylblg_analog"];

// Same levels as competence::Place::rows. Do not ignore a competing
// Kreis, Land or postcode observation when checking a municipality.
const CURRENT: &str = "
    SELECT c.authority_id, c.level, c.area, c.source, c.source_ref, c.conditions,
           a.name, a.street, a.plz, a.city, b.body_key,
           (SELECT json_group_array(json_array(e.scheme,e.value))
              FROM authority_external_id e WHERE e.authority_id=a.id
                AND e.scheme IN ('pvog_oe','bayernportal_oe'))
      FROM competence c JOIN authority a ON a.id=c.authority_id
      LEFT JOIN authority_body b ON b.authority_id=a.id
     WHERE a.valid_to IS NULL AND c.kind=?1 AND c.rank=0
       AND ((c.level='gemeinde' AND c.area=?2)
         OR (c.level='kreis' AND c.area=substr(?2,1,5))
         OR (c.level='land' AND c.area=substr(?2,1,2))
         OR (c.level='plz' AND c.area IN (SELECT plz FROM gemeinde_plz WHERE ags=?2)))
     ORDER BY c.authority_id,c.level,c.area";

fn office_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let v = |i: usize| r.get::<_, Option<String>>(i);
    let external: Value = serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default();
    Ok(
        json!({"authority_id":r.get::<_,i64>(0)?, "level":v(1)?, "area":v(2)?,
                 "source":v(3)?, "source_ref":v(4)?, "conditions":v(5)?, "name":v(6)?,
                 "street":v(7)?, "plz":v(8)?, "city":v(9)?, "body":v(10)?, "external":external}),
    )
}

fn current(db: &Connection, kind: &str, ags: &str) -> Result<Vec<Value>> {
    Ok(db
        .prepare_cached(CURRENT)?
        .query_map([kind, ags], office_row)?
        .collect::<rusqlite::Result<_>>()?)
}

// Additional links never identify an office by display name or by local row
// number. Resolve its external key independently from the service feed.
const DESK: &str = "
    SELECT a.id, 'gemeinde', ?1, 'override', ?2, NULL,
           a.name, a.street, a.plz, a.city, b.body_key,
           (SELECT json_group_array(json_array(e.scheme,e.value))
              FROM authority_external_id e WHERE e.authority_id=a.id
                AND e.scheme IN ('pvog_oe','bayernportal_oe'))
      FROM authority_external_id e JOIN authority a ON a.id=e.authority_id
      LEFT JOIN authority_body b ON b.authority_id=a.id
     WHERE a.valid_to IS NULL AND e.scheme=?3 AND e.value=?4
       AND NOT EXISTS (SELECT 1 FROM competence c WHERE c.authority_id=a.id
                       AND c.level='gemeinde' AND c.area=?1 AND c.kind=?5)
     LIMIT 2";

fn desk(db: &Connection, rule: &Value, ags: &str, ars: &str, kind: &str) -> Result<Option<Value>> {
    let Some([scheme, key]) = rule["external"].as_array().map(Vec::as_slice) else {
        return Ok(None);
    };
    let offices = db
        .prepare_cached(DESK)?
        .query_map(
            params![ags, s(rule, "ref"), scheme.as_str(), key.as_str(), kind],
            office_row,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let [one] = offices.as_slice() else {
        return Ok(None);
    };
    let mut row = one.clone();
    // A town's office must serve that town. A union's counter may
    // accept forms from several municipalities.
    // The local review is required for the service; the Bürgeramt link
    // verifies the existing office and its territorial scope independently.
    if rule.get("filing_union").is_some() || municipal_intake(rule) {
        let territory = if let Some(union) = rule.get("filing_union") {
            ars.starts_with(union.as_str().context("missing union key")?) && row["body"] == *union
        } else {
            row["body"] == ags
        };
        let covered = kind == WOHN
            && territory
            && db
                .prepare_cached(
                    "SELECT 1 FROM competence c JOIN authority a ON c.authority_id=a.id
                  WHERE a.id=? AND c.area=? AND c.level='gemeinde' AND c.rank=0
                    AND c.kind='buergeramt' AND c.source='pvog' AND c.conditions IS NULL
                    AND a.phone=? AND a.source='pvog'",
                )?
                .exists(params![
                    row["authority_id"].as_i64(),
                    ags,
                    s(&rule["contact"], "phone")
                ])?;
        if !covered {
            return Ok(None);
        }
    }
    if let Some(operator) = rule.get("published_body") {
        // A registered subunit can be absent from every service list. It
        // has no inferred body yet. Bind only the explicitly named district.
        let key = s(operator, "key");
        if !ags.starts_with(key)
            || !db
                .prepare_cached("SELECT 1 FROM administration WHERE key=? AND name=? AND city=?")?
                .exists(params![key, s(operator, "name"), s(rule, "city")])?
        {
            return Ok(None);
        }
        if row["body"].is_null() {
            row["body"] = operator["key"].clone();
        } else if row["body"] != operator["key"]
            || !db
                .prepare_cached(
                    "SELECT 1 FROM authority_body_source WHERE authority_id=? AND url=?",
                )?
                .exists(params![
                    row["authority_id"].as_i64(),
                    format!(
                        "https://www.bayernportal.de/dokumente/behoerde/{}",
                        key_text(rule)
                    )
                ])?
        {
            return Ok(None);
        }
    }
    Ok(matches_card(&row, rule, ars).then_some(row))
}

// A fresh PVOG service result can list a desk retired as unused earlier
// in this very build. Never revive a historical or explicitly withdrawn
// office. The current published detail must match the archived identity,
// contacts and district. Resolve by external identifier, never by row ID.
fn relisted_preview(
    db: &Connection,
    rule: &Value,
    ags: &str,
    ars: &str,
    stamp: &str,
    withdrawn: &BTreeSet<String>,
) -> Result<Option<Value>> {
    let oe = key_text(rule);
    let district = &rule["published_body"];
    if withdrawn.contains(oe) || !ags.starts_with(s(district, "key")) {
        return Ok(None);
    }
    let row = db.prepare_cached(
        "SELECT a.id,'gemeinde',?1,'override',?2,NULL,
                a.name,a.street,a.plz,a.city,b.key,json_array(json_array(e.scheme,e.value))
           FROM authority_external_id e JOIN authority a ON a.id=e.authority_id
           JOIN administration b ON b.key=?3 AND b.name=?4
            AND a.street=b.street AND a.plz=b.plz AND a.city=b.city
          WHERE e.scheme='pvog_oe' AND e.value=?5 AND a.valid_to=?6
            AND a.source='pvog' AND a.source_url='pvog:organisationunit:'||e.value
            AND a.kind='asylblg_behoerde' AND a.phone=?7 AND a.fax=?8 AND a.email=?9
            AND (SELECT count(*) FROM authority_external_id
                 WHERE scheme=e.scheme AND value=e.value)=1
            AND (SELECT count(*) FROM authority_external_id WHERE authority_id=a.id)=1
            AND NOT EXISTS (SELECT 1 FROM competence WHERE authority_id=a.id)
            AND NOT EXISTS (SELECT 1 FROM authority_body WHERE authority_id=a.id)
            AND NOT EXISTS (SELECT 1 FROM office_contact_source WHERE authority_id=a.id)
            AND NOT EXISTS (SELECT 1 FROM authority_edge WHERE from_authority=a.id OR to_authority=a.id)
            AND NOT EXISTS (SELECT 1 FROM court_chain WHERE authority_id=a.id)
            AND NOT EXISTS (SELECT 1 FROM court_authority WHERE authority_id=a.id)"
    )?.query_row(params![ags, s(rule,"ref"), s(district,"key"), s(district,"name"), oe, stamp,
                           s(rule,"phone"), s(rule,"fax"), s(rule,"email")], office_row).optional()?;
    Ok(row.filter(|r| matches_card(r, rule, ars)))
}

fn key_text(rule: &Value) -> &str {
    rule["external"][1].as_str().unwrap_or_default()
}

// Department names can look identical across services. Require the exact
// organisational parent of each listed Bavarian unit before using a review.
fn parents_match(db: &Connection, plan: &Value) -> Result<bool> {
    for office in plan["offices"].as_array().context("missing offices")? {
        let Some(expected) = office["parent_oe"].as_str() else {
            continue;
        };
        let parents = db
            .prepare_cached(
                "SELECT x.value FROM authority_edge e LEFT JOIN authority_external_id x
               ON x.authority_id=e.to_authority AND x.scheme='bayernportal_oe'
             WHERE e.from_authority=? AND e.relation='parent' AND e.source='bayernportal' LIMIT 2",
            )?
            .query_map([office["authority_id"].as_i64()], |r| {
                r.get::<_, Option<String>>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !matches!(parents.as_slice(), [Some(key)] if key == expected) {
            return Ok(false);
        }
    }
    Ok(true)
}

// Some towns publish their service desk only in their local directory.
// The complete pre-existing observation set must match the plan before we
// insert anything. The generated row ID is never an identity criterion.
fn published_preview(db: &Connection, rule: &Value, ags: &str) -> Result<Option<Value>> {
    if rule["body"] != ags {
        return Ok(None);
    }
    let Some(id) = new_department_id(db, rule)? else {
        return Ok(None);
    };
    let name = s(rule, "name");
    Ok(Some(
        json!({"authority_id":id,"external":[],"source_ref":rule["ref"],"source":"override",
        "name":name,"level":"gemeinde","area":ags,"body":ags,"street":rule["street"],
        "plz":rule["plz"],"city":rule["city"],"conditions":null}),
    ))
}

fn new_department_id(db: &Connection, rule: &Value) -> Result<Option<i64>> {
    let published = &rule["published_office"];
    let name = s(rule, "name");
    let known = db
        .prepare_cached(
            "SELECT 1 FROM administration
         WHERE key=? AND name=? AND city=?
           AND NOT EXISTS (SELECT 1 FROM authority WHERE valid_to IS NULL AND name_norm=?)",
        )?
        .exists(params![
            s(rule, "body"),
            s(published, "body_name"),
            s(rule, "city"),
            crate::store::normalize(name)
        ])?;
    if !known {
        return Ok(None);
    }
    let id: i64 = db.query_row("SELECT coalesce(max(id),0)+1 FROM authority", [], |r| {
        r.get(0)
    })?;
    Ok(Some(id))
}

fn add_published(db: &Connection, id: i64, rule: &Value, kind: &str, src: &Value) -> Result<()> {
    let name = s(rule, "name");
    db.execute(
        "INSERT INTO authority(kind,name,name_norm,street,plz,city,phone,email,postal_address,source,source_url,fetched_at)
         VALUES(?,?,?,?,?,?,?,?,?,'override',?,?)",
        params![kind,name,crate::store::normalize(name),s(rule,"street"),s(rule,"plz"),s(rule,"city"),
            rule["phone"].as_str(),rule["email"].as_str(),rule["postal_address"].as_str(),s(src,"url"),&s(src,"observed_at")[..10]],
    )?;
    ensure!(
        db.last_insert_rowid() == id,
        "service desk insertion sequence changed"
    );
    add_body(
        db,
        id,
        name,
        s(rule, "body"),
        s(&rule["published_office"], "body_name"),
        src,
    )?;
    super::local_reviews::record_contact(db, id, rule, src)
}

fn add_body(
    db: &Connection,
    id: i64,
    name: &str,
    key: &str,
    body_name: &str,
    src: &Value,
) -> Result<()> {
    let added = db.execute(
        "INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
         SELECT ?,name,key,?,?,observed_on FROM administration WHERE key=? AND name=?",
        params![
            id,
            name,
            json!(["published_department"]).to_string(),
            key,
            body_name
        ],
    )?;
    ensure!(added == 1, "missing administration for {name}");
    db.execute(
        "INSERT INTO authority_body_source(authority_id,url,observed_at,sha256) VALUES(?,?,?,?)",
        params![id, s(src, "url"), s(src, "observed_at"), s(src, "sha256")],
    )?;
    Ok(())
}

fn matches_card(row: &Value, rule: &Value, ars: &str) -> bool {
    let Some(external) = row["external"].as_array() else {
        return false;
    };
    let identity = match external.as_slice() {
        [one] => one == &rule["external"],
        [] => {
            rule["external"].is_null()
                && row["source"] == "override"
                && (ars.starts_with("11")
                    || (rule["published_office"].is_object()
                        && rule["additional_source"].is_number()
                        && s(rule, "ref").starts_with("service-review:")))
        }
        _ => false,
    };
    identity
        && [
            "name",
            "street",
            "plz",
            "city",
            "body",
            "level",
            "source",
            "conditions",
        ]
        .iter()
        .all(|key| rule[key] == row[key])
        && s(row, "source_ref") == s(rule, "ref").replace("@{ars}", &format!("@{ars}"))
}

fn function(role: &str, select: bool) -> &'static str {
    match role {
        "filing" => "application_intake",
        "parent" | "provider" | "accommodation" | "other" => "related_office",
        "exceptions" if select => "related_office",
        _ => "primary_office",
    }
}

fn plan(
    data: &Value,
    review: &Value,
    ags: &str,
    ars: &str,
    kind: &str,
    rows: &[Value],
) -> Option<(usize, Value)> {
    let rules = review["offices"].as_array()?;
    if rules.len() != rows.len() || rows.len() < 2 {
        return None;
    }
    let select = review["select_for"].as_array()?.iter().any(|k| k == kind);
    let mut ids = BTreeSet::new();
    let mut offices = Vec::new();
    let mut primary = 0;
    for rule in rules {
        let matches: Vec<_> = rows
            .iter()
            .filter(|row| matches_card(row, rule, ars))
            .collect();
        let [row] = matches.as_slice() else {
            return None;
        };
        if !ids.insert(row["authority_id"].as_i64()?) {
            return None;
        }
        let role = rule["role"].as_str()?;
        let f = function(role, select);
        if f == "primary_office" {
            if select && !matches!(role, "decision" | "delegate" | "casework") {
                return None;
            }
            primary += 1;
        }
        let mut office = json!({"authority_id":row["authority_id"],"role":role,"function":f,
            "source_ref":row["source_ref"],"level":row["level"],"area":row["area"],"conditions":row["conditions"]});
        if let Some(parent) = rule.get("parent_oe") {
            office["parent_oe"] = parent.clone();
        }
        if let Some(index) = rule.get("additional_source") {
            office["additional_source"] = index.clone();
        }
        if let Some(c) = rule.get("contact") {
            let mut contact = c.clone();
            let source = c["source"].as_u64()? as usize;
            contact["source"] = review["sources"].get(source)?.clone();
            if let Some(idx) = c.get("additional_sources") {
                let more = idx
                    .as_array()?
                    .iter()
                    .map(|j| review["sources"].get(j.as_u64()? as usize).cloned())
                    .collect::<Option<Vec<Value>>>()?;
                contact["additional_sources"] = json!(more);
            }
            contact["kind"] = json!(kind);
            if contact["scope"].is_null() {
                contact["scope"] = review["scope_de"].clone();
            }
            office["contact"] = contact;
        }
        offices.push(office);
    }
    // A missing address, phase or other case fact must never be supplied by
    // the local review. Even a single conditional branch blocks a reduction.
    if primary == 0
        || (select && primary != 1)
        || (primary < rows.len() && rows.iter().any(|r| !r["conditions"].is_null()))
    {
        return None;
    }
    Some((
        primary,
        json!({"ags":ags,"kind":kind,"classification":review["classification"],
        "scope_de":review["scope_de"],"reviewed_on":data["reviewed_on"],"review_due":data["review_due"],
        "sources":review["sources"],"offices":offices}),
    ))
}

// Joining a third office to a shared result requires three independent
// observations: the exact service for this ARS, the office list for that
// service and the named department's published contact details.
fn validate_relisting(review: &Value, rule: &Value) -> Result<()> {
    let listing = &rule["relisted_pvog"];
    let key = key_text(rule);
    let lb = s(listing, "lb");
    let areas = review["areas"].as_object().context("missing areas")?;
    let offices = review["offices"].as_array().context("missing offices")?;
    ensure!(
        areas.len() == 1
            && review["service"] == ASYL[0]
            && review["classification"] == "shared"
            && rule["role"] == "service"
            && rule["published_body"].is_object()
            && rule["external"][0] == "pvog_oe"
            && rule["additional_source"].is_number()
            && rule["contact"]["source"] == rule["additional_source"]
            && rule["contact"]["additional_sources"]
                == json!([listing["listing"], listing["service_source"]])
            && rule["email"] == rule["contact"]["email"]
            && rule["phone"] == rule["contact"]["phone"]
            && s(rule, "email").contains('@')
            && !s(rule, "phone").is_empty()
            && !s(rule, "fax").is_empty()
            && ["street", "plz", "city"]
                .iter()
                .all(|k| !s(rule, k).is_empty()
                    && rule[*k] == rule["contact"]["visiting_address"][*k])
            && offices
                .iter()
                .filter(|o| o.get("additional_source").is_some())
                .count()
                == 1
            && offices.iter().any(|o| o["role"] == "parent"
                && o["source"] == "pvog"
                && o["body"] == rule["body"]
                && o["name"] == rule["published_body"]["name"]
                && o["ref"] == format!("{lb}@{{ars}}"))
    );
    let ars = areas
        .values()
        .next()
        .and_then(Value::as_str)
        .context("missing listing ARS")?;
    let (registry, id) = key.split_once(".OE.").context("missing OE")?;
    let numeric = |v: &str| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit());
    ensure!(
        registry.strip_prefix('L').is_some_and(numeric)
            && numeric(id)
            && lb
                .strip_prefix(&format!("{registry}.LB."))
                .is_some_and(numeric)
    );
    let api = "https://pvog.fitko.net/suchdienst/api";
    for (index, url) in [
        (
            &rule["additional_source"],
            format!("{api}/v5/organisationunits/detail?q={key}"),
        ),
        (
            &listing["listing"],
            format!("{api}/v2/organisationunits/titles?ars={ars}&lbId={lb}"),
        ),
        (
            &listing["service_source"],
            format!(
                "{api}/v3/servicedescriptions/leikaid?leikaIds=99107029017000&ars={ars}&withOrgIds=true&size=50&page=0"
            ),
        ),
    ] {
        let i = index.as_u64().context("missing PVOG evidence")? as usize;
        ensure!(review["sources"][i]["url"] == url);
    }
    Ok(())
}

// A municipal application desk is a new relationship, independent of
// the district service roster. Pin both the town's forwarding instruction
// and its current directory entry. A phone listing alone is insufficient.
fn municipal_intake(o: &Value) -> bool {
    o["role"] == "filing" && o.get("additional_source").is_some() && o.get("filing_union").is_none()
}

fn validate_intake(review: &Value, office: &Value) -> Result<()> {
    let places = review["areas"].as_object().context("missing areas")?;
    let key = s(office, "body");
    let contact = &office["contact"];
    let receipt = &office["additional_source"];
    let directory = &contact["source"];
    ensure!(
        review["service"] == WOHN
            && review["classification"] == "branches"
            && places.len() == 1
            && key.len() == 8
            && places.contains_key(key)
            && !s(contact, "phone").trim().is_empty()
            && !s(contact, "scope").trim().is_empty()
            && ["street", "plz", "city"].iter().all(|field| {
                !s(office, field).is_empty()
                    && office[*field] == contact["visiting_address"][*field]
            })
    );
    let sources = review["sources"].as_array().context("missing sources")?;
    let location = |index: &Value| -> Result<url::Url> {
        let n = index.as_u64().context("missing intake evidence")? as usize;
        let src = sources.get(n).context("unknown intake source")?;
        Ok(url::Url::parse(s(src, "url"))?)
    };
    let instruction = location(receipt)?;
    let listing = location(directory)?;
    let supporting = contact["additional_sources"]
        .as_array()
        .context("no intake instruction")?;
    ensure!(
        instruction.origin() == listing.origin()
            && instruction[..url::Position::AfterQuery] != listing[..url::Position::AfterQuery]
            && supporting.contains(receipt)
    );
    if office["published_office"].is_object() {
        ensure!(office["phone"] == contact["phone"]);
    } else {
        ensure!(office["external"][0] == "pvog_oe");
    }
    Ok(())
}

fn validate(review: &Value) -> Result<()> {
    let evidence = review["sources"].as_array().context("missing sources")?;
    ensure!(!evidence.is_empty() && evidence[0]["sha256"].is_string());
    for src in evidence {
        ensure!(s(src, "url").starts_with("https://") && s(src, "observed_at").len() >= 10);
        let hash = s(src, "sha256");
        ensure!(hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()));
    }
    ensure!(!s(review, "scope_de").trim().is_empty());
    let offices = review["offices"].as_array().context("missing offices")?;
    let selected = review["select_for"].as_array().context("missing scope")?;
    let housing = review["service"] == WOHN;
    ensure!(housing || review["service"] == ASYL[0]);
    let class = s(review, "classification");
    let single = offices
        .iter()
        .filter(|o| matches!(s(o, "role"), "decision" | "casework"))
        .count();
    let has = |role: &str| offices.iter().any(|o| o["role"] == role);
    let allowed = match class {
        "partial" | "delegated" => {
            ensure!(!housing && has("delegate") && has("exceptions") && offices.len() == 2);
            if class == "partial" {
                &ASYL[1..2]
            } else {
                &ASYL[1..]
            }
        }
        "shared" if has("casework") => {
            ensure!(!housing && single == 1 && has("district"));
            &[][..]
        }
        "branches" | "specialized" | "shared" => {
            ensure!(single == 0);
            &[][..]
        }
        "directed" | "same_office" | "hierarchy" | "filing" => {
            ensure!(single == 1 || (class == "hierarchy" && single == 0));
            ensure!((class == "filing") == has("filing"));
            if single == 0 {
                &[][..]
            } else if housing {
                &[WOHN][..]
            } else {
                &ASYL[..]
            }
        }
        _ => anyhow::bail!("unknown service classification {class}"),
    };
    ensure!(
        selected.len() == allowed.len() && selected.iter().zip(allowed).all(|(k, want)| k == *want)
    );
    ensure!(review["areas"].as_object().is_some_and(|a| !a.is_empty()));
    // A non-selecting review may explain hierarchy but cannot resolve a
    // case just by excluding every other office as secondary.
    let primaries = offices
        .iter()
        .filter(|o| function(s(o, "role"), !allowed.is_empty()) == "primary_office")
        .count();
    ensure!(if allowed.is_empty() {
        primaries > 1
    } else {
        primaries == 1
    });
    ensure!(offices.len() >= 2);
    ensure!(
        offices
            .iter()
            .filter(|o| o.get("additional_source").is_none())
            .count()
            >= 2
    );
    ensure!(
        offices
            .iter()
            .filter(|o| o.get("published_office").is_some() || o.get("relisted_pvog").is_some())
            .count()
            <= 1
    );
    for o in offices {
        let role = s(o, "role");
        ensure!(matches!(
            role,
            "branch"
                | "district"
                | "local"
                | "service"
                | "specialist"
                | "decision"
                | "casework"
                | "filing"
                | "delegate"
                | "exceptions"
                | "parent"
                | "provider"
                | "other"
                | "accommodation"
        ));
        ensure!(!s(o, "name").is_empty() && !s(o, "ref").is_empty());
        if role == "filing" {
            ensure!(class == "filing" || (housing && class == "branches"));
        } else if matches!(role, "decision" | "casework") {
            ensure!(!selected.is_empty() || (class == "shared" && role == "casework"));
        }
        if matches!(role, "delegate" | "exceptions") {
            ensure!(!housing && matches!(class, "partial" | "delegated"));
        }
        if municipal_intake(o) {
            validate_intake(review, o)?;
        }
        if let Some(local) = o.get("published_office") {
            ensure!(
                o["additional_source"].is_number()
                    && o["external"].is_null()
                    && o["name"] == format!("{} - {}", s(local, "body_name"), s(local, "label"))
                    && !s(local, "body_name").is_empty()
                    && !s(local, "label").is_empty()
                    && !s(o, "street").is_empty()
                    && !s(o, "city").is_empty()
                    && s(o, "plz").len() == 5
                    && s(o, "plz").bytes().all(|c| c.is_ascii_digit())
                    && (municipal_intake(o)
                        || (matches!(role, "casework" | "decision")
                            && s(o, "email").contains('@')))
            );
        }
        if o["external"][0] == "bayernportal_oe" {
            ensure!(
                !s(o, "parent_oe").is_empty()
                    && s(o, "parent_oe").bytes().all(|b| b.is_ascii_digit())
            );
        }
        if o.get("filing_union").is_some() {
            let union = s(o, "filing_union");
            ensure!(
                housing
                    && class == "branches"
                    && role == "filing"
                    && union.len() == 9
                    && union.bytes().all(|c| c.is_ascii_digit())
                    && o["body"] == union
                    && o["external"][0] == "pvog_oe"
                    && o["additional_source"].is_number()
                    && o["contact"]["source"] == o["additional_source"]
                    && !s(&o["contact"], "phone").is_empty()
                    && o["contact"]["additional_sources"]
                        .as_array()
                        .is_some_and(|v| v.len() >= 2)
                    && ["street", "city", "plz"]
                        .iter()
                        .all(|k| !s(o, k).is_empty()
                            && o["contact"]["visiting_address"][*k] == o[*k])
                    && review["areas"].as_object().is_some_and(|t| !t.is_empty()
                        && t.values()
                            .all(|v| v.as_str().is_some_and(|ars| ars.starts_with(union))))
            );
        }
        if o.get("relisted_pvog").is_some() {
            validate_relisting(review, o)?;
        }
        if let Some(op) = o.get("published_body") {
            let key = s(op, "key");
            ensure!(
                o["additional_source"].is_number()
                    && ((o["external"][0] == "bayernportal_oe" && key.starts_with("09"))
                        || o["relisted_pvog"].is_object())
                    && o["body"] == key
                    && key.len() == 5
                    && !s(op, "name").is_empty()
                    && s(o, "name").starts_with(&format!("{} - ", s(op, "name")))
                    && review["areas"]
                        .as_object()
                        .is_some_and(|t| t.keys().all(|ags| ags.starts_with(key)))
            );
        }
        if let Some(index) = o.get("additional_source") {
            let i = index.as_u64().context("missing desk source")? as usize;
            ensure!(evidence.get(i).is_some_and(|e| e["sha256"].is_string()));
            if o["published_body"].is_object() && o["external"][0] == "bayernportal_oe" {
                ensure!(
                    evidence[i]["url"]
                        == format!(
                            "https://www.bayernportal.de/dokumente/behoerde/{}",
                            key_text(o)
                        )
                );
            }
            ensure!(
                o["source"] == "override"
                    && o["level"] == "gemeinde"
                    && o["conditions"].is_null()
                    && (o["published_office"].is_object()
                        || o["published_body"].is_object()
                        || (o["external"][0] == "pvog_oe" && o["external"][1].is_string()))
                    && s(o, "ref").starts_with("service-review:")
                    && (o["published_body"].is_object()
                        || o["filing_union"].is_string()
                        || review["areas"].as_object().is_some_and(|t| t.len() == 1))
            );
        }
        if let Some(c) = o.get("contact") {
            let i = c["source"].as_u64().context("missing contact source")? as usize;
            ensure!(evidence.get(i).is_some_and(|e| e["sha256"].is_string()));
            if let Some(more) = c.get("additional_sources") {
                for j in more.as_array().context("extra contact sources")? {
                    let k = j.as_u64().context("missing extra source")? as usize;
                    ensure!(k != i && evidence.get(k).is_some());
                }
            }
            ensure!(
                s(c, "email").contains('@')
                    || !s(c, "phone").is_empty()
                    || ["street", "city", "plz"]
                        .iter()
                        .all(|k| !s(&c["visiting_address"], k).is_empty())
            );
        }
    }
    Ok(())
}

pub(super) fn apply(
    db: &Connection,
    snapshots: &Value,
    withdrawn: &BTreeSet<String>,
    stamp: &str,
) -> Result<()> {
    let data: Value = serde_json::from_str(DATA)?;
    if stamp.get(..10).unwrap_or_default() < s(&data, "reviewed_on")
        || data["snapshots"]
            .as_object()
            .context("missing snapshots")?
            .iter()
            .any(|(key, date)| &snapshots[key] != date)
    {
        return Ok(());
    }
    // Append municipal intake locations after existing service and
    // reception desks. A new counter must not renumber earlier authorities.
    let mut existing = Vec::new();
    let mut intake = Vec::new();
    for (group, review) in data["reviews"].as_object().context("missing reviews")? {
        validate(review).with_context(|| format!("service review {group}"))?;
        let offices = review["offices"].as_array().context("missing offices")?;
        if offices.iter().any(municipal_intake) {
            intake.push((group, review));
        } else {
            existing.push((group, review));
        }
    }
    intake.sort_by_key(|(_, r)| {
        r["areas"]
            .as_object()
            .and_then(|a| a.keys().next().cloned())
    });
    apply_reviews(db, &data, existing, withdrawn, stamp)?;
    add_reception_desks(db, &data)?;
    apply_reviews(db, &data, intake, withdrawn, stamp)
}

fn apply_reviews(
    db: &Connection,
    data: &Value,
    reviews: Vec<(&String, &Value)>,
    withdrawn: &BTreeSet<String>,
    stamp: &str,
) -> Result<()> {
    for (group, review) in reviews {
        let kinds = if review["service"] == WOHN {
            &[WOHN][..]
        } else {
            &ASYL[..]
        };
        'place: for (ags, ars) in review["areas"].as_object().context("missing areas")? {
            let ars = ars.as_str().context("missing ARS")?;
            ensure!(
                ags.len() == 8
                    && ars.len() == 12
                    && ags.bytes().chain(ars.bytes()).all(|b| b.is_ascii_digit())
                    && ags.starts_with(&ars[..5])
            );
            let present = db
                .prepare_cached(
                    "SELECT 1 FROM gemeinde WHERE ags=? AND ars=? AND kreis_ags=substr(ags,1,5)",
                )?
                .query_row([ags.as_str(), ars], |_| Ok(()))
                .optional()?
                .is_some();
            if !present {
                continue;
            }
            let desks = review["offices"]
                .as_array()
                .context("missing offices")?
                .iter()
                .filter(|o| o.get("additional_source").is_some())
                .collect::<Vec<_>>();
            let mut inserted = false;
            let mut published = None;
            if let Some(rule) = desks.iter().find(|r| r["published_office"].is_object()) {
                ensure!(rule["ref"] == format!("service-review:{group}:{ags}"));
                published = published_preview(db, rule, ags)?;
            } else if let Some(rule) = desks.iter().find(|r| r["relisted_pvog"].is_object()) {
                ensure!(rule["ref"] == format!("service-review:{group}:{}", key_text(rule)));
                let Some(row) = relisted_preview(db, rule, ags, ars, stamp, withdrawn)? else {
                    continue;
                };
                // Restore only if all three service rosters still agree.
                for &kind in kinds {
                    let mut rows = current(db, kind, ags)?;
                    rows.push(row.clone());
                    let Some((_, p)) = plan(data, review, ags, ars, kind, &rows) else {
                        continue 'place;
                    };
                    if !parents_match(db, &p)? {
                        continue 'place;
                    }
                }
                published = Some(row);
            }
            'service: for &kind in kinds {
                let mut rows = current(db, kind, ags)?;
                let mut extra = vec![];
                for rule in &desks {
                    let candidate = if rule["published_office"].is_object()
                        || rule["relisted_pvog"].is_object()
                    {
                        published.clone()
                    } else {
                        desk(db, rule, ags, ars, kind)?
                    };
                    let Some(row) = candidate else {
                        continue 'service;
                    };
                    let i = rule["additional_source"].as_u64().context("desk source")? as usize;
                    let src = &review["sources"][i];
                    extra.push((row["authority_id"].as_i64().context("desk id")?, *rule, src));
                    rows.push(row);
                }
                if let Some((n, p)) = plan(data, review, ags, ars, kind, &rows) {
                    if !parents_match(db, &p)? {
                        continue;
                    }
                    for (id, rule, src) in extra {
                        if !inserted && rule["relisted_pvog"].is_object() {
                            ensure!(
                                db.execute(
                                    "UPDATE authority SET valid_to=NULL WHERE id=? AND valid_to=?",
                                    params![id, stamp]
                                )? == 1,
                                "PVOG office changed during build"
                            );
                            super::local_reviews::record_contact(db, id, rule, src)?;
                            inserted = true;
                        }
                        if let Some(operator) = rule.get("published_body")
                            && !db
                                .prepare_cached(
                                    "SELECT 1 FROM authority_body WHERE authority_id=?",
                                )?
                                .exists([id])?
                        {
                            add_body(
                                db,
                                id,
                                s(rule, "name"),
                                s(operator, "key"),
                                s(operator, "name"),
                                src,
                            )?;
                        }
                        if !inserted && rule["published_office"].is_object() {
                            // The directory authenticates the address. The
                            // separate acceptance instruction stays on the assignment.
                            let location = if municipal_intake(rule) {
                                let index = rule["contact"]["source"]
                                    .as_u64()
                                    .context("missing intake directory")?;
                                &review["sources"][index as usize]
                            } else {
                                src
                            };
                            add_published(db, id, rule, s(review, "service"), location)?;
                            inserted = true;
                        }
                        let reference = s(rule, "ref");
                        let url = s(src, "url");
                        db.execute("INSERT INTO competence(authority_id,kind,level,area,rank,source,
                                observed_on,source_ref,source_url,derivation,review_due)
                                VALUES(?,?,'gemeinde',?,0,'override',?,?,?,'service_desk_review',?)",
                            params![id,kind,ags,s(data,"reviewed_on"),reference,url,s(data,"review_due")])?;
                    }
                    db.execute(
                        "INSERT INTO service_review(ags,kind,primary_count,plan) VALUES(?,?,?,?)",
                        params![ags, kind, n as i64, p.to_string()],
                    )?;
                }
            }
        }
    }
    Ok(())
}

// Separate service from a municipal AsylbLG assignment, even if both
// departments belong to the same county and have the same visitor address.
// Only fill an empty facility route in the named town, never the whole county.
fn add_reception_desks(db: &Connection, data: &Value) -> Result<()> {
    for (ags, r) in data["reception_desks"]
        .as_object()
        .context("missing reception desks")?
    {
        let src = &r["source"];
        let contact = &r["contact_source"];
        let law = &r["statute"];
        ensure!(
            ags.len() == 8
                && ags.bytes().all(|c| c.is_ascii_digit())
                && r["body"] == ags[..5]
                && r["ref"] == format!("reception:{ags}")
                && !s(r, "norm").is_empty()
                && !s(r, "scope_de").is_empty()
        );
        for v in [src, contact, law] {
            ensure!(
                s(v, "url").starts_with("https://")
                    && s(v, "sha256").len() == 64
                    && s(v, "sha256").bytes().all(|c| c.is_ascii_hexdigit())
                    && s(v, "observed_at").get(..10) == Some(s(data, "reviewed_on"))
            );
        }
        let present = db
            .prepare_cached(
                "SELECT 1 FROM gemeinde WHERE ags=? AND ars=? AND kreis_ags=? AND name_simple=?",
            )?
            .exists(params![ags, s(r, "ars"), s(r, "body"), s(r, "city")])?;
        if !present || !current(db, "asylblg_aufnahme", ags)?.is_empty() {
            continue;
        }
        let Some(id) = new_department_id(db, r)? else {
            continue;
        };
        add_published(db, id, r, "asylblg_behoerde", contact)?;
        let basis = super::benefits::basis_key(
            db,
            &json!([{"norm":r["norm"],"url":law["url"],
            "read_on":data["reviewed_on"],"verified":true}]),
        )?;
        db.execute(
            "INSERT INTO competence(authority_id,kind,level,area,rank,source,
            observed_on,source_ref,source_url,derivation,review_due,legal_basis)
            VALUES(?,'asylblg_aufnahme','gemeinde',?,0,'override',?,?,?,?,?,?)",
            params![
                id,
                ags,
                s(data, "reviewed_on"),
                s(r, "ref"),
                s(src, "url"),
                super::local_reviews::METHOD,
                s(data, "review_due"),
                basis.as_str().context("missing legal basis")?
            ],
        )?;
        db.execute(
            "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
            VALUES('authority',?,'asylblg_aufnahme','info',?,?)",
            params![id.to_string(), s(r, "scope_de"), s(src, "url")],
        )?;
    }
    Ok(())
}

pub(super) fn reception_proof(row: &Value) -> Option<Value> {
    static REVIEWS: std::sync::LazyLock<Value> =
        std::sync::LazyLock::new(|| serde_json::from_str(DATA).unwrap());
    let r = REVIEWS["reception_desks"].get(row["area"].as_str()?)?;
    (row["kind"]=="asylblg_aufnahme" && row["level"]=="gemeinde" && row["source"]=="override"
        && row["source_ref"]==r["ref"] && row["office_name"]==r["name"]
        && row["source_url"]==r["source"]["url"] && row["observed_on"]==REVIEWS["reviewed_on"])
        .then(||json!({"area":row["area"],"scope":r["scope_de"],"source":r["source"],
             "supporting_sources":[r["contact_source"],r["statute"]],"reviewed_register_entries":[]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn attempt(review: &Value, rows: &[Value]) -> Option<usize> {
        plan(&Value::Null, review, "01111001", "011110000001", WOHN, rows).map(|p| p.0)
    }
    #[test]
    fn roles_require_the_exact_set_of_active_observations() {
        let office = |name: &str, role: &str| {
            json!({"name":name,"external":["pvog_oe",name],"role":role,
             "level":"gemeinde","source":"pvog","ref":"w@{ars}","street":"Markt 1","body":"01111"})
        };
        let review = json!({"select_for":[WOHN],"offices":[office("Kreis","decision"),office("Amt","filing")]});
        let rows: Vec<_> = ["Amt","Kreis"].iter().enumerate().map(|(i,name)|json!({
            "name":name,"external":[["pvog_oe",name]],"authority_id":i,"level":"gemeinde","source":"pvog",
            "source_ref":"w@011110000001","street":"Markt 1","body":"01111"})).collect();
        assert_eq!(attempt(&review, &rows), Some(1));
        assert_eq!(attempt(&review, &rows[1..]), None);
        let mut extra = rows.clone();
        extra.push(json!({"authority_id":3,"level":"kreis"}));
        assert_eq!(attempt(&review, &extra), None);
        for key in [
            "name",
            "external",
            "body",
            "source_ref",
            "street",
            "city",
            "plz",
            "level",
            "source",
            "conditions",
        ] {
            let mut drift = rows.clone();
            drift[0][key] = json!("changed");
            assert_eq!(attempt(&review, &drift), None, "{key}");
        }
        let mut branches = review.clone();
        branches["offices"][1]["role"] = json!("branch");
        assert_eq!(attempt(&branches, &rows), None);
        branches["select_for"] = json!([]);
        assert_eq!(attempt(&branches, &rows), Some(2));
        let mut conditional = review.clone();
        let mut missing = rows;
        conditional["offices"][1]["conditions"] = json!("district");
        missing[0]["conditions"] = json!("district");
        assert_eq!(attempt(&conditional, &missing), None);
    }

    #[test]
    fn relisting_requires_an_exact_service_location_and_department() {
        let data: Value = serde_json::from_str(DATA).unwrap();
        let review = &data["reviews"]["A025"];
        for (path, value) in [
            ("listing", json!(5)),
            ("service_source", json!(2)),
            ("lb", json!("L100012.LB.123")),
        ] {
            let mut changed = review.clone();
            changed["offices"][2]["relisted_pvog"][path] = value;
            assert!(validate(&changed).is_err());
        }
        let mut wrong_place = review.clone();
        wrong_place["areas"]["01051034"] = json!("010515166035");
        assert!(validate(&wrong_place).is_err());
        let mut wrong_desk = review.clone();
        wrong_desk["offices"][2]["external"][1] = json!("L100012.OE.9087415");
        assert!(validate(&wrong_desk).is_err());
    }

    #[test]
    fn relisting_preserves_identity_and_refuses_withdrawal_or_drift() -> Result<()> {
        let data: Value = serde_json::from_str(DATA)?;
        let rule = &data["reviews"]["A025"]["offices"][2];
        let key = key_text(rule);
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        let stamp = "2026-12-24T00:01:00Z";
        db.execute("INSERT INTO administration(key,name,street,plz,city,observed_on)
            VALUES('01051','Kreis Dithmarschen','Stettiner Straße 30','25746','Heide','2026-12-23')",[])?;
        db.execute(
            "INSERT INTO authority(id,kind,name,name_norm,street,plz,city,phone,fax,email,
                    source,source_url,fetched_at,valid_to)
            VALUES(42,'asylblg_behoerde',?,'example','Stettiner Straße 30','25746','Heide',?,?,?,
                'pvog','pvog:organisationunit:'||?,'2026-06-10',?)",
            params![
                s(rule, "name"),
                s(rule, "phone"),
                s(rule, "fax"),
                s(rule, "email"),
                key,
                stamp
            ],
        )?;
        db.execute(
            "INSERT INTO authority_external_id VALUES(42,'pvog_oe',?)",
            [key],
        )?;
        let candidate = |stamp: &str, withdrawn: &BTreeSet<String>| {
            relisted_preview(&db, rule, "01051034", "010515166034", stamp, withdrawn)
        };
        let no_withdrawal = BTreeSet::new();
        assert_eq!(
            candidate(stamp, &no_withdrawal)?.unwrap()["authority_id"],
            42
        );
        assert!(candidate(stamp, &BTreeSet::from([key.to_string()]))?.is_none());
        assert!(candidate("later", &no_withdrawal)?.is_none());
        for sql in [
            "UPDATE authority SET valid_to=NULL",
            "UPDATE authority SET street='different'",
            "UPDATE authority SET email='other@example.invalid'",
            "UPDATE authority SET source_url='old'",
            "UPDATE administration SET name='different'",
            "INSERT INTO authority_external_id VALUES(42,'pvog_oe','second')",
            "INSERT INTO authority SELECT 43,kind,name,name_norm,legal_form,street,plz,city,postal_address,
             phone,fax,email,web,hours,erv_note,lat,lon,source,source_url,fetched_at,source_updated_at,valid_from,valid_to
             FROM authority; INSERT INTO authority_external_id SELECT 43,scheme,value FROM authority_external_id",
        ] {
            db.execute_batch("SAVEPOINT drift")?;
            db.execute_batch(sql)?;
            assert!(candidate(stamp,&no_withdrawal)?.is_none(),"{sql}");
            db.execute_batch("ROLLBACK TO drift; RELEASE drift")?;
        }
        Ok(())
    }

    #[test]
    fn union_counter_cannot_extend_to_another_service_or_area() -> Result<()> {
        let data: Value = serde_json::from_str(DATA)?;
        let group = &data["reviews"]["W001-Zeven"];
        let rule = &group["offices"][2];
        let mut bad = group.clone();
        bad["areas"]["03357001"] = json!("033575406001");
        assert!(validate(&bad).is_err());
        let mut bad = group.clone();
        bad["offices"][2]["role"] = json!("branch");
        assert!(validate(&bad).is_err());
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO authority(id,kind,name,name_norm,street,plz,city,phone,source,fetched_at)
            VALUES(42,'sonstige','Zeven - BürgerService','zeven','Am Markt 4','27404','Zeven','04281 716-261','pvog','2026-12-23');
            INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on)
            VALUES(42,'Samtgemeinde Zeven','033575408','Zeven - BürgerService','[]','2026-12-23');
            INSERT INTO authority_external_id VALUES(42,'pvog_oe','L100040.OE.365028405');
            INSERT INTO competence(authority_id,kind,level,area,source)
            VALUES(42,'buergeramt','gemeinde','03357057','pvog');")?;
        assert!(desk(&db, rule, "03357057", "033575408057", WOHN)?.is_some());
        assert!(desk(&db, rule, "03357057", "033575408057", ASYL[0])?.is_none());
        assert!(desk(&db, rule, "03357057", "033575407057", WOHN)?.is_none());
        assert!(desk(&db, rule, "03357013", "033575408013", WOHN)?.is_none());
        db.execute("UPDATE competence SET rank=1", [])?;
        assert!(desk(&db, rule, "03357057", "033575408057", WOHN)?.is_none());
        Ok(())
    }

    #[test]
    fn require_one_exact_bavarian_parent() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO authority_external_id VALUES(2,'bayernportal_oe','A'),(3,'bayernportal_oe','B');
            INSERT INTO authority_edge(from_authority,to_authority,relation,source)
              VALUES(1,2,'parent','bayernportal');").unwrap();
        let p = json!({"offices":[{"authority_id":1,"parent_oe":"A"}]});
        assert!(parents_match(&db, &p).unwrap());
        db.execute_batch(
            "INSERT INTO authority_edge(from_authority,to_authority,relation,source)
              VALUES(1,3,'parent','bayernportal');",
        )
        .unwrap();
        assert!(!parents_match(&db, &p).unwrap());
        db.execute("DELETE FROM authority_edge WHERE to_authority=2", [])
            .unwrap();
        assert!(!parents_match(&db, &p).unwrap());
        db.execute("DELETE FROM authority_edge", []).unwrap();
        assert!(!parents_match(&db, &p).unwrap());
    }

    #[test]
    fn invalid_scope_cannot_narrow_the_result() {
        let data: Value = serde_json::from_str(DATA).unwrap();
        for (group, patch) in [
            ("A001", json!({"classification":"unreviewed"})),
            ("W001", json!({"select_for":[WOHN]})),
            ("A016", json!({"select_for":[ASYL[0]]})),
            ("A020", json!({"select_for":[ASYL[1],ASYL[2]]})),
            ("W004", json!({"select_for":[WOHN,WOHN]})),
            ("W004", json!({"classification":"directed"})),
            ("A039", json!({"areas":{}})),
        ] {
            let mut r = data["reviews"][group].clone();
            for (key, value) in patch.as_object().unwrap() {
                r[key] = value.clone();
            }
            assert!(validate(&r).is_err(), "{group}: {patch}");
        }
        let mut r = data["reviews"]["W001"].clone();
        r["sources"][1].as_object_mut().unwrap().remove("sha256");
        assert!(validate(&r).is_err());
    }

    #[test]
    fn municipal_intake_needs_a_location_and_its_own_service_evidence() {
        let data: Value = serde_json::from_str(DATA).unwrap();
        for group in ["W002-Isny", "W002-Fronreute"] {
            let rule = &data["reviews"][group];
            validate(rule).unwrap();
            let last = rule["offices"].as_array().unwrap().len() - 1;
            let source = rule["offices"][last]["contact"]["source"].clone();
            for (field, value) in [
                ("additional_sources", json!([])),
                ("additional_sources", json!([source])),
                ("phone", json!("07502 00000")),
                (
                    "visiting_address",
                    rule["offices"][0]["contact"]["visiting_address"].clone(),
                ),
            ] {
                let mut changed = rule.clone();
                changed["offices"][last]["contact"][field] = value;
                assert!(validate(&changed).is_err(), "{group} {field}");
            }
            let mut other = rule.clone();
            other["offices"][last]["body"] = json!("08436001");
            assert!(validate(&other).is_err());
            let mut flipped = rule.clone();
            flipped["offices"][last]["role"] = json!("decision");
            assert!(validate(&flipped).is_err());
            let mut missing = rule.clone();
            missing["offices"][last]["contact"]["additional_sources"] = json!([0]);
            assert!(validate(&missing).is_err());
        }
    }

    #[test]
    fn reviewed_sources_and_function_types_are_valid() {
        let data: Value = serde_json::from_str(DATA).unwrap();
        for (g, r) in data["reviews"].as_object().unwrap() {
            validate(r).unwrap_or_else(|e| panic!("{g}: {e:#}"));
        }
    }
}
