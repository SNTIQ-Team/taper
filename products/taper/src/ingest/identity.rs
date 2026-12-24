//! Exact municipal PVOG relations for Personalausweis applications.
//! Keep card numbers stable. A title attests a service assignment only,
//! never a street address or an inference about neighbouring towns.
use super::*;
use crate::store::normalize;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const BASE: &str = "https://pvog.fitko.net/suchdienst/api";
const LEIKA: &str = "99008001012000";
const KIND: &str = "buergeramt";

fn validate_receipt(path: &Path) -> Result<Value> {
    let receipt: Value = serde_json::from_slice(&fs::read(path.join("source-receipt.json"))?)?;
    anyhow::ensure!(
        receipt["source"] == "pvog-identity" && receipt["summary"]["leika"] == LEIKA,
        "invalid PVOG identity snapshot"
    );
    for name in ["identity.jsonl", "http-requests.jsonl"] {
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut File::open(path.join(name))?, &mut hash)?;
        let file = &receipt["files"][name];
        anyhow::ensure!(
            file["bytes"] == size && file["sha256"] == format!("{:x}", hash.finalize()),
            "invalid PVOG snapshot digest for {name}"
        );
    }
    Ok(receipt)
}

fn observation<'a>(
    requests: &'a BTreeMap<String, Value>,
    url: &str,
    date: &str,
) -> Result<&'a Value> {
    let request = requests
        .get(url)
        .with_context(|| format!("missing exact PVOG request {url}"))?;
    let hash = s(request, "sha256");
    let received = chrono::DateTime::parse_from_rfc3339(s(request, "observed_at"))?;
    anyhow::ensure!(
        request["status"] == 200
            && received.with_timezone(&Utc).date_naive().to_string() == date
            && hash.len() == 64
            && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid identity observation for {url}"
    );
    Ok(request)
}

fn check_service(ars: &str, lb: &Value) -> Result<()> {
    let query = s(lb, "queried_ars");
    anyhow::ensure!(
        query.len() == 12
            && query.bytes().all(|x| x.is_ascii_digit())
            && (query == ars
                || (ars.starts_with("09")
                    && lb["id"] == "L100042.LB.362"
                    && lb["portal"] == "BayernPortal"
                    && lb["statewide"] == true
                    && query[..5] == ars[..5]
                    && lb["territory"] == json!([format!("{}0000000000", &ars[..2])])))
            && lb["leika"] == LEIKA
            && s(lb, "id").starts_with('L')
            && s(lb, "id").contains(".LB."),
        "service outside this area or incorrect LeiKa key"
    );
    Ok(())
}

fn check_unit(unit: &Value) -> Result<()> {
    let name = s(unit, "name");
    let oe = s(unit, "oe");
    anyhow::ensure!(
        unit["public"] == true
            && unit["unconditional"] == true
            && matches!(s(unit, "role"), "01" | "02")
            && oe.starts_with('L')
            && oe.contains(".OE.")
            && !name.trim().is_empty()
            && !pvog::excludes_local_unit(KIND, name, s(unit, "service")),
        "not a public, unconditional municipal identity-card office"
    );
    Ok(())
}

