use super::*;
use crate::store::normalize;
use rusqlite::{OptionalExtension, params};
pub(super) fn load(db: &Connection, path: &Path, destatis: Option<&Path>) -> Result<()> {
    stream(&path.join("federal_states.jsonl"), |v| {
        exec(
            db,
            "INSERT OR REPLACE INTO land VALUES (?,?)",
            &[v["key"].clone(), v["name"].clone()],
        )?;
        Ok(())
    })?;
    stream(&path.join("districts.jsonl"), |v| {
        let kind = if s(&v, "type").is_empty() {
            json!("Kreis")
        } else {
            v["type"].clone()
        };
        exec(
            db,
            "INSERT OR REPLACE INTO kreis VALUES (?,?,?,?,?)",
            &[
                v["key"].clone(),
                v["federalState"]["key"].clone(),
                v["name"].clone(),
                kind,
                v["governmentRegion"]["name"].clone(),
            ],
        )?;
        Ok(())
    })?;
    stream(&path.join("municipalities.jsonl"), |v| {
        let ags = s(&v, "key");
        let base = ags
            .get(..5)
            .context("municipality AGS must have at least five ASCII digits")?;
        let name = s(&v, "name");
        let custom = string(&v["district"]["key"]);
        let district = if custom.is_empty() { base } else { custom };
        let ars = format!("{base}0000{}", &ags[5..]);
        let simple = name.split(',').next().unwrap().trim();
        exec(
            db,
            "INSERT OR REPLACE INTO gemeinde VALUES (?,?,?,?,?,?,?,NULL)",
            &[
                json!(ags),
                json!(ars),
                json!(district),
                json!(name),
                json!(simple),
                json!(normalize(name)),
                v["type"].clone(),
            ],
        )?;
        let postal = s(&v, "postalCode").trim();
        if postal.len() == 5 && postal.bytes().all(|b| b.is_ascii_digit()) {
            db.prepare_cached("INSERT OR IGNORE INTO gemeinde_plz VALUES (?,?)")?
                .execute([ags, postal])?;
        }
        Ok(())
    })?;
    stream(&path.join("localities.jsonl"), |v| {
        let ags = string(&v["municipality"]["key"]);
        let base = ags.get(..5).context("invalid locality AGS")?;
        let exists = db
            .prepare_cached("SELECT 1 FROM gemeinde WHERE ags=?")?
            .query_row([ags], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some();
        if !exists {
            let name = v["municipality"]["name"]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(s(&v, "name"));
            let simple = name.split(',').next().unwrap().trim();
            db.prepare_cached(
                "INSERT OR IGNORE INTO kreis VALUES (?,?,?,'Kreisfreie Stadt',NULL)",
            )?
            .execute([base, &ags[..2], simple])?;
            db.prepare_cached("INSERT INTO gemeinde VALUES (?,?,?,?,?,?,'Stadtstaat',NULL)")?
                .execute(params![
                    ags,
                    format!("{base}0000{}", &ags[5..]),
                    base,
                    name,
                    simple,
                    normalize(name)
                ])?;
        }
        db.prepare_cached("INSERT OR IGNORE INTO gemeinde_plz VALUES (?,?)")?
            .execute([ags, s(&v, "postalCode")])?;
        Ok(())
    })?;
    if let Some(file) = destatis
        .map(|p| p.join("gemeinden.jsonl"))
        .filter(|p| p.is_file())
    {
        stream(&file, |v| {
            let ags = s(&v, "ags");
            db.prepare_cached("UPDATE gemeinde SET ars=? WHERE ags=?")?
                .execute([s(&v, "ars"), ags])?;
            if !s(&v, "plz").is_empty() {
                db.prepare_cached("INSERT OR IGNORE INTO gemeinde_plz SELECT ?,? WHERE EXISTS(SELECT 1 FROM gemeinde WHERE ags=?)")?.execute([ags,s(&v,"plz"),ags])?;
            }
            Ok(())
        })?
    }
    db.execute_batch("INSERT INTO place_fts(place_fts) VALUES ('rebuild')")?;
    Ok(())
}
