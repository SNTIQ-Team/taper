//! The Ausländerbehörde for a place of residence from the BAMF-NAvI of the Federal Office for Migration and
//! Refugees: one office with the body it belongs to, its address, fax and mail. It takes the place of the units
//! the PVOG named in June, "Zulassung von Kfz (Schwelm)" for seven towns or "Ausländerangelegenheiten" without a
//! town. What a Land's own portal or a reviewed entry says stays.
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const KIND: &str = "auslaenderbehoerde";
const SOURCE: &str = "bamf-navi";
const URL: &str = "https://bamf-navi.bamf.de/atlas-backend/behoerden/auslaenderbehoerden";

fn text(office: &Value, key: &str) -> Option<String> {
    let v = s(office, key).split_whitespace().collect::<Vec<_>>().join(" ");
    (!v.is_empty() && v != "-").then_some(v)
}
/// The body, then its unit: "Ennepe-Ruhr-Kreis - Ausländerbehörde".
fn name(office: &Value) -> Result<String> {
    let body = text(office, "bezeichnung").with_context(|| format!("office {} without a body", office["id"]))?;
    Ok(match text(office, "titel").filter(|unit| !body.contains(unit.as_str())) {
        Some(unit) => format!("{body} - {unit}"),
        None => body,
    })
}
fn card(db: &Connection, office: &Value, date: &str) -> Result<i64> {
    let id = office["id"].as_i64().context("office without a number")?;
    let name = name(office)?;
    let street = text(office, "strasseHsNr").with_context(|| format!("{name} without an address"))?;
    let web = text(office, "url").map(|u| if u.starts_with("http") { u } else { format!("https://{u}") });
    exec(
        db,
        "INSERT INTO authority(kind,name,name_norm,street,plz,city,phone,fax,email,web,source,source_url,fetched_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
        &[json!(KIND), json!(name), json!(crate::store::normalize(&name)), json!(street), json!(text(office, "plz")), json!(text(office, "ort")), json!(text(office, "telefon")),
          json!(text(office, "fax")), json!(text(office, "eMail")), json!(web), json!(SOURCE), json!("https://bamf-navi.bamf.de/de/Themen/Behoerden/"), json!(date)],
    )?;
    let card = db.last_insert_rowid();
    exec(db, "INSERT INTO authority_external_id VALUES (?,'bamf_navi',?)", &[json!(card), json!(id.to_string())])?;
    Ok(card)
}
/// Municipality to the area that was asked for it and its office there.
type Offices = BTreeMap<String, (String, Value)>;

