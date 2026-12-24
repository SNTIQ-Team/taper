//! Several units of one body for one task. The portal names the Landratsamt and its Kreissozialamt for Wohngeld, or the
//! office and the shelter it runs. The letter goes to one house, so this is no question of competence: the unit whose
//! title fits the task answers, and the others are mentioned. Units that fit alike stay side by side, as branches do.
use super::{exec, pvog_local};
use anyhow::Result;
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

/// 0 names the task, 1 its field, more says nothing or something else.
fn fit(kind: &str, title: &str) -> u8 {
    static HOUSING: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        [r"(?i)wohngeld|wogg\b", r"(?i)wohn(?:en|ung|raum)|sozial(?:e|es|amt|hilfe|leistung)|grundsicherung|lebensunterhalt", r"(?i)pflege|jugend|asyl|flüchtling|unterkunft|teilhabe|eingliederung|hauptamt|einwohner|standesamt"].map(|p| Regex::new(p).unwrap())
    });
    // A Jugendamt has many tasks, and a unit for one of them is not the office. Only the whole office wins.
    static WHOLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:kreis|stadt)?(?:jugendamt|sozialamt)\s*$").unwrap());
    match kind {
        "wohngeldstelle" => {}
        "jugendamt" | "sozialamt" => return if WHOLE.is_match(title) { 0 } else { 3 },
        _ => return pvog_local::fit(kind, title),
    }
    let [best, fair, other] = &*HOUSING;
    match (best.is_match(title), fair.is_match(title), other.is_match(title)) {
        (true, ..) => 0,
        (_, true, false) => 1,
        (_, _, false) => 3,
        _ => 4,
    }
}
/// Which offices there take an application was read place by place (reference.json), and each may be asked.
fn reviewed(kind: &str, ags: &str, ars: &str) -> bool {
    let places = &super::REF["wohngeld_roles"]["reviewed_districts"][&ags[..5]]["filing_by_territory"];
    kind == "wohngeldstelle" && [ags, &ars[..9]].iter().any(|key| places.get(key).is_some())
}
struct Unit {
    id: i64,
    title: String,
    shown: String,
    reference: String,
}
type Units = BTreeMap<(String, String, String), Vec<Unit>>;
/// By kind, area and body. Not for the AsylbLG: "Asyl" in a title can mean the Ausländerbehörde of the same Kreis, and
/// only the portal's exact service tells who pays.
fn units(db: &Connection, level: &str) -> Result<Units> {
    let mut all = Units::new();
    let mut rows = db.prepare(
        "SELECT c.kind,c.area,b.body_key,a.id,b.source_name,a.name,coalesce(c.source_ref,''),g.ars FROM competence c JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL JOIN authority_body b ON b.authority_id=a.id
         LEFT JOIN gemeinde g ON c.level='gemeinde' AND g.ags=c.area
         WHERE c.level=? AND c.rank=0 AND c.source IN ('pvog','bayernportal') AND c.conditions IS NULL
           AND c.kind IN ('wohngeldstelle','sozialamt','jugendamt','standesamt','buergeramt','gewerbeamt') ORDER BY 1,2,3,4",
    )?;
    let mut rows = rows.query([level])?;
    while let Some(r) = rows.next()? {
        let (kind, area): (String, String) = (r.get(0)?, r.get(1)?);
        if r.get::<_, Option<String>>(7)?.is_some_and(|ars| reviewed(&kind, &area, &ars)) {
            continue;
        }
        all.entry((kind, area, r.get(2)?)).or_default().push(Unit { id: r.get(3)?, title: r.get(4)?, shown: r.get(5)?, reference: r.get(6)? });
    }
    Ok(all)
}
/// Keep all departments. Drop only a bare administration where one of its
/// departments serves the same municipality. The department needs a direct
/// local service observation or the same service record explicitly naming
/// asylum benefits. An immigration or asylum-law title on its own is not enough.
fn asyl_departments(db: &Connection, left: &mut BTreeSet<i64>) -> Result<usize> {
    let mut places = BTreeSet::new();
    let mut stmt = db.prepare(
        "DELETE FROM competence WHERE rowid IN (
            SELECT c.rowid FROM competence c
            JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
            JOIN authority_body b ON b.authority_id=a.id AND b.body=a.name
            JOIN competence q ON q.area=c.area AND q.level=c.level AND q.kind=c.kind
                AND q.rank=0 AND q.source='pvog' AND q.conditions IS NULL
            JOIN authority_body y ON y.authority_id=q.authority_id AND y.body_key=b.body_key
            JOIN authority u ON u.id=q.authority_id AND u.valid_to IS NULL AND u.name<>y.body
            WHERE c.kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog') AND c.rank=0
              AND c.level='gemeinde' AND c.source='pvog' AND c.conditions IS NULL
              AND ((c.derivation LIKE 'asylblg_title_filter%' AND q.derivation LIKE 'pvog_local_service%')
                   OR (q.source_ref=c.source_ref AND q.source_ref LIKE 'L%.LB.%@%'
                       AND (u.name LIKE '%Asylbewerberleistung%' OR u.name LIKE '%Hilfen für Asylbewerber')))
         ) RETURNING authority_id,area"
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        left.insert(row.get(0)?);
        places.insert(row.get::<_, String>(1)?);
    }
    Ok(places.len())
}

