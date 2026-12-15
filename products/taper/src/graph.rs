use crate::{
    evidence::{fields, has_table, text},
    store::*,
};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;
static POSTCODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{5}\b").unwrap());
type Areas = HashMap<i64, String>;
fn inherit(areas: &mut Areas, edges: &[(i64, i64)]) {
    for _ in 0..6 {
        let before = areas.len();
        for &(a, b) in edges {
            match (areas.get(&a), areas.get(&b)) {
                (Some(x), None) => {
                    areas.insert(b, x.clone());
                }
                (None, Some(x)) => {
                    areas.insert(a, x.clone());
                }
                _ => {}
            }
        }
        if before == areas.len() {
            break;
        }
    }
}
pub fn graph(db: &Store) -> Result<Value> {
    let edges=db.rows("SELECT e.from_authority AS 'from',e.to_authority AS 'to',e.relation,e.matter,e.note,e.source,e.source_url FROM authority_edge e JOIN authority a ON a.id=e.from_authority AND a.valid_to IS NULL JOIN authority b ON b.id=e.to_authority AND b.valid_to IS NULL WHERE e.from_authority!=e.to_authority",&[])?;
    let pairs = edges
        .iter()
        .map(|e| (e["from"].as_i64().unwrap(), e["to"].as_i64().unwrap()))
        .collect::<Vec<_>>();
    // benefit kinds (status-aware competence) repeat offices that the register kinds already
    // place; they never move a node
    let benefit = if has_table(db, "benefit_kind")? {
        " AND kind NOT IN (SELECT kind FROM benefit_kind WHERE alias=0)"
    } else {
        ""
    };
    let mut land = Areas::new();
    for r in db.rows(&format!("SELECT authority_id,CASE level WHEN 'land' THEN area ELSE substr(area,1,2) END AS code FROM competence WHERE level IN ('land','kreis','gemeinde'){benefit}"),&[])?{land.entry(r["authority_id"].as_i64().unwrap()).or_insert_with(||text(&r["code"]).into());}
    let mut district = Areas::new();
    for r in db.rows(&format!("SELECT authority_id,CASE level WHEN 'kreis' THEN area WHEN 'gemeinde' THEN substr(area,1,5) END AS code FROM competence WHERE level IN ('kreis','gemeinde'){benefit}"),&[])?{if let Some(code)=r["code"].as_str().filter(|s|!s.is_empty()){district.entry(r["authority_id"].as_i64().unwrap()).or_insert_with(||code.into());}}
    let mut municipalities = HashMap::new();
    for r in db.rows("SELECT gp.plz,MIN(g.ags) AS ags FROM gemeinde_plz gp JOIN gemeinde g ON g.ags=gp.ags GROUP BY gp.plz",&[])?{municipalities.insert(text(&r["plz"]).to_owned(),text(&r["ags"]).to_owned());}
    let people=db.rows("SELECT id,kind,name,plz,street,postal_address FROM authority WHERE valid_to IS NULL ORDER BY id",&[])?;
    for r in &people {
        let address = format!("{} {}", text(&r["street"]), text(&r["postal_address"]));
        let zip = r["plz"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| POSTCODE.find(&address).map(|m| m.as_str()));
        if let Some(ags) = zip.and_then(|p| municipalities.get(p)) {
            let id = r["id"].as_i64().unwrap();
            land.entry(id)
                .or_insert_with(|| ags.chars().take(2).collect());
            district
                .entry(id)
                .or_insert_with(|| ags.chars().take(5).collect());
        }
    }
    inherit(&mut land, &pairs);
    inherit(&mut district, &pairs);
    let nodes = people
        .into_iter()
        .map(|r| {
            let id = r["id"].as_i64().unwrap();
            json!([id, r["kind"], r["name"], land.get(&id), district.get(&id)])
        })
        .collect::<Vec<_>>();
    let mut names = json!({});
    for row in db.rows("SELECT ags,name FROM kreis", &[])? {
        names[text(&row["ags"])] = row["name"].clone()
    }
    let meta: Vec<_> = edges
        .iter()
        .filter(|r| r["source"] == "eu_curated")
        .map(|r| {
            fields(
                r,
                &[
                    "from",
                    "to",
                    "relation",
                    "matter",
                    "note",
                    "source",
                    "source_url",
                ],
            )
        })
        .collect();
    let edges: Vec<_> = edges
        .iter()
        .map(|r| json!([r["from"], r["to"], r["relation"]]))
        .collect();
    Ok(
        json!({"nodes":nodes,"edges":edges,"edge_meta":meta,"kreise":names,"node_fields":["id","kind","name","land","kreis"],"visualization_metadata":{"fields":["land","kreis"],"basis":"display grouping inferred from competence areas, postal codes and propagation along graph edges","legal_effect":false,"note":"not a statement of territorial competence; use /resolve/competence for assignments"},"edge_semantics":{"appeal":"next instance in an observed register chain; not proof that an appeal is available","parent":"organisational hierarchy, not competence","supervision":"higher-level body inferred from unit titles (heuristic)","legal_effect_verified":false}}),
    )
}
