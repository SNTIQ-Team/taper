//! What the PVOG says today about the offices a built register has from it. The harvest of June grows old: units
//! are dissolved, get another mail, or hand a task to another unit. `contacts` reads every unit again, `relations`
//! asks whether it is still named for its task, and who is where it is not.
use super::{Http, Rows, local::ask, pvog::get};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sntiq_taper::ingest::pvog_local::{kinds, offices, responsible};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn open(register: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(register, OpenFlags::SQLITE_OPEN_READ_ONLY)?)
}
/// Every unit with a place that was read before `before`. One the portal does not have any more has no detail.
pub fn contacts(http: &mut Http, out: &Path, register: &Path, before: &str) -> Result<Value> {
    let units: Vec<String> = open(register)?
        .prepare(
            "SELECT DISTINCT e.value FROM authority a JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='pvog_oe'
             WHERE a.valid_to IS NULL AND a.fetched_at<? AND EXISTS (SELECT 1 FROM competence c WHERE c.authority_id=a.id) ORDER BY 1",
        )?
        .query_map([before], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ensure!(!units.is_empty(), "no unit was read before {before}");
    let mut records = Rows::new(out, "units")?;
    let mut gone = 0;
    for oe in &units {
        let record = get(http, "/v5/organisationunits/detail", &[("q", oe)])?;
        gone += usize::from(record.is_none());
        records.push(&json!({"oe_id":oe,"detail":record}))?;
        if records.count % 500 == 0 {
            eprintln!("{} {} of {} units, {gone} gone", chrono::Local::now().format("%T"), records.count, units.len());
        }
    }
    // One in thirty was gone after half a year. Half of them gone is a fault of the portal.
    ensure!(gone * 4 < units.len(), "{gone} of {} units are gone", units.len());
    Ok(json!({"units":records.finish()?,"gone":gone}))
}

struct Task {
    unit: String,
    kind: String,
    places: Vec<(String, String)>,
}
/// The first municipality of each office and task stands for the others. Where the portal does not name the office
/// there, every municipality of it is asked.
pub fn relations(http: &mut Http, out: &Path, register: &Path, wanted: &[String]) -> Result<Value> {
    ensure!(wanted.iter().all(|k| kinds().contains(&k.as_str())), "no local service is known for one of these kinds");
    let mut tasks = Vec::<Task>::new();
    let db = open(register)?;
    let mut rows = db.prepare(
        "SELECT e.value,c.kind,g.ags,g.ars FROM competence c JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
         JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='pvog_oe' JOIN gemeinde g ON g.ags=c.area
         WHERE c.source='pvog' AND c.rank=0 AND c.level='gemeinde' AND coalesce(c.derivation,'') NOT LIKE '%pvog_local_service%'
           AND coalesce(c.derivation,'') NOT LIKE '%pvog_domestic_id%' ORDER BY 2,1,3",
    )?;
    let mut rows = rows.query([])?;
    while let Some(r) = rows.next()? {
        let (unit, kind, place): (String, String, (String, String)) = (r.get(0)?, r.get(1)?, (r.get(2)?, r.get(3)?));
        if !kinds().contains(&kind.as_str()) || !(wanted.is_empty() || wanted.contains(&kind)) {
            continue;
        }
        match tasks.last_mut().filter(|t| t.unit == unit && t.kind == kind) {
            Some(task) => task.places.push(place),
            None => tasks.push(Task { unit, kind, places: vec![place] }),
        }
    }
    let mut answers = Rows::new(out, "local")?;
    let mut confirmed = Rows::new(out, "confirmed")?;
    let mut records = Rows::new(out, "units")?;
    let (mut read, mut asked) = (BTreeSet::new(), BTreeSet::new());
    let mut shared = BTreeMap::new();
    let (mut other, mut unverified) = (0, 0);
    for (n, task) in tasks.iter().enumerate() {
        let names = |units: &[Value]| units.iter().any(|u| u["oe"] == task.unit);
        for (i, (ags, ars)) in task.places.iter().enumerate() {
            let (services, units) = ask(http, ars, &task.kind, &mut shared, true, names)?;
            if names(&units) {
                // A contact can still be listed under its old number. Keep the same
                // sampling order on replay, but never refresh a mandate on that basis.
                if let Some(unit) = units.iter().find(|u| u["oe"] == task.unit && responsible(&task.kind, u)) {
                    let service = services.iter().find(|s| s["id"] == unit["service"] && s["leika"] == unit["leika"])
                        .context("missing service of a confirmed office")?;
                    confirmed.push(&json!({"oe":task.unit,"kind":task.kind,"ags":ags,"ars":ars,"service":service,"unit":unit}))?;
                } else {
                    unverified += 1;
                }
                if i == 0 {
                    break;
                }
                continue;
            }
            other += usize::from(i == 0);
            // Two offices of June in one place lead to the same answer of today.
            if !asked.insert((task.kind.clone(), ags.clone())) {
                continue;
            }
            for unit in offices(&task.kind, &units) {
                let oe = unit["oe"].as_str().context("unit without an id")?;
                if read.insert(oe.to_owned()) {
                    let record = get(http, "/v5/organisationunits/detail", &[("q", oe)])?;
                    records.push(&json!({"oe_id":oe,"detail":record.unwrap_or_else(|| json!({"title":unit["title"]}))}))?;
                }
            }
            answers.push(&json!({"ags":ags,"ars":ars,"kind":task.kind,"services":services,"units":units}))?;
        }
        if n % 500 == 499 {
            eprintln!("{} {} of {} offices and tasks, {other} answered by another", chrono::Local::now().format("%T"), n + 1, tasks.len());
        }
    }
    Ok(json!({"tasks":tasks.len(),"other":other,"confirmed":confirmed.finish()?,"unverified":unverified,"rows":answers.finish()?,"units":records.finish()?}))
}

#[test]
fn a_confirmation_records_the_service_and_ignores_contacts_and_restricted_units() {
    use super::{http::digest, read_rows};
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let register = path.join("atlas.db");
    let db = Connection::open(&register).unwrap();
    db.execute_batch("CREATE TABLE authority(id INTEGER, valid_to TEXT);
        CREATE TABLE authority_external_id(authority_id INTEGER,scheme TEXT,value TEXT);
        CREATE TABLE competence(authority_id INTEGER,kind TEXT,area TEXT,level TEXT,source TEXT,rank INTEGER,derivation TEXT);
        CREATE TABLE gemeinde(ags TEXT,ars TEXT);
        INSERT INTO gemeinde VALUES ('07140001','071405003001');").unwrap();
    let mut list = Vec::new();
    for (i, role, public, conditions) in [(1,"02",true,json!([])), (2,"03",true,json!([])),
                                         (3,"01",false,json!([])), (4,"02",true,json!([{}]))] {
        let oe = format!("L1.OE.{i}");
        db.execute("INSERT INTO authority VALUES (?,NULL)", [i]).unwrap();
        db.execute("INSERT INTO authority_external_id VALUES (?,'pvog_oe',?)", rusqlite::params![i,oe]).unwrap();
        db.execute("INSERT INTO competence VALUES (?,'asylblg_behoerde','07140001','gemeinde','pvog',0,NULL)", [i]).unwrap();
        list.push(json!({"id":oe,"title":"Leistungsstelle","role":{"code":role},"criteria":conditions,"isPublicDisplayAllowed":public}));
    }
    fs::create_dir(path.join("objects")).unwrap();
    fs::create_dir(path.join("requests")).unwrap();
    let archive = |query: &str, body: Value| {
        let url = format!("https://pvog.fitko.net/suchdienst/api/{query}");
        let data = body.to_string();
        let hash = digest(data.as_bytes());
        fs::write(path.join("objects").join(&hash),data).unwrap();
        fs::write(path.join("requests").join(format!("{}.json",digest(url.as_bytes()))),
            json!({"url":url,"status":200,"sha256":hash}).to_string()).unwrap();
    };
    archive("v3/servicedescriptions/leikaid?leikaIds=99107029017000&ars=071405003001&withOrgIds=true&size=50&page=0",
        json!({"content":[{"id":"L1.LB.1","leikakeys":["99107029017000"],"ars":["070000000000"]}],"last":true}));
    archive("v2/organisationunits/titles?ars=071405003001&lbId=L1.LB.1", json!(list));
    let mut http = Http::new(path.to_owned(), true, 0, path).unwrap();
    let summary = relations(&mut http, path, &register, &[]).unwrap();
    let rows = read_rows(path, "confirmed").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(summary["unverified"], 3);
    assert_eq!(rows[0]["oe"], "L1.OE.1");
    assert_eq!(rows[0]["ars"], "071405003001");
    assert_eq!(rows[0]["service"]["id"], "L1.LB.1");
    assert_eq!(rows[0]["unit"]["role"], "02");
}
