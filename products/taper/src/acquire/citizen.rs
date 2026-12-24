//! Recover domestic identity-card offices without reharvesting PVOG.
//! Only the service title/key may be shared, and only for a service explicitly
//! published statewide. An office always requires a fresh, exact municipal
//! ARS → LB → OE relation. A referral, a conditional match or a private title
//! is never presented as the deciding office.
use super::{Http, Rows, pvog::get};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const LEIKA: &str = "99008001012000";
const DESCRIPTIONS: &str = "/v3/servicedescriptions/leikaid";
const TITLES: &str = "/v2/organisationunits/titles";

pub(super) fn service_rows(http: &mut Http, ars: &str, leika: &str) -> Result<Vec<Value>> {
    let mut lbs = BTreeMap::new();
    for page in 0..20 {
        let p = page.to_string();
        let data = get(
            http,
            DESCRIPTIONS,
            &[
                ("leikaIds", leika),
                ("ars", ars),
                ("withOrgIds", "true"),
                ("size", "50"),
                ("page", &p),
            ],
        )?
        .context("missing PVOG service endpoint")?;
        for c in data["content"]
            .as_array()
            .context("missing PVOG identity service list")?
        {
            if !c["leikakeys"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|k| k == leika))
                || c["isPublicDisplayAllowed"] == false
            {
                continue;
            }
            let id = c["id"].as_str().context("missing service id")?;
            if !(id.starts_with('L') || (leika != LEIKA && id.starts_with('S'))) || !id.contains(".LB.") {
                continue;
            }
            // A statewide LB is a reusable description, not evidence about
            // any other municipality's offices. Never copy a portal's
            // location-specific deep link to its neighbours.
            let statewide = c["ars"] == json!([format!("{}0000000000", &ars[..2])]);
            lbs.insert(
                id.to_owned(),
                json!({
                    "id":id,"leika":leika,"title":c["name"],"queried_ars":ars,"page":page,
                    "statewide":statewide,"territory":c["ars"],"updated":c["lastUpdate"],
                    "portal":c["sourcePortals"][0]["title"]
                }),
            );
        }
        if data["last"]
            .as_bool()
            .context("missing pagination marker")?
        {
            return Ok(lbs.into_values().collect());
        }
    }
    anyhow::bail!("PVOG service listing truncated for {ars}")
}

pub(super) fn responsible(u:&Value) -> bool {
    matches!(u["role"]["code"].as_str(), Some("01" | "02"))
        && u["isPublicDisplayAllowed"] == true
        && u["criteria"].as_array().is_some_and(Vec::is_empty)
}

fn public_office(u: &Value, lb: &str) -> Option<Value> {
    let title = u["title"].as_str()?.trim();
    let oe = u["id"].as_str()?;
    if title.is_empty()
        || !oe.starts_with('L')
        || !oe.contains(".OE.")
        || !responsible(u)
        || sntiq_taper::ingest::excludes_local_unit("buergeramt", title, lb)
    {
        return None;
    }
    Some(
        json!({"oe":oe,"name":title,"role":u["role"]["code"],"service":lb,
                "public":true,"unconditional":true}),
    )
}

