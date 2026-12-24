//! Public general mailboxes confirmed on an administration's own pages.
//! Applied to the body only, after matching offices. A service mailbox or
//! personal address is never inferred from this data.
use super::{Directory, official_name, s};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;

static DATA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../municipal_mail.json")).unwrap());

/// The law tables keep the directory ARS, even for an individual municipality.
/// Resolve it through the same edition. A shared city name, post code, or
/// building would not prove identity.
fn statutory(db: &Connection, directory: &Directory, day: &str) -> Result<()> {
    let keys = directory
        .places
        .iter()
        .map(|(key, place)| (s(place, "ars"), key))
        .collect::<BTreeMap<_, _>>();
    let mut statement = db.prepare(
        "SELECT a.id,a.name,a.plz,c.source_ref FROM authority a
         JOIN competence c ON c.authority_id=a.id AND c.kind=a.kind AND c.rank=0
         WHERE a.source='destatis' AND a.valid_to IS NULL AND a.fetched_at=?
           AND c.source_ref LIKE 'law:%'
         GROUP BY a.id HAVING count(DISTINCT c.source_ref)=1 ORDER BY a.id",
    )?;
    let mut rows = statement.query([day])?;
    while let Some(row) = rows.next()? {
        let reference: String = row.get(3)?;
        let Some(key) = reference.rsplit(':').next().and_then(|ars| keys.get(ars)) else {
            continue;
        };
        let p = &directory.places[*key];
        let body = official_name(p);
        let name: String = row.get(1)?;
        if row.get::<_, String>(2)? != p["plz"]
            || !(name == body || name.starts_with(&format!("{body} - ")))
        {
            continue;
        }
        db.prepare_cached("INSERT OR IGNORE INTO administration(key,name,street,plz,city,email,observed_on) VALUES(?,?,?,?,?,?,?)")?
            .execute(params![key,body,p["street"].as_str(),s(p,"plz"),s(p,"city"),p["email"].as_str(),day])?;
        db.prepare_cached("INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on) VALUES(?,?,?,?,?,?)")?
            .execute(params![row.get::<_,i64>(0)?,body,key,name,json!(["competent_body_by_law"]).to_string(),day])?;
    }
    Ok(())
}

fn add(db: &Connection, key: &str, p: &Value, review: &Value, day: &str) -> Result<()> {
    if p["email"] != review["previous_email"]
        || ["name", "plz", "street"]
            .iter()
            .any(|k| p[*k] != review[*k])
    {
        return Ok(());
    }
    let email = s(review, "email");
    ensure!(
        email.contains('@') && !email.contains(char::is_whitespace),
        "invalid reviewed mailbox {key}"
    );
    let count = db
        .prepare_cached(
            "UPDATE administration SET email=?1,street=coalesce(?2,street)
         WHERE key=?3 AND name=?4 AND plz=?5 AND street IS ?6 AND observed_on=?7 AND email IS ?8",
        )?
        .execute(params![
            email,
            review["corrected_street"].as_str(),
            key,
            official_name(p),
            s(p, "plz"),
            p["street"].as_str(),
            day,
            review["previous_email"].as_str()
        ])?;
    if count != 0 {
        db.prepare_cached("INSERT INTO administration_contact_source(body_key,email_source,street_source,note) VALUES(?,?,?,?)")?
            .execute(params![key,review["email_source"].to_string(),review.get("street_source").map(Value::to_string),review["note"].as_str()])?;
    }
    Ok(())
}
pub(super) fn apply(db: &Connection, directory: &Directory, day: &str) -> Result<()> {
    statutory(db, directory, day)?;
    if day == DATA["read_on"] {
        for (key, review) in DATA["administrations"].as_object().unwrap() {
            if let Some(place) = directory.places.get(key) {
                add(db, key, place, review, day)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviewed_mail_needs_an_official_source_and_matching_edition() {
        for (key, rule) in DATA["administrations"].as_object().unwrap() {
            assert!(matches!(key.len(), 5 | 8 | 9) && key.bytes().all(|c| c.is_ascii_digit()));
            assert_eq!(
                rule["street_source"].is_object(),
                rule["corrected_street"].is_string()
            );
            for source in [rule.get("email_source").unwrap(), &rule["street_source"]] {
                if source.is_null() {
                    continue;
                }
                assert!(s(source, "url").starts_with("https://"));
                assert!(s(source, "observed_at").starts_with(s(&DATA, "read_on")));
                assert!(
                    s(source, "sha256").len() == 64
                        && s(source, "sha256").bytes().all(|c| c.is_ascii_hexdigit())
                );
            }
        }
    }
}
