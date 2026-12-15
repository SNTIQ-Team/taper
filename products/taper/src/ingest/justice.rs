use super::*;
use crate::store::normalize;
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;
const SOURCE: &str = "https://www.justizadressen.nrw.de/de/justiz/gericht";
pub(super) fn kind(name: &str, extra: bool) -> &'static str {
    let name = name.to_lowercase();
    for labels in if extra {
        &["extra_court_names", "court_names"][..]
    } else {
        &["court_names"][..]
    } {
        for pair in REF[*labels].as_array().unwrap() {
            if name.contains(string(&pair[0])) {
                return string(&pair[1]);
            }
        }
    }
    if extra {
        "sonstiges_gericht"
    } else {
        "justizbehoerde"
    }
}
pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    let pieces = super::pieces(path, "pchains")?;
    if pieces.is_empty() {
        return Ok(());
    }
    let date = day(path)?;
    stream(&path.join("places.jsonl"), |v| {
        let postal = s(&v, "plz");
        let norm = normalize(s(&v, "ort"));
        let ags:Option<String>=db.prepare_cached("SELECT g.ags FROM gemeinde g JOIN gemeinde_plz gp ON gp.ags=g.ags WHERE gp.plz=? AND g.name_norm=?")?.query_row([postal,&norm],|r|r.get(0)).optional()?;
        exec(
            db,
            "INSERT OR REPLACE INTO jz_place VALUES (?,?,?,?,?,?,?)",
            &[
                v["plz"].clone(),
                v["ortk"].clone(),
                v["ort"].clone(),
                json!(norm),
                v["gs_key"].clone(),
                v["gebm"].clone(),
                json!(ags),
            ],
        )?;
        Ok(())
    })?;
    let mut ids: HashMap<(String, String), i64> = HashMap::new();
    for file in pieces {
        stream(&file, |v| {
            let mut positions = [0, 0];
            for card in v["cards"].as_array().context("missing court chain cards")? {
                let xj = s(card, "xjustiz_id");
                let name = s(card, "name");
                let key = (xj.to_owned(), name.to_owned());
                let aid = if let Some(id) = ids.get(&key) {
                    *id
                } else {
                    let mut params = vec![
                        json!(kind(name, false)),
                        json!(name),
                        json!(normalize(name)),
                        card["address"].clone(),
                    ];
                    for k in ["postal_address", "phone", "fax", "email", "web", "erv_note"] {
                        params.push(card[k].clone());
                    }
                    params.extend([json!(SOURCE), json!(date)]);
                    exec(
                        db,
                        "INSERT INTO authority (kind,name,name_norm,street,plz,city,postal_address,phone,fax,email,web,erv_note,source,source_url,fetched_at) VALUES (?,?,?,?,NULL,NULL,?,?,?,?,?,?,'justizadressen',?,?)",
                        &params,
                    )?;
                    let id = db.last_insert_rowid();
                    ids.insert(key, id);
                    if !xj.is_empty() {
                        db.prepare_cached(
                            "INSERT OR IGNORE INTO authority_external_id VALUES (?,'xjustiz',?)",
                        )?
                        .execute(params![id, xj])?;
                    }
                    id
                };
                let role = s(card, "role");
                let idx = match role {
                    "court" => 0,
                    "prosecution" => 1,
                    _ => bail!("unexpected role {role}"),
                };
                positions[idx] += 1;
                exec(
                    db,
                    "INSERT OR REPLACE INTO court_chain VALUES (?,?,?,?,?,?,?)",
                    &[
                        v["plz"].clone(),
                        v["ortk"].clone(),
                        v["matter"].clone(),
                        json!(positions[idx]),
                        json!(aid),
                        json!(role),
                        card["note"].clone(),
                    ],
                )?;
            }
            Ok(())
        })?
    }
    let mut stmt=db.prepare("SELECT plz,ortk,matter,authority_id FROM court_chain WHERE role='court' ORDER BY plz,ortk,matter,position")?;
    let mut rows = stmt.query([])?;
    let mut previous = None;
    while let Some(row) = rows.next()? {
        let key: (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let id: i64 = row.get(3)?;
        if let Some((last, lower)) = &previous
            && last == &key
        {
            db.prepare_cached("INSERT OR IGNORE INTO authority_edge (from_authority,to_authority,relation,matter,note,delta,trust,source,source_url) VALUES (?,?,'appeal',?,?,1.0,0.95,'justizadressen',?)")?.execute(params![lower,id,&key.2,format!("derived:{}|{}",key.0,key.1),SOURCE])?;
        }
        previous = Some((key, id));
    }
    for matter in REF["core_matters"].as_array().unwrap() {
        let matter = string(matter);
        let mut stmt=db.prepare("SELECT jp.plz,jp.ortk,jp.ort FROM jz_place jp WHERE NOT EXISTS (SELECT 1 FROM court_chain cc WHERE cc.plz=jp.plz AND cc.ortk=jp.ortk AND cc.matter=? AND cc.role='court' AND cc.position=1)")?;
        for r in stmt.query_map([matter], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (zip, key, name) = r?;
            let message = format!(
                "Das Orts- und Gerichtsverzeichnis lieferte für '{matter}' in {zip} {name} kein Ergebnis. Zuständiges Gericht bitte direkt beim Justizportal erfragen."
            );
            db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('jz_place',?,?,'warn',?,'justizadressen')")?.execute(params![format!("{zip}|{key}"),matter,message])?;
        }
    }
    for file in super::pieces(path, "hinweise")? {
        stream(&file, |v| {
            let scope = ["plz", "rep_plz", "gs_key"]
                .into_iter()
                .find_map(|k| v[k].as_str().filter(|v| !v.is_empty()));
            db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('plz',?,?,'warn',?,'justizadressen')")?.execute(params![scope,s(&v,"matter"),s(&v,"text")])?;
            Ok(())
        })?
    }
    Ok(())
}