pub fn collect(
    http: &mut Http,
    out: &Path,
    register: &Path,
    land: Option<&str>,
    places: &[String],
) -> Result<Value> {
    let db = Connection::open_with_flags(register, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let explicit: BTreeSet<_> = places.iter().map(String::as_str).collect();
    let mut stmt=db.prepare(
        "SELECT g.ags,g.ars FROM gemeinde g
         WHERE coalesce(g.kind,'') NOT LIKE '%(unbewohnt)%'
           AND (?1 IS NULL OR substr(g.ags,1,2)=?1)
           AND (?2 OR EXISTS (
             SELECT 1 FROM competence c JOIN authority a ON a.id=c.authority_id
             WHERE c.level='gemeinde' AND c.area=g.ags AND c.kind='buergeramt'
               AND c.source='pvog' AND c.rank=0 AND a.valid_to IS NULL
               AND (c.source_ref GLOB 'B100019.LB.102241587@*' OR a.name LIKE 'Auslandsvertretungen des Bundes%')))
         ORDER BY g.ags")?;
    let mut areas: Vec<(String, String)> = stmt
        .query_map((land, !explicit.is_empty()), |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    areas.retain(|(ags, _)| explicit.is_empty() || explicit.contains(ags.as_str()));
    ensure!(
        !areas.is_empty() && (explicit.is_empty() || areas.len() == explicit.len()),
        "unknown, unpopulated or empty identity-card scope"
    );
    let mut published = Rows::new(out, "identity")?;
    let mut services = BTreeMap::<String, Value>::new();
    let mut stats = BTreeMap::<&str, usize>::new();
    for (index, (ags, ars)) in areas.iter().enumerate() {
        ensure!(
            ags.len() == 8
                && ars.len() == 12
                && ars.bytes().all(|n| n.is_ascii_digit())
                && ags == &format!("{}{}", &ars[..5], &ars[9..]),
            "invalid ARS/AGS pair for {ags}"
        );
        // Reconfirm the service key at least once per district. Town-specific
        // descriptions and empty results are never carried to the next town.
        let district = &ars[..5];
        let descriptions = if let Some(row) = services.get(district) {
            vec![row.clone()]
        } else {
            let lbs = service_rows(http, ars, LEIKA)?;
            // Some Länder return a local portal specialisation even for a
            // statewide key. Reuse just the verified BayernPortal description.
            if lbs.len() == 1
                && ars.starts_with("09")
                && lbs[0]["statewide"] == true
                && lbs[0]["id"] == "L100042.LB.362"
                && lbs[0]["portal"] == "BayernPortal"
            {
                services.insert(district.to_owned(), lbs[0].clone());
            }
            lbs
        };
        let mut offices = BTreeMap::new();
        let mut other = 0usize;
        for lb in &descriptions {
            let code = lb["id"].as_str().context("missing LB")?;
            let units = get(http, TITLES, &[("ars", ars), ("lbId", code)])?
                .context("missing PVOG office endpoint")?;
            for unit in units.as_array().context("invalid PVOG office list")? {
                if let Some(record) = public_office(unit, code) {
                    offices.insert(record["oe"].as_str().unwrap().to_string(), record);
                } else {
                    other += 1
                }
            }
        }
        let status = if descriptions.is_empty() {
            "no_service"
        } else if offices.is_empty() {
            "no_unconditional_office"
        } else if offices.len() == 1 {
            "one"
        } else {
            "multiple"
        };
        *stats.entry(status).or_default() += 1;
        published.push(
            &json!({"ags":ags,"ars":ars,"status":status,"services":descriptions,
                         "offices":offices.into_values().collect::<Vec<_>>(),"other":other}),
        )?;
        if (index + 1) % 100 == 0 {
            eprintln!("{} / {} municipalities checked", index + 1, areas.len());
        }
    }
    Ok(json!({"municipalities":published.finish()?,"outcomes":stats,"leika":LEIKA}))
}

#[test]
fn public_unconditional_domestic_relations_only() {
    let mut unit = json!({"id":"L100042.OE.2199","title":"Landeshauptstadt München",
                       "role":{"code":"01"},"criteria":[],"isPublicDisplayAllowed":true});
    let valid = |u: &Value| public_office(u, "L100042.LB.362").is_some();
    assert!(valid(&unit));
    for field in ["title", "role", "criteria", "isPublicDisplayAllowed", "id"] {
        let mut missing = unit.clone();
        missing[field] = Value::Null;
        assert!(!valid(&missing));
    }
    unit["role"]["code"] = json!("03");
    assert!(!valid(&unit));
    unit["role"]["code"] = json!("02");
    unit["criteria"] = json!(["special condition"]);
    assert!(!valid(&unit));
    unit["criteria"] = json!([]);
    unit["isPublicDisplayAllowed"] = json!(false);
    assert!(!valid(&unit));
}