/// Returns the number of places where units gave way to a better one of their body. What the Landratsamt is for its whole
/// Kreis counts for a municipality too.
pub(super) fn choose(db: &Connection, stamp: &str) -> Result<usize> {
    let (mut places, mut left) = (0, BTreeSet::new());
    for level in ["kreis", "gemeinde"] {
        let above = if level == "gemeinde" { units(db, "kreis")? } else { Units::new() };
        for ((kind, area, body), units) in &units(db, level)? {
            let of_the_kreis = above.get(&(kind.clone(), area[..5].to_owned(), body.clone())).map_or(&[][..], Vec::as_slice);
            let best = units.iter().chain(of_the_kreis).map(|u| fit(kind, &u.title)).min().unwrap_or(u8::MAX);
            let (mut kept, dropped): (Vec<&Unit>, Vec<&Unit>) = units.iter().partition(|u| fit(kind, &u.title) == best);
            kept.extend(of_the_kreis.iter().filter(|u| fit(kind, &u.title) == best));
            if best > 1 || dropped.is_empty() {
                continue;
            }
            for unit in &dropped {
                db.prepare_cached(
                    "DELETE FROM competence WHERE authority_id=?1 AND level=?5 AND area=?2 AND rank=0 AND source IN ('pvog','bayernportal')
                     AND (kind=?3 OR (kind GLOB ?6 AND coalesce(source_ref,'')=?4 AND derivation LIKE '%benefit_kind_from_register_office%'))",
                )?
                .execute(params![unit.id, area, kind, unit.reference, level, super::benefits::derived_kinds(kind)])?;
                left.insert(unit.id);
            }
            // Names that only repeat the body or the unit chosen tell the reader nothing.
            let others: BTreeSet<&str> = dropped.iter().map(|u| u.shown.as_str()).filter(|t| !kept.iter().any(|k| k.shown.contains(t))).collect();
            if !others.is_empty() {
                let text = format!("Das Verwaltungsportal nennt für diese Leistung bei derselben Verwaltung auch: {}.", others.into_iter().collect::<Vec<_>>().join("; "));
                exec(db, "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES (?,?,?,'info',?,'pvog')", &[json!(level), json!(area), json!(kind), json!(text)])?;
            }
            places += 1;
        }
    }
    places += asyl_departments(db, &mut left)?;
    super::pvog::retire_unused(db, &left.into_iter().collect::<Vec<_>>(), stamp)?;
    Ok(places)
}