/// Leaves a municipality to its own Kreis when the directory names the office of another one. Ten municipalities
/// of the former Kreis Demmin still stand there with the neighbour, fifteen years after the reform. A Kreis that
/// has given the task away as a whole (Spree-Neiße to Cottbus) has no office of its own and stays as it is.
/// § 1 Abs. 1 Nr. 3 ZuwZLVO M-V: the Landrat of the Landkreis is the Ausländerbehörde.
fn own_kreis(offices: &mut Offices) {
    let number = |office: &Value| office["id"].as_i64().unwrap_or_default();
    let mut served: BTreeMap<String, BTreeMap<i64, (usize, Value)>> = BTreeMap::new();
    for (ags, (_, office)) in offices.iter() {
        served.entry(ags[..5].to_owned()).or_default().entry(number(office)).or_insert((0, office.clone())).0 += 1;
    }
    let main: BTreeMap<String, Value> = served
        .into_iter()
        .filter_map(|(kreis, by)| by.into_values().max_by_key(|(places, _)| *places).map(|(_, office)| (kreis, office)))
        .collect();
    for (ags, entry) in offices.iter_mut() {
        let (kreis, id) = (&ags[..5], number(&entry.1));
        if number(&main[kreis]) != id && main.values().any(|other| number(other) == id) {
            *entry = (kreis.to_owned(), main[kreis].clone());
        }
    }
}
pub(super) fn load(db: &Connection, path: &Path, stamp: &str) -> Result<()> {
    let date = day(path)?;
    verified(path, SOURCE, &["offices.jsonl", "http-requests.jsonl"])?;
    // Only rows with one office count. A district with several is followed by the rows of its parts.
    let mut offices = Offices::new();
    stream(&path.join("offices.jsonl"), |r| {
        if let [one] = r["offices"].as_array().context("missing offices")?.as_slice() {
            for ags in r["for"].as_array().context("missing municipalities")? {
                offices.insert(string(ags).to_owned(), (s(&r, "area").to_owned(), one.clone()));
            }
        }
        Ok(())
    })?;
    own_kreis(&mut offices);
    let places: Vec<String> = db
        .prepare(
            "WITH known AS (SELECT c.level,c.area FROM competence c JOIN authority a ON a.id=c.authority_id
                            WHERE c.kind=?1 AND c.rank=0 AND a.valid_to IS NULL AND c.source<>'pvog')
             SELECT ags FROM gemeinde
             WHERE coalesce(kind,'') NOT LIKE '%(unbewohnt)%' AND ags NOT IN (SELECT area FROM known WHERE level='gemeinde')
               AND kreis_ags NOT IN (SELECT area FROM known WHERE level='kreis') ORDER BY ags",
        )?
        .query_map([KIND], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let (mut cards, mut replaced) = (HashMap::new(), BTreeSet::new());
    for ags in places {
        let Some((area, office)) = offices.get(&ags) else {
            continue;
        };
        let number = office["id"].as_i64().unwrap_or_default();
        let id = match cards.get(&number) {
            Some(id) => *id,
            None => {
                let id = card(db, office, date)?;
                cards.insert(number, id);
                id
            }
        };
        let old = "kind=? AND level='gemeinde' AND area=? AND rank=0 AND source='pvog'";
        for row in db.prepare_cached(&format!("SELECT authority_id FROM competence WHERE {old}"))?.query_map([KIND, &ags], |r| r.get::<_, i64>(0))? {
            replaced.insert(row?);
        }
        exec(db, &format!("DELETE FROM competence WHERE {old}"), &[json!(KIND), json!(ags)])?;
        pvog::add_assignment(
            db,
            id,
            KIND,
            "gemeinde",
            &ags,
            0,
            pvog::AssignmentSource { name: SOURCE, date, reference: &format!("{number}@{area}"), url: &format!("{URL}?ags={area}"), derivation: None },
        )?;
    }
    // A reviewed entry can lack an address (Berlin, Kreis Kleve). It takes the one the directory has for the
    // same body, known by its last word: "Kreis Kleve" is the "Kreisverwaltung Kleve" there.
    let bare: Vec<(i64, String, String)> = db
        .prepare(
            "SELECT a.id,a.name,c.area FROM competence c JOIN authority a ON a.id=c.authority_id
             WHERE c.kind=? AND c.rank=0 AND c.level='gemeinde' AND a.valid_to IS NULL AND a.street IS NULL AND a.postal_address IS NULL",
        )?
        .query_map([KIND], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, name, ags) in bare {
        if let Some((_, office)) = offices.get(&ags)
            && text(office, "bezeichnung").is_some_and(|body| body.split(' ').next_back().is_some_and(|place| name.contains(place)))
        {
            exec(
                db,
                "UPDATE authority SET street=?,plz=?,city=?,phone=coalesce(phone,?),fax=coalesce(fax,?),email=coalesce(email,?) WHERE id=?",
                &[json!(text(office, "strasseHsNr")), json!(text(office, "plz")), json!(text(office, "ort")), json!(text(office, "telefon")), json!(text(office, "fax")), json!(text(office, "eMail")), json!(id)],
            )?;
        }
    }
    pvog::retire_unused(db, &replaced.into_iter().collect::<Vec<_>>(), stamp)
}

