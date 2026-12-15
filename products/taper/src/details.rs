use crate::{evidence::*, registry, store::*};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
static COURT_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^court:(de:[A-Z]\d{4}[A-Z0-9]*|eu:[A-Z]{1,3})$").unwrap());
fn chain_summary(db: &Store, ids: &[Value]) -> Result<Vec<Value>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let markers = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(",");
    db.rows(&format!("SELECT matter,role,position,COUNT(*) AS places FROM court_chain WHERE authority_id IN ({markers}) GROUP BY matter,role,position ORDER BY matter,position"),ids)
}
pub fn court(db: &Store, s: &Value) -> Result<Value> {
    registry::exists(db)?;
    let id = text(&s["court_id"]);
    let ids = [json!(id)];
    let snap = db.snapshot();
    let response = |status: &str, extra: Value| {
        envelope(
            "court_detail",
            status,
            s,
            snap["snapshot_id"].clone(),
            merged(json!({"applied_constraints":{"court_id":id}}), extra),
        )
    };
    if !COURT_ID.is_match(id) {
        return Err(Error::invalid(
            "court_id must be court:de:<XJustiz-ID> or court:eu:<ECLI code>",
            &["court_id"],
        ));
    }
    let rows = db.rows("SELECT * FROM court WHERE court_id=?", &ids)?;
    let Some(row) = rows.first() else {
        return Ok(response(
            "not_in_corpus",
            json!({"total":0,"searched":[ask("court",0)],"warnings":["unknown court id"]}),
        ));
    };
    let court = registry::linked(db, row)?;
    let authorities=db.rows("SELECT a.id,a.name,a.kind,ca.role,a.valid_to IS NULL AS active FROM court_authority ca JOIN authority a ON a.id=ca.authority_id WHERE ca.court_id=? ORDER BY ca.role DESC,a.id",&ids)?;
    let units = db.rows(
        "SELECT court_id,official_name,status FROM court WHERE parent_court_id=? ORDER BY court_id",
        &ids,
    )?;
    let linked_ids: Vec<_> = authorities.iter().map(|a| a["id"].clone()).collect();
    let chains = chain_summary(db, &linked_ids)?;
    let mut scopes = vec![("court", id.into(), "court")];
    scopes.extend(
        linked_ids
            .iter()
            .map(|a| ("authority", display(a), "authority")),
    );
    let caveats = Caveats::read(db, &scopes, None, &today(db)?)?;
    let mut evidence = vec![
        json!({"evidence_id":format!("evidence:codelist:{}:{id}",display(&row["source"])),"kind":"register_record","role":"identity","register":{"id":row["source"]},"observed_on":row["observed_on"],"supports":["identity","xjustiz_id"],"does_not_establish":["territorial_competence"],"legal_effect_verified":false}),
    ];
    if !text(&row["ecli_court_code"]).is_empty() {
        evidence.push(json!({"evidence_id":format!("evidence:ecli:{id}"),"kind":"curated_mapping","role":"ecli_court_code","basis":row["ecli_basis"],"source_url":row["ecli_source_url"],"supports":["ecli_court_code"],"legal_effect_verified":false}))
    }
    let mut warnings = caveats.warnings();
    if row["status"] == "dissolved" {
        warnings.insert(
            0,
            "this court is dissolved (codelist); decisions may still reference it".into(),
        )
    }
    Ok(response(
        "ok",
        json!({"total":1,"searched":[ask("court",1),ask("court_authority",authorities.len())],"evidence":evidence,"warnings":warnings,"court":court,"authorities":authorities,"units":units,"court_chain_summary":chains,"decision_join":{"court_id":id,"ecli_prefix":court["ecli_prefix"],"decision_id_fallback":format!("{id}/<YYYY-MM-DD>/<first Az>")},"caveats":caveats.active,"inactive_caveats":caveats.inactive,"critical_warning":caveats.critical()}),
    ))
}
fn related(db: &Store, id: &Value, outgoing: bool) -> Result<Vec<Value>> {
    let (from, to) = if outgoing {
        ("from_authority", "to_authority")
    } else {
        ("to_authority", "from_authority")
    };
    let mut edges=db.rows(&format!("SELECT e.relation,e.matter,e.note,e.source,e.source_url,a2.id,a2.name,a2.kind FROM authority_edge e JOIN authority a2 ON a2.id=e.{to} WHERE e.{from}=?"),std::slice::from_ref(id))?;
    for edge in &mut edges {
        let label = &registry::LABELS["edge_basis"][text(&edge["relation"])];
        edge["edge_basis"] = if !label.is_null() {
            label[0].clone()
        } else if edge["source"] == "eu_curated" {
            json!("curated_source")
        } else {
            json!("graph_edge")
        };
        edge["edge_meaning"] = label[1].clone();
        edge["legal_effect_verified"] = json!(false);
    }
    Ok(edges)
}
pub fn authority(db: &Store, s: &Value) -> Result<Value> {
    let id = json!(
        text(&s["authority_id"])
            .trim()
            .parse::<i64>()
            .map_err(|_| Error::invalid("invalid authority id", &["authority_id"]))?
    );
    let ids = std::slice::from_ref(&id);
    let snap = db.snapshot();
    let response = |status: &str, extra: Value| {
        envelope(
            "authority_detail",
            status,
            s,
            snap["snapshot_id"].clone(),
            merged(json!({"applied_constraints":{"authority_id":id}}), extra),
        )
    };
    if db.count("SELECT count(*) FROM authority WHERE id=?", ids)? == 0 {
        return Ok(response(
            "not_in_corpus",
            json!({"total":0,"searched":[ask("authority",0)],"warnings":["unknown authority id (ids are local to one build; use court ids or external ids for durable references)"]}),
        ));
    }
    let mut item = card(db, &id)?;
    let outgoing = related(db, &id, true)?;
    let incoming = related(db, &id, false)?;
    let edge_count = outgoing.len() + incoming.len();
    item["related"] = json!(outgoing);
    item["related_incoming"] = json!(incoming);
    let court_id = court_for(db, &id)?;
    let mut scopes = vec![("authority", display(&id), "authority")];
    let mut court = None;
    if let Some(cid) = court_id.as_str() {
        scopes.push(("court", cid.into(), "court"));
        if has_table(db, "court")? {
            court = db
                .rows(
                    "SELECT * FROM court WHERE court_id=?",
                    std::slice::from_ref(&court_id),
                )?
                .pop();
        }
    }
    let caveats = Caveats::read(db, &scopes, None, &today(db)?)?;
    let competence = if has_table(db, "competence")? {
        db.rows("SELECT kind,level,rank,COUNT(*) AS areas FROM competence WHERE authority_id=? GROUP BY kind,level,rank ORDER BY kind,level,rank",ids)?
    } else {
        vec![]
    };
    let chains = chain_summary(db, ids)?;
    let provenance = &item["provenance"];
    let source = &provenance["source"];
    let identity = json!({"evidence_id":format!("evidence:record:{}:{}",display(source),display(&id)),"kind":"register_record","role":"identity_and_contact","register":{"id":source,"name":registry::LABELS["registers"][text(source)]["name"]},"source_url":provenance["url"],"observed_on":provenance["fetched_at"],"supports":["identity","contact"],"does_not_establish":["territorial_competence","subject_matter_competence"],"legal_effect_verified":false});
    let mut warnings = caveats.warnings();
    warnings.push("The record establishes identity and contact data only; competence is served per assignment by /resolve/competence and /resolve/court.".into());
    if !text(&item["valid_to"]).is_empty() {
        warnings.insert(0, "this authority is retired in this build".into())
    }
    Ok(response(
        "ok",
        merged(
            item,
            json!({"total":1,"searched":[ask("authority",1),ask("authority_edge",edge_count),ask("caveat",caveats.active.len()+caveats.inactive.len())],"evidence":[identity],"warnings":warnings,"court_id":court_id,"court":court,"competence_summary":competence,"court_chain_summary":chains,"caveats":caveats.active,"inactive_caveats":caveats.inactive,"critical_warning":caveats.critical()}),
        ),
    ))
}