#[test]
fn a_bare_body_is_not_a_second_asylum_office_where_its_department_is_confirmed() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES
            (1,'asylblg_behoerde','Landratsamt Cham','a','pvog','2026-06-10'),
            (2,'auslaenderbehoerde','Landratsamt Cham - Ausländerwesen','b','bayernportal','2026-06-11'),
            (3,'asylblg_behoerde','Gemeinde Beispiel','c','pvog','2026-06-10');
        INSERT INTO authority_body VALUES
            (1,'Landratsamt Cham','09372','Landratsamt Cham','[]','x'),
            (2,'Landratsamt Cham','09372','Landratsamt Cham - Ausländerwesen','[]','x'),
            (3,'Gemeinde Beispiel','09372112','Gemeinde Beispiel','[]','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,derivation) VALUES
            (1,'asylblg_behoerde','gemeinde','09372112',0,'pvog','LB1@1','asylblg_title_filter'),
            (1,'asylblg_behoerde','gemeinde','09372113',0,'pvog','LB1@2','asylblg_title_filter'),
            (2,'asylblg_behoerde','gemeinde','09372112',0,'pvog','LB2@1','pvog_local_service'),
            (3,'asylblg_behoerde','gemeinde','09372112',0,'pvog','LB1@1','asylblg_title_filter'),
            (1,'asylblg_aufnahme','gemeinde','09372112',0,'override','LB1@1',NULL);").unwrap();
    super::benefits::derive(&db,None).unwrap();
    choose(&db, "2026-12-23").unwrap();
    let count = |where_: &str| db.query_row(&format!("SELECT count(*) FROM competence WHERE {where_}"), [], |r|r.get::<_,i64>(0)).unwrap();
    assert_eq!(count("area='09372112' AND authority_id=1 AND kind<>'asylblg_aufnahme'"),0);
    assert_eq!(count("area='09372112' AND authority_id=1 AND kind='asylblg_aufnahme'"),1);
    assert_eq!(count("area='09372113' AND authority_id=1"),3);
    assert_eq!(count("area='09372112' AND authority_id IN (2,3)"),6);
}