#[test]
fn the_office_of_the_place_of_residence_replaces_what_the_portal_named_first() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
            ('05954024','059540024024','05954','Schwelm','Schwelm','schwelm'),('05954036','059540036036','05954','Witten','Witten','witten'),
            ('03153019','031530019019','03153','Langelsheim','Langelsheim','langelsheim'),('09177117','091770117117','09177','Erding','Erding','erding'),
            ('05154036','051540036036','05154','Kleve','Kleve','kleve'),('07999001','079990001001','07999','Nirgendwo','Nirgendwo','nirgendwo'),
            ('11000000','110000000000','11000','Berlin, Stadt','Berlin','berlin');
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (1,'auslaenderbehoerde','Zulassung von Kfz (Schwelm)','x','pvog','x'),
            (2,'auslaenderbehoerde','Landratsamt Erding - SG 31-3','x','bayernportal','x'),(3,'auslaenderbehoerde','Kreis Kleve','x','override','x'),
            (4,'auslaenderbehoerde','Ausländeramt','x','pvog','x'),(5,'sonstige','Ordnungsamt','x','pvog','x'),
            (6,'auslaenderbehoerde','Landesamt für Einwanderung (LEA) Berlin','x','override','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (1,'auslaenderbehoerde','gemeinde','05954024',0,'pvog'),
            (2,'auslaenderbehoerde','kreis','09177',0,'bayernportal'),(3,'auslaenderbehoerde','gemeinde','05154036',0,'override'),
            (4,'auslaenderbehoerde','gemeinde','07999001',0,'pvog'),(5,'auslaenderbehoerde','gemeinde','05954036',0,'pvog'),(5,'gewerbeamt','gemeinde','05954036',0,'pvog'),
            (6,'auslaenderbehoerde','gemeinde','11000000',0,'override');").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("2026-12-23");
    fs::create_dir(&path).unwrap();
    let office = |id: i64, body: &str, unit: &str, plz: &str| json!({"id":id,"bezeichnung":body,"titel":unit,"strasseHsNr":"Rheinische Str.  41","plz":plz,"ort":"Schwelm","telefon":"02336/93-0","fax":"-","eMail":"abh@example.org","url":"-","adrZusatz":null});
    let (district, witten) = (office(46800, "Ennepe-Ruhr-Kreis", "Ausländerbehörde", "58332"), office(464005, "Stadt Witten", "Ausländerbehörde", "58452"));
    let rows = [
        json!({"area":"05954","for":["05954024","05954036"],"offices":[witten, district]}), json!({"area":"05954024","for":["05954024"],"offices":[district]}), json!({"area":"05954036","for":["05954036"],"offices":[witten]}),
        json!({"area":"03153","for":["03153019"],"offices":[office(431008, "Landkreis  Goslar", "Landkreis Goslar", "38640")]}),
        json!({"area":"09177","for":["09177117"],"offices":[office(122005, "Landratsamt Erding", "Ausländerbehörde", "85435")]}),
        json!({"area":"05154","for":["05154036"],"offices":[office(9, "Kreisverwaltung Kleve", "Ausländerbehörde", "47533")]}), json!({"area":"07999","for":["07999001"],"offices":[]}),
        json!({"area":"11000","for":["11000000"],"offices":[office(299002, "Landesamt für Einwanderung", "Ausländerbehörde", "13353")]}),
    ];
    fs::write(path.join("offices.jsonl"), rows.map(|r| r.to_string()).join("\n")).unwrap();
    fs::write(path.join("http-requests.jsonl"), "").unwrap();
    write_receipt(&path, SOURCE);
    load(&db, &path, "2026-12-23").unwrap();
    let list = |sql: &str| -> Vec<String> { db.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap() };
    assert_eq!(list("SELECT c.area||' '||a.name||' '||c.source FROM competence c JOIN authority a ON a.id=c.authority_id WHERE c.kind='auslaenderbehoerde' ORDER BY 1"), [
        "03153019 Landkreis Goslar bamf-navi", "05154036 Kreis Kleve override", "05954024 Ennepe-Ruhr-Kreis - Ausländerbehörde bamf-navi",
        "05954036 Stadt Witten - Ausländerbehörde bamf-navi", "07999001 Ausländeramt pvog", "09177 Landratsamt Erding - SG 31-3 bayernportal",
        "11000000 Landesamt für Einwanderung (LEA) Berlin override",
    ]);
    // A reviewed entry without an address has that of the same body now.
    assert_eq!(list("SELECT street||'|'||plz||'|'||email FROM authority WHERE id IN (3,6) ORDER BY id"), ["Rheinische Str. 41|47533|abh@example.org", "Rheinische Str. 41|13353|abh@example.org"]);
    assert_eq!(list("SELECT street||'|'||plz||'|'||city||'|'||phone||'|'||coalesce(fax,'')||'|'||email||'|'||coalesce(web,'') FROM authority WHERE name LIKE 'Ennepe%'"), ["Rheinische Str. 41|58332|Schwelm|02336/93-0||abh@example.org|"]);
    // The unit without a place is closed, the one that serves another kind there stays.
    assert_eq!(list("SELECT name FROM authority WHERE valid_to IS NOT NULL"), ["Zulassung von Kfz (Schwelm)"]);
}

