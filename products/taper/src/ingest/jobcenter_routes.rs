//! Ten June PVOG rows retained the first of two offices in different
//! districts. Retain the December observation and the independent source used
//! to disambiguate it. Never apply the review to a different source tuple.
use super::*;
use rusqlite::params;
use std::collections::{HashMap, HashSet};

static REGISTER: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("jobcenter_routes.json")).unwrap());

fn url(item: &Value) -> String {
    format!(
        "https://pvog.fitko.net/suchdienst/api/v2/organisationunits/titles?ars={}&lbId={}",
        s(item, "ars"),
        s(item, "service")
    )
}

pub(super) fn reconcile(
    db: &Connection,
    date: &str,
    districts: &HashMap<String, HashSet<String>>,
) -> Result<()> {
    let today = s(&REGISTER, "observed");
    if date < today {
        return Ok(());
    }
    let rules = REGISTER["routes"]
        .as_object()
        .context("missing reviewed districts")?;
    for (ags, item) in rules {
        let district = ags.get(..5).context("invalid reviewed municipality")?;
        let provider = s(item, "provider");
        if !districts
            .get(district)
            .is_some_and(|p| p.len() == 1 && p.contains(provider))
        {
            continue;
        }
        let ars = s(item, "ars");
        let service = s(item, "service");
        geo::check_region(ags, ars)?;
        anyhow::ensure!(
            jobcenter_service(ags, service, s(item, "leika")),
            "unexpected service"
        );
        let reference = format!("{service}@{ars}");
        let mut routes = db.prepare_cached(
            "SELECT c.authority_id,e.value FROM competence c
             JOIN gemeinde g ON g.ags=c.area
             JOIN authority_external_id e ON e.authority_id=c.authority_id AND e.scheme='pvog_oe'
             WHERE c.source='pvog' AND c.level='gemeinde' AND c.rank=0 AND c.kind='jobcenter'
             AND c.area=? AND g.kreis_ags=? AND g.ars=? AND g.name_simple=? AND c.source_ref=?
             AND c.observed_on=? AND c.derivation IS NULL",
        )?;
        let from = routes
            .query_map(
                params![
                    ags,
                    district,
                    ars,
                    s(item, "place"),
                    reference,
                    s(&REGISTER, "supersedes")
                ],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let [(old, key)] = from.as_slice() else {
            continue;
        };
        if key != s(item, "old") {
            continue;
        }
        let targets = db
            .prepare_cached(
                "SELECT a.id FROM authority a JOIN authority_external_id e ON a.id=e.authority_id
             WHERE e.scheme='pvog_oe' AND e.value=? AND a.name=? AND a.source='pvog'
               AND a.valid_to IS NULL AND EXISTS (
                 SELECT 1 FROM competence c WHERE c.authority_id=a.id AND c.level='gemeinde'
                  AND c.kind='jobcenter' AND c.rank=0 AND c.source='pvog' AND substr(c.area,1,5)=?
                  AND c.source_ref LIKE ? AND c.derivation IS NULL)",
            )?
            .query_map(
                params![
                    s(item, "office"),
                    s(item, "title"),
                    district,
                    format!("{service}@%")
                ],
                |r| r.get::<_, i64>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // Never assert a branch from a name alone. If the matching contact
        // is missing, let the usual BA provider fallback handle this gap.
        let removed = db.execute(
            "DELETE FROM competence WHERE authority_id=? AND kind='jobcenter' AND level='gemeinde'
             AND area=? AND rank=0 AND source='pvog' AND source_ref=?",
            params![old, ags, reference],
        )?;
        anyhow::ensure!(removed == 1, "ambiguous legacy relation for {ags}");
        if let [id] = targets.as_slice() {
            pvog::add_assignment(
                db,
                *id,
                "jobcenter",
                "gemeinde",
                ags,
                0,
                pvog::AssignmentSource {
                    name: "pvog",
                    date: today,
                    reference: &reference,
                    url: &url(item),
                    derivation: Some("pvog_jobcenter_district_review"),
                },
            )?;
        }
    }
    Ok(())
}

pub(crate) fn proof(row: &Value) -> Option<&'static Value> {
    let item = REGISTER["routes"].get(s(row, "area"))?;
    if s(row, "source") != "pvog"
        || s(row, "observed_on") != s(&REGISTER, "observed")
        || s(row, "source_url") != url(item)
        || s(row, "source_ref") != format!("{}@{}", s(item, "service"), s(item, "ars"))
    {
        return None;
    }
    Some(item)
}