#[test]
fn of_several_units_of_one_house_the_one_for_the_task_answers() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    for (ags, ars) in [("08117001", "081175001001"), ("03357001", "033570001001"), ("07132001", "071325009001"), ("09176111", "091760111111"), ("05154004", "051540004004"), ("07338019", "073385004019"), ("07137218", "071375007218")] {
        db.execute("INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES (?1,?2,substr(?1,1,5),'x','x','x')", [ags, ars]).unwrap();
    }
    let mut id = 0;
    let mut unit = |kind: &str, area: &str, key: &str, body: &str, title: &str| {
        id += 1;
        let shown = if title.is_empty() { body.to_owned() } else { format!("{body} - {title}") };
        db.execute("INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (?,'sonstige',?,'x','pvog','x')", params![id, shown]).unwrap();
        db.execute("INSERT INTO authority_body VALUES (?,?,?,?,'[]','x')", params![id, body, key, if title.is_empty() { body } else { title }]).unwrap();
        db.execute("INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref) VALUES (?,?,'gemeinde',?,0,'pvog',?)", params![id, kind, area, format!("L{id}@1")]).unwrap();
        if kind == "sozialamt" {
            db.execute("INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,derivation) VALUES (?,'sgb12_kap4','gemeinde',?,0,'pvog',?,'benefit_kind_from_register_office')", params![id, area, format!("L{id}@1")]).unwrap();
        }
    };
    unit("wohngeldstelle", "08117001", "08117", "Landratsamt Göppingen", "Kreissozialamt"); // 1
    unit("wohngeldstelle", "08117001", "08117", "Landratsamt Göppingen", ""); // 2
    // Two branches that fit alike.
    unit("wohngeldstelle", "03357001", "03357", "Landkreis Rotenburg (Wümme)", "Sozialamt - Dienststelle BRV"); // 3
    unit("wohngeldstelle", "03357001", "03357", "Landkreis Rotenburg (Wümme)", "Sozialamt - Dienststelle ROW"); // 4
    // Two bodies: a question of competence.
    unit("wohngeldstelle", "07132001", "07132", "Kreisverwaltung Altenkirchen", "Abteilung Soziales"); // 5
    unit("wohngeldstelle", "07132001", "071325009", "Verbandsgemeindeverwaltung Altenkirchen-Flammersfeld", "Wohngeld"); // 6
    // Neither says that it is the one.
    unit("wohngeldstelle", "09176111", "09176", "Landratsamt Eichstätt", "Hauptamt"); // 7
    unit("wohngeldstelle", "09176111", "09176", "Landratsamt Eichstätt", ""); // 8
    unit("sozialamt", "05154004", "05154004", "Gemeinde Bedburg-Hau", "Sozialamt"); // 9
    unit("sozialamt", "05154004", "05154004", "Gemeinde Bedburg-Hau", "Jugend und Schule"); // 10
    unit("asylblg_behoerde", "07338019", "07338", "Kreisverwaltung Rhein-Pfalz-Kreis", "(22) Asyl / Duldung / Gestattung"); // 11
    unit("asylblg_behoerde", "07338019", "07338", "Kreisverwaltung Rhein-Pfalz-Kreis", "(41) Sozialhilfe, Soziale Sonderaufgaben"); // 12
    // Both offices of the Verbandsgemeinde Vallendar take applications (reviewed).
    unit("wohngeldstelle", "07137218", "071375007", "Verbandsgemeindeverwaltung Vallendar", "Fachbereich 3 Bürgerdienste"); // 13
    unit("wohngeldstelle", "07137218", "071375007", "Verbandsgemeindeverwaltung Vallendar", "Teilbereich 3.1 Bildung, Soziales"); // 14
    // The Landratsamt stands for the village, its unit for the whole Kreis.
    unit("jugendamt", "09174111", "09174", "Landratsamt Dachau", ""); // 15
    unit("jugendamt", "09174", "09174", "Landratsamt Dachau", "SG 42 Kreisjugendamt"); // 16
    unit("jugendamt", "09174", "09174", "Landratsamt Dachau", "Beistandschaft"); // 17
    // A part of the Jugendamt does not stand for it.
    unit("jugendamt", "09178155", "09178", "Landratsamt Freising", ""); // 18
    unit("jugendamt", "09178", "09178", "Landratsamt Freising", "Sachgebiet 54 - Wirtschaftliche Jugendhilfe"); // 19
    db.execute("UPDATE competence SET level='kreis' WHERE area IN ('09174','09178')", []).unwrap();
    // A common reference need not imply a common task. The social assistance office
    // can change without cancelling the other mandate of the same unit.
    db.execute_batch("INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref,derivation)
        SELECT authority_id,'asylblg_grund',level,area,rank,source,source_ref,derivation FROM competence
        WHERE kind='sgb12_kap4' AND authority_id=10;").unwrap();
    assert_eq!(choose(&db, "2026-12-23").unwrap(), 4);
    let list = |sql: &str| db.prepare(sql).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
    assert_eq!(list("SELECT kind||' '||authority_id FROM competence ORDER BY authority_id,kind"), ["wohngeldstelle 1", "wohngeldstelle 3", "wohngeldstelle 4", "wohngeldstelle 5", "wohngeldstelle 6", "wohngeldstelle 7", "wohngeldstelle 8", "sgb12_kap4 9", "sozialamt 9", "asylblg_grund 10", "asylblg_behoerde 11", "asylblg_behoerde 12", "wohngeldstelle 13", "wohngeldstelle 14", "jugendamt 16", "jugendamt 18", "jugendamt 19"]);
    assert_eq!(list("SELECT scope_key||' '||text_de FROM caveat ORDER BY 1"), ["05154004 Das Verwaltungsportal nennt für diese Leistung bei derselben Verwaltung auch: Gemeinde Bedburg-Hau - Jugend und Schule.", "09174 Das Verwaltungsportal nennt für diese Leistung bei derselben Verwaltung auch: Landratsamt Dachau - Beistandschaft."]);
    assert_eq!(list("SELECT CAST(id AS TEXT) FROM authority WHERE valid_to IS NOT NULL ORDER BY id"), ["2", "15", "17"]);
}