/// Since 4 September 2011 Jarmen belongs to Vorpommern-Greifswald. The directory still sends it to the
/// neighbour that took over the rest of its old Kreis. Spree-Neiße has given the task to the city of Cottbus.
#[test]
fn a_neighbouring_kreis_does_not_answer_for_a_municipality() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
            ('13075054','130755554054','13075','Jarmen','Jarmen','jarmen'),('13075039','130750039039','13075','Greifswald','Greifswald','greifswald'),('13075005','130750005005','13075','Anklam','Anklam','anklam'),
            ('13071110','130710110110','13071','Neustrelitz','Neustrelitz','neustrelitz'),('12071044','120715102044','12071','Döbern','Döbern','doebern'),('12052000','120520000000','12052','Cottbus','Cottbus','cottbus');").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("2026-12-23");
    fs::create_dir(&path).unwrap();
    let office = |id: i64, body: &str| json!({"id":id,"bezeichnung":body,"titel":"Ausländerbehörde","strasseHsNr":"Feldstr. 85a","plz":"17489","ort":"Greifswald"});
    let (own, neighbour, cottbus) = (office(691007, "LK Vorpommern-Greifswald"), office(714003, "LK Mecklenburgische Seenplatte"), office(754007, "Stadt Cottbus"));
    let rows = [
        json!({"area":"13075","for":["13075005","13075039","13075054"],"offices":[neighbour, own]}), json!({"area":"130755554","for":["13075054"],"offices":[neighbour]}),
        json!({"area":"130750039","for":["13075039"],"offices":[own]}), json!({"area":"130750005","for":["13075005"],"offices":[own]}), json!({"area":"13071","for":["13071110"],"offices":[neighbour]}),
        json!({"area":"12071","for":["12071044"],"offices":[cottbus]}), json!({"area":"12052","for":["12052000"],"offices":[cottbus]}),
    ];
    fs::write(path.join("offices.jsonl"), rows.map(|r| r.to_string()).join("\n")).unwrap();
    fs::write(path.join("http-requests.jsonl"), "").unwrap();
    write_receipt(&path, SOURCE);
    load(&db, &path, "2026-12-23").unwrap();
    let rows: Vec<String> = db.prepare("SELECT c.area||' '||a.name||' '||c.source_ref FROM competence c JOIN authority a ON a.id=c.authority_id ORDER BY 1").unwrap()
        .query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(rows, [
        "12052000 Stadt Cottbus - Ausländerbehörde 754007@12052", "12071044 Stadt Cottbus - Ausländerbehörde 754007@12071", "13071110 LK Mecklenburgische Seenplatte - Ausländerbehörde 714003@13071",
        "13075005 LK Vorpommern-Greifswald - Ausländerbehörde 691007@130750005", "13075039 LK Vorpommern-Greifswald - Ausländerbehörde 691007@130750039", "13075054 LK Vorpommern-Greifswald - Ausländerbehörde 691007@13075",
    ]);
}
