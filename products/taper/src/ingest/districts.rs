//! Address → Bezirk table for Berlin and Hamburg from the `districts` snapshot (see
//! acquire/districts.rs for sources and licences).
use super::*;
pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    stream(&path.join("districts.jsonl"), |r| {
        exec(db, "INSERT INTO address_district(city_ags,plz,street,hnr,bezirk) VALUES (?,?,?,?,?)",
             &[r["city_ags"].clone(), r["plz"].clone(), r["street"].clone(), r["hnr"].clone(), r["bezirk"].clone()])?;
        Ok(())
    })?;
    stream(&path.join("plz.jsonl"), |r| {
        exec(db, "INSERT INTO plz_district(city_ags,plz,bezirke) VALUES (?,?,?)",
             &[r["city_ags"].clone(), r["plz"].clone(), json!(r["bezirke"].to_string())])?;
        Ok(())
    })
}