fn office(db: &Connection, unit: &Value, date: &str) -> Result<Option<i64>> {
    let oe = s(unit, "oe");
    let name = s(unit, "name");
    let matches=db.prepare_cached(
        "SELECT a.id,a.name,a.valid_to,a.source FROM authority a JOIN authority_external_id e ON e.authority_id=a.id
         WHERE e.scheme='pvog_oe' AND e.value=?")?
        .query_map([oe],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,String>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // The old register can have an inactive contact for a different service
    // under this OE. A direct, current service observation may create a new
    // card, without reviving that contact or borrowing any of its fields.
    let active: Vec<_> = matches.iter().filter(|row| row.2.is_none()).collect();
    if matches.len() - active.len() > 1
        || matches
            .iter()
            .any(|(_, prior, until, source)| until.is_some() && (prior != name || source != "pvog"))
    {
        return Ok(None);
    }
    match active.as_slice() {
        [(id, prior, _, _)] if normalize(prior) == normalize(name) => return Ok(Some(*id)),
        [] => (),
        _ => return Ok(None),
    }
    db.prepare_cached(
        "INSERT INTO authority(kind,name,name_norm,source,source_url,fetched_at)
                       VALUES (?,?,?,'pvog',?,?)",
    )?
    .execute(params![
        KIND,
        name,
        normalize(name),
        format!("pvog:organisationunit:{oe}"),
        date
    ])?;
    let id = db.last_insert_rowid();
    // The municipal observation created an empty, identified office. The
    // detail replay must see this original state, just as for search hits.
    pvog::remember_contact(db, id)?;
    db.prepare_cached(
        "INSERT INTO authority_external_id(authority_id,scheme,value) VALUES (?,'pvog_oe',?)",
    )?
    .execute(params![id, oe])?;
    Ok(Some(id))
}

pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    let date = day(path)?;
    let receipt = validate_receipt(path)?;
    let mut requests = BTreeMap::new();
    let mut request_count = 0usize;
    stream(&path.join("http-requests.jsonl"), |r| {
        request_count += 1;
        let url = s(&r, "url").to_owned();
        if let Some(old) = requests.get(&url) {
            anyhow::ensure!(old == &r, "conflicting PVOG receipts for {url}")
        }
        requests.insert(url, r);
        Ok(())
    })?;
    anyhow::ensure!(
        receipt["requests"] == request_count,
        "incomplete identity request manifest"
    );
    db.execute_batch(
        "CREATE TABLE identity_observation(
        authority_id INTEGER NOT NULL REFERENCES authority(id),
        ags TEXT NOT NULL REFERENCES gemeinde(ags), proof TEXT NOT NULL,
        PRIMARY KEY(authority_id,ags));",
    )?;
    let missing = geo::uncovered(db, KIND)?;
    let mut places = BTreeSet::new();
    let mut outcomes = BTreeMap::<&str, usize>::new();
    stream(&path.join("identity.jsonl"), |r| {
        let ags = s(&r, "ags");
        let ars = s(&r, "ars");
        geo::check_region(ags, ars)?;
        let region = db
            .prepare_cached("SELECT ars FROM gemeinde WHERE ags=?")?
            .query_row([ags], |r| r.get::<_, String>(0))
            .optional()?;
        anyhow::ensure!(
            region.as_deref() == Some(ars) && places.insert(ags.to_owned()),
            "duplicate or wrong ARS for {ags}"
        );
        let mut services = BTreeMap::new();
        let descriptions = r["services"]
            .as_array()
            .context("missing service evidence")?;
        for lb in descriptions {
            check_service(ars, lb)?;
            let id = s(lb, "id");
            let query = s(lb, "queried_ars");
            let page = lb["page"]
                .as_u64()
                .filter(|n| *n < 20)
                .context("invalid PVOG service page")?;
            let url = format!(
                "{BASE}/v3/servicedescriptions/leikaid?leikaIds={LEIKA}&ars={query}&withOrgIds=true&size=50&page={page}"
            );
            let source = observation(&requests, &url, date)?;
            let relation = format!("{BASE}/v2/organisationunits/titles?ars={ars}&lbId={id}");
            let local = observation(&requests, &relation, date)?;
            let proof = json!({
                "leika":LEIKA,"service_id":id,"name":lb["title"],"area":ars,
                "service_ars":query,"service_record_url":url,"service_sha256":source["sha256"],
                "service_observed_at":source["observed_at"],"service_updated_at":lb["updated"],
                "relation_url":relation,"relation_sha256":local["sha256"],"observed_at":local["observed_at"]
            });
            anyhow::ensure!(
                services.insert(id, proof).is_none(),
                "repeated service description"
            );
        }
        let units = r["offices"]
            .as_array()
            .context("missing identity-card office list")?;
        let status = match (services.len(), units.len()) {
            (0, 0) => "no_service",
            (_, 0) => "no_unconditional_office",
            (_, 1) => "one",
            _ => "multiple",
        };
        anyhow::ensure!(r["status"] == status, "incorrect office outcome for {ags}");
        *outcomes.entry(status).or_default() += 1;
        let mut oes = BTreeSet::new();
        let mut assignments = Vec::new();
        let mut conflict = false;
        // A conflict in the second or later identity must not leave the
        // first (new) authority orphaned in the name index.
        db.execute_batch("SAVEPOINT identity_place;")?;
        for unit in units {
            check_unit(unit)?;
            let mut proof = services
                .get(s(unit, "service"))
                .context("missing exact service match")?
                .clone();
            anyhow::ensure!(oes.insert(s(unit, "oe")), "repeated PVOG identity office");
            if !missing.contains(ags) {
                continue;
            }
            let Some(id) = office(db, unit, date)? else {
                conflict = true;
                continue;
            };
            proof["oe"] = unit["oe"].clone();
            proof["role"] = unit["role"].clone();
            proof["office_title"] = unit["name"].clone();
            assignments.push((id, proof));
        }
        if conflict {
            db.execute_batch("ROLLBACK TO identity_place; RELEASE identity_place;")?;
            // In particular, do not convert two possible offices into a
            // single result when only one identity could be reconciled.
            db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
                               VALUES ('gemeinde',?,?,'warn',?,'pvog-identity')")?
              .execute(params![ags,KIND,"Die PVOG-Stelle stimmt nicht eindeutig mit dem gespeicherten Behördeneintrag überein. Keine automatische Zuordnung."])?;
            return Ok(());
        }
        for (id, proof) in assignments {
            let reference = format!("{}@{ars}", s(&proof, "service_id"));
            pvog::add_assignment(
                db,
                id,
                KIND,
                "gemeinde",
                ags,
                0,
                pvog::AssignmentSource {
                    name: "pvog",
                    date,
                    reference: &reference,
                    url: s(&proof, "relation_url"),
                    derivation: Some("pvog_domestic_id"),
                },
            )?;
            db.prepare_cached("INSERT INTO identity_observation VALUES (?,?,?)")?
                .execute(params![id, ags, proof.to_string()])?;
        }
        db.execute_batch("RELEASE identity_place;")?;
        Ok(())
    })?;
    anyhow::ensure!(
        receipt["summary"]["municipalities"] == places.len()
            && receipt["summary"]["outcomes"] == json!(outcomes),
        "incomplete municipal identity snapshot"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_identity_card_has_its_own_contact_baseline_for_refresh() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch("PRAGMA foreign_keys=OFF")?;
        let unit = json!({"oe":"L100042.OE.47183","name":"Bürgerservice"});
        let id = office(&db, &unit, "2026-12-21")?.context("fresh service")?;
        db.execute("UPDATE authority SET street='Reviewed 7' WHERE id=?", [id])?;
        assert_eq!(office(&db, &unit, "2026-12-21")?, Some(id));
        assert!(db.prepare("SELECT 1 FROM temp.pvog_read WHERE id=? AND name='Bürgerservice'
            AND street IS NULL AND plz IS NULL AND email IS NULL")?.exists([id])?);
        Ok(())
    }

    #[test]
    fn a_new_service_must_not_revive_a_retired_office_or_inherit_its_address() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO authority(id,name,name_norm,kind,source,fetched_at,valid_to,street)
             VALUES(7,'Gemeinde Haiming','gemeinde haiming','gewerbeamt','pvog','2026-06-10','2026-06-11','Old address');
             INSERT INTO authority_external_id VALUES(7,'pvog_oe','L100042.OE.3359');",
        )?;
        let unit = json!({"oe":"L100042.OE.3359","name":"Gemeinde Haiming"});
        let renamed = json!({"oe":"L100042.OE.3359","name":"Gemeinde Haiming - Archiv"});
        assert_eq!(office(&db, &renamed, "2026-12-21")?, None);
        let id = office(&db, &unit, "2026-12-21")?.context("fresh service")?;
        assert_ne!(id, 7);
        assert_eq!(office(&db, &unit, "2026-12-21")?, Some(id));
        assert!(
            db.prepare("SELECT 1 FROM authority WHERE id=7 AND valid_to IS NOT NULL")?
                .exists([])?
        );
        assert!(db.prepare("SELECT 1 FROM authority WHERE id=? AND kind='buergeramt' AND street IS NULL AND valid_to IS NULL")?.exists([id])?);
        // A second active office with the same OE is a genuine conflict.
        // The production schema disallows duplicate identifiers on one card.
        db.execute_batch(
            "INSERT INTO authority(id,name,name_norm,kind,source,fetched_at)
               VALUES(9,'Gemeinde Haiming','gemeinde haiming','buergeramt','pvog','2026-12-21');
             INSERT INTO authority_external_id VALUES(9,'pvog_oe','L100042.OE.3359');",
        )?;
        assert_eq!(office(&db, &unit, "2026-12-21")?, None);
        Ok(())
    }

    #[test]
    fn only_a_statewide_description_can_be_reused_in_the_same_district() {
        let mut row = json!({"id":"L100042.LB.362","leika":LEIKA,"queried_ars":"091710111111",
                           "portal":"BayernPortal","statewide":true,"territory":["090000000000"]});
        assert!(check_service("091710112112", &row).is_ok());
        assert!(check_service("091620000000", &row).is_err());
        row["territory"] = json!(["091710111111"]);
        assert!(check_service("091710112112", &row).is_err());
        row["leika"] = json!("99008001012999");
        assert!(check_service("091710111111", &row).is_err());
    }
    #[test]
    fn private_conditional_and_contact_only_units_are_not_local_authorities() {
        let row = json!({"name":"Stadt Altötting","oe":"L100042.OE.46459","service":"L100042.LB.362",
                       "public":true,"role":"01","unconditional":true});
        assert!(check_unit(&row).is_ok());
        for (key, value) in [
            ("public", json!(false)),
            ("role", json!("03")),
            ("unconditional", json!(false)),
            ("oe", json!("B100019.OE.102941041")),
            ("name", json!("")),
        ] {
            let mut invalid = row.clone();
            invalid[key] = value;
            assert!(check_unit(&invalid).is_err());
        }
    }
}
