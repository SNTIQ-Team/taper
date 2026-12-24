use super::*;
use crate::store::normalize;
use indexmap::IndexMap;
use regex::Regex;
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn rules(key: &str) -> Regex {
    Regex::new(&format!("(?i){}", REF[key].as_str().unwrap())).unwrap()
}
static ASYL_CORE: LazyLock<Regex> = LazyLock::new(|| rules("asyl_core"));
static ASYL_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    let rule = REF["asyl_noise"]
        .as_str()
        .unwrap()
        .replace("senioren(?!.*asyl)|", "");
    Regex::new(&format!("(?i){rule}")).unwrap()
});
fn noisy(title: &str) -> bool {
    ASYL_NOISE.is_match(title)
        || title.to_lowercase().lines().any(|line| {
            line.rsplit_once("senioren")
                .is_some_and(|(_, after)| !after.contains("asyl"))
        })
}
static ASYL_HIGHER: LazyLock<Regex> = LazyLock::new(|| rules("asyl_ober"));
static XII: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bSGB[\s-]*(?:XII|12)\b").unwrap());
static II: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\bJob[\s-]*center\b|\bSGB[\s-]*(?:II|2)\b|\b(?:XII|12)\s*(?:/|und|&)\s*(?:II|2)\b",
    )
    .unwrap()
});
// PVOG also returns federal web services as organisation units. A match for
// "Arbeit" in a portal's name does not make it the local Jobcenter.
static REMOTE_SERVICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:dienststellenfinder|service[- ]?bereich auf der internetseite|arbeitgeber[- ]?hotline|arbeitnehmer[- ]?hotline|servicetelefon)\b").unwrap()
});
pub fn excludes_jobcenter(name: &str) -> bool {
    REMOTE_SERVICE.is_match(name) || (XII.is_match(name) && !II.is_match(name))
}

// The June feed stored the service ID, but not the LeiKa key. Use the
// separately checked ID → key crosswalk only for that particular feed.
// The same service title has a distinct older LeiKa key in Sachsen.
static JOB_SERVICES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("jobcenter_services.json")).unwrap());
pub fn jobcenter_service(ags: &str, service: &str, key: &str) -> bool {
    key == "99107108017000" || (key == "99107066017000"
        && ags.starts_with("14") && service == "L100009.LB.6000317-99107066017000")
}
fn verified_jobcenter(row: &Value, snapshot: &str) -> bool {
    let service = s(row, "lb_id");
    let key = if row.get("leika").is_some() {
        if !matches!(s(row,"role"),"01"|"02") {
            return false;
        }
        s(row, "leika")
    } else if JOB_SERVICES["snapshot"] == snapshot {
        s(&JOB_SERVICES["services"][service],"key")
    } else {
        return false;
    };
    jobcenter_service(s(row,"ags"), service, key)
}

static COURT_HELP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:amtsgericht\b|adressdatenbank\b.*gerichtssuche|ihr zuständiges (?:amts)?gericht finden sie\b)").unwrap()
});

/// Bodies above the districts. The districts and the independent cities are the local office for social
/// assistance (§ 3 Abs. 2, § 97 Abs. 1 SGB XII); these decide about single benefits that Land law names.
/// The benefit routes leave out the same (NOT_LOCAL in gen/gen_benefits.py).
static ABOVE_DISTRICTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)Landschaftsverband|Landeswohlfahrtsverband|Kommunaler Sozialverband|Kommunalverband für Jugend|Landesamt\b|Ministerium|Landesverwaltungsamt|Senatsverwaltung|^Bezirk\s|Regierungspräsidium").unwrap()
});
pub(super) fn above_districts(name: &str) -> bool {
    ABOVE_DISTRICTS.is_match(name)
}
static LAND_WELFARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Landschaftsverband|Landesamt für Soziales").unwrap());

/// The chambers and the tax office only get the data of a Gewerbeanzeige from the authority (§ 14 Abs. 8
/// GewO), the one-stop shop passes one on (§ 6b Abs. 1 GewO). PVOG names them for the same service.
static TRADE_DATA_RECIPIENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Handwerkskammer|Handelskammer|\bIHK\b|^Finanzamt\b").unwrap());
static ONE_STOP_SHOP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Einheitliche[rn]?\s+Ansprechpartner").unwrap());
pub(super) fn one_stop_shop(name: &str) -> bool {
    ONE_STOP_SHOP.is_match(name) && !name.to_lowercase().contains("gewerbe")
}

/// A PVOG result says who handles a *particular service*. A description
/// mentioning a benefit or the word Aufenthalt is not evidence that the
/// listed institution is the local office for all matters of that kind.
/// Apply identical checks on freshly harvested and previously saved rows.
pub fn excludes_local_unit(kind: &str, name: &str, service: &str) -> bool {
    let name = name.trim();
    if kind == "jobcenter" {
        return excludes_jobcenter(name);
    }
    if REMOTE_SERVICE.is_match(name) {
        return true;
    }
    match kind {
        "buergeramt" => service == "B100019.LB.102241587"
            || name.starts_with("Auslandsvertretungen des Bundes"),
        "jugendamt" | "gewerbeamt" if COURT_HELP.is_match(name) => true,
        "gewerbeamt" => TRADE_DATA_RECIPIENT.is_match(name)
            || one_stop_shop(name),
        "jugendamt" => {
            // Social assistance and municipal registrars are not the
            // youth welfare offices in the reviewed local directories.
            (service == "L100039.LB.8936301"
                && (name.contains("Sozialamt")
                    || name == "Stadt Frankenthal (Pfalz) - Abteilung Soziales"
                    || name.starts_with("Verbandsgemeinde ")
                    || name == "Gemeinde Limburgerhof"))
                || (service == "L100002.LB.121417823" && name == "Stadt Rees - Standesamt")
        }
        "auslaenderbehoerde" => {
            service.starts_with("B100019.LB.")
                || name.starts_with("EURAXESS Deutschland")
                || name.contains("Zentralstelle Fachkräfteeinwanderung Nordrhein-Westfalen")
                || (service == "L100002.LB.121309876" && name.starts_with("Ministerium für "))
                || (service == "L100002.LB.121322749" && name == "Stadt Rees - Abteilung 50-3 - Soziales")
                || LAND_WELFARE.is_match(name)
        }
        // State reception and benefits in kind have a separate route. In
        // Bavaria the authority for cash benefits is local (§ 14 DVAsyl).
        "asylblg_behoerde" => (service == "L100040.LB.12280162" && name == "Bundesagentur für Arbeit")
            || LAND_WELFARE.is_match(name) || ABOVE_DISTRICTS.is_match(name)
            || name.starts_with("Regierung v") || name.starts_with("Regierung der "),
        "sozialamt" => name == "GKV-Spitzenverband" || ABOVE_DISTRICTS.is_match(name),
        _ => false,
    }
}

/// Titles of units for another task among the hits of June, and the words that speak for the kind all the same.
static DOUBTFUL: LazyLock<Vec<(&str, Regex, Regex)>> = LazyLock::new(|| {
    let rx = |s: &str| Regex::new(&format!("(?i){s}")).unwrap();
    vec![
        (
            "asylblg_behoerde",
            rx(r"jugend|kinder|\bkitas?\b|tagespflege|pflege\b|teilhabe|betreuungsstelle|wohngeld|bafög|ausbildungsförd|unterhalt|elternbeitr|standesamt|gewerbe|bußgeld|verkehr|ordnung|\bbau|umwelt|schul|- fachbereich arbeit$|^regierung v"),
            rx(r"asyl|flücht|migration|zuwander|integration|sozialamt|sozial- und jugend|soziales|sozialhilfe|soziale (?:hilfe|leistung|sicherung|angelegenheit)|sozialwesen|grundsicherung|lebensunterhalt|ausländer"),
        ),
        (
            "jugendamt",
            rx(r"unterhalt|elterngeld|bafög|kindertag|tagespflege|sportförd|standes|gesundheit|finanz|wirtschaftliche hilfe|besondere soziale leistung|ordnung|bürgerdienste|jobcenter|10\.2 fachdienst|digitale anträge|^sozialdienst$|^gemeinde |^stadtverwaltung bad orb"),
            rx(r"jugend|beistand|vormund|soziale dienste"),
        ),
        (
            "buergeramt",
            rx(r"finanzen|kämmerei|^gewerbe$|unfallversicherung|schulamt|datenschutz|jugendamt|sozialwesen|führerschein|kfz-zulassung|^(?:kreisverwaltung|landratsamt|landkreis|kreis)\b"),
            rx(r"bürger|melde|einwohner|stadtbüro"),
        ),
        ("standesamt", rx(r"datenschutz|personalwesen|personalamt|sozialwesen|finanzen|bauverwaltung|amtsblatt"), rx(r"standesamt|personenstand|bürger|melde|ordnung")),
    ]
});
/// Whether a unit that a search by words found belongs to another task than the kind.
fn doubtful_hit(kind: &str, name: &str) -> bool {
    DOUBTFUL.iter().any(|(k, other, own)| *k == kind && other.is_match(name) && (!own.is_match(name) || kind == "asylblg_behoerde" && name.starts_with("Regierung v")))
}

/// Takes back what a search by words gave to an office of another task, with the benefits that follow from it.
/// Called after all cards of the earlier steps, so that those keep their numbers.
pub(super) fn remove_doubtful_hits(db: &Connection, stamp: &str) -> Result<()> {
    let hits: Vec<(i64, String, String)> = db
        .prepare(
            "SELECT DISTINCT c.authority_id,c.kind,a.name FROM competence c JOIN authority a ON a.id=c.authority_id
             WHERE c.source='pvog' AND c.level='gemeinde' AND c.rank=0 AND a.valid_to IS NULL AND coalesce(c.derivation,'') NOT LIKE 'pvog_local_service%' ORDER BY 1,2",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, kind, name) in hits {
        if !doubtful_hit(&kind, &name) {
            continue;
        }
        let also = if kind == "asylblg_behoerde" { "asylblg_%" } else { kind.as_str() };
        db.prepare_cached("DELETE FROM competence WHERE authority_id=? AND (kind=? OR kind LIKE ?) AND source='pvog' AND level='gemeinde' AND rank=0")?
            .execute(params![id, kind, also])?;
        retire_unused(db, &[id], stamp)?;
    }
    Ok(())
}

/// Takes back the places a card has by an unrelated service and closes a card left without any. Returns
/// the bodies above the districts among them, still open: the benefit routes, which come later, can name
/// one for what it does decide. `retire_unused` closes the others then.
pub(super) fn remove_unrelated_services(db: &Connection, stamp: &str) -> Result<Vec<i64>> {
    let mut invalid = Vec::new();
    {
        let mut stmt = db.prepare(
            "SELECT DISTINCT c.authority_id,c.kind,a.name,
                    coalesce(substr(c.source_ref,1,instr(c.source_ref,'@')-1),''),
                    coalesce(c.derivation,'') LIKE 'unverified_jobcenter_service%'
             FROM competence c JOIN authority a ON a.id=c.authority_id
             WHERE c.source='pvog' AND c.level='gemeinde' AND c.rank=0
               AND a.valid_to IS NULL",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let kind: String = row.get(1)?;
            let name: String = row.get(2)?;
            let service: String = row.get(3)?;
            if row.get::<_,bool>(4)? || excludes_local_unit(&kind, &name, &service) {
                invalid.push((id, kind, service));
            }
        }
    }
    let (mut affected, mut above) = (BTreeSet::new(), Vec::new());
    for (id, kind, service) in invalid {
        db.prepare_cached("DELETE FROM competence WHERE authority_id=? AND kind=? AND level='gemeinde'
                           AND rank=0 AND source='pvog'
                           AND coalesce(substr(source_ref,1,instr(source_ref,'@')-1),'')=?")?
            .execute(params![id,kind,service])?;
        affected.insert(id);
    }
    for id in affected {
        // The BA pass attaches a provider identifier based on provisional
        // assignments. Do not retain it after rejecting the last Jobcenter
        // relation, even if a different service keeps this office active.
        let jobcenter = db.prepare_cached(
            "SELECT 1 FROM competence WHERE authority_id=? AND kind='jobcenter' AND rank=0"
        )?.exists([id])?;
        if !jobcenter && db.prepare_cached(
            "DELETE FROM authority_external_id WHERE authority_id=? AND scheme='ba_traeger'
             AND EXISTS (SELECT 1 FROM authority a WHERE a.id=? AND a.source='pvog')"
        )?.execute([id,id])? > 0 {
            db.prepare_cached("UPDATE authority SET legal_form=NULL WHERE id=?")?.execute([id])?;
        }
        let name: String = db.query_row("SELECT name FROM authority WHERE id=?", [id], |r| r.get(0))?;
        if ABOVE_DISTRICTS.is_match(&name) {
            above.push(id);
        } else {
            retire_unused(db, &[id], stamp)?;
        }
    }
    Ok(above)
}
/// The title filter infers a link only when a local AsylbLG office and a
/// higher-level authority were returned together. Later service corrections
/// can withdraw that office's last local AsylbLG assignment. A different
/// service still on the same card does not support this inference.
pub(super) fn prune_asyl_edges(db: &Connection, stamp: &str) -> Result<()> {
    let mut ids = BTreeSet::new();
    {
        let mut stmt = db.prepare(
            "DELETE FROM authority_edge AS e WHERE e.source='pvog'
             AND e.source_url='https://pvog.fitko.net/suchdienst/api'
             AND e.relation='supervision' AND e.matter IS NULL
             AND e.note='asylblg: übergeordnete Behörde'
             AND NOT EXISTS (SELECT 1 FROM competence c
                WHERE c.authority_id=e.from_authority AND c.kind='asylblg_behoerde' AND c.rank=0)
             RETURNING from_authority,to_authority",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            ids.insert(row.get::<_, i64>(0)?);
            ids.insert(row.get::<_, i64>(1)?);
        }
    }
    retire_unused(db, &ids.into_iter().collect::<Vec<_>>(), stamp)
}

/// Closes the PVOG cards that nothing in the register names any more.
pub(super) fn retire_unused(db: &Connection, ids: &[i64], stamp: &str) -> Result<()> {
    for id in ids {
        db.prepare_cached("UPDATE authority SET valid_to=?1 WHERE id=?2 AND source='pvog'
                      AND NOT EXISTS (SELECT 1 FROM competence WHERE authority_id=?2)
                      AND NOT EXISTS (SELECT 1 FROM court_chain WHERE authority_id=?2)
                      AND NOT EXISTS (SELECT 1 FROM authority_edge WHERE from_authority=?2 OR to_authority=?2)")?
            .execute(params![stamp,id])?;
    }
    Ok(())
}

/// Dresden had the Kommunaler Sozialverband as its Sozialamt, Düsseldorf the Landschaftsverband. The
/// first has no place then and is closed, the second keeps the one a benefit rule gives it.
#[test]
fn a_body_above_the_districts_keeps_only_what_a_benefit_rule_gives_it() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES
            (1,'sozialamt','Kommunaler Sozialverband Sachsen (KSV)','x','pvog','x'), (2,'sozialamt','Landschaftsverband Rheinland','x','pvog','x'),
            (3,'sozialamt','Sozialamt','x','pvog','x'), (4,'sozialamt','GKV-Spitzenverband','x','pvog','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref) VALUES
            (1,'sozialamt','gemeinde','14612000',0,'pvog','a@1'), (2,'sozialamt','gemeinde','05111000',0,'pvog','b@1'),
            (3,'sozialamt','gemeinde','05112000',0,'pvog','b@2'), (4,'sozialamt','gemeinde','05113000',0,'pvog','c@1');").unwrap();
    let open = || db.prepare("SELECT id FROM authority WHERE valid_to IS NULL ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<Vec<i64>>>().unwrap();
    let above = remove_unrelated_services(&db, "2026-12-23").unwrap();
    assert_eq!((above.clone(), open()), (vec![1, 2], vec![1, 2, 3]));
    db.execute("INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (2,'sgb12_ueberortlich','kreis','05111',0,'override')", []).unwrap();
    retire_unused(&db, &above, "2026-12-23").unwrap();
    assert_eq!(open(), [2, 3]);
    let left: Vec<(i64, String)> = db.prepare("SELECT authority_id,area FROM competence WHERE kind='sozialamt'").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    assert_eq!(left, [(3, "05112000".to_owned())]);
}

#[test]
fn match_the_service_instead_of_the_word_arbeit() {
    let legacy = json!({"ags":"01057001","lb_id":"L100012.LB.230033211","oe_title":"Abteilung Kindertagesbetreuung und Jugendarbeit"});
    let mut verified = json!({"ags":"01057001","lb_id":"L100012.LB.8936246"});
    assert!(!verified_jobcenter(&legacy,"2026-06-10"));
    assert!(verified_jobcenter(&verified,"2026-06-10"));
    assert!(!verified_jobcenter(&verified,"2026-12-21"));
    verified["leika"]=json!("99107108017000");
    verified["role"]=json!("01");
    assert!(verified_jobcenter(&verified,"2026-12-21"));
    verified["role"]=json!("03");
    assert!(!verified_jobcenter(&verified,"2026-12-21"));
    verified["role"]=json!("02");
    verified["leika"]=json!("99107007149000");
    assert!(!verified_jobcenter(&verified,"2026-06-10"));
    assert!(jobcenter_service("14521010","L100009.LB.6000317-99107066017000","99107066017000"));
    assert!(!jobcenter_service("01057001","L100009.LB.6000317-99107066017000","99107066017000"));
}

#[test]
fn narrow_service_hits_are_not_general_authorities() {
    for (kind, name, service) in [
        ("jugendamt", "Adressdatenbank deutschlandweite Orts- und Gerichtssuche", ""),
        ("jugendamt", "Ihr zuständiges Gericht finden Sie im Justizportal", ""),
        ("gewerbeamt", "Amtsgericht Neuruppin", ""),
        ("buergeramt", "Auslandsvertretungen des Bundes - Botschaft / Generalkonsulat / Konsulat", "B100019.LB.102241587"),
        ("sozialamt", "Bundesagentur für Arbeit (BA), Dienststellenfinder", ""),
        ("auslaenderbehoerde", "EURAXESS Deutschland, Nationale Koordinierungsstelle", ""),
        ("auslaenderbehoerde", "Ministerium für Kinder, Jugend, Familie", "L100002.LB.121309876"),
        ("asylblg_behoerde", "Bundesagentur für Arbeit", "L100040.LB.12280162"),
        ("asylblg_behoerde", "Regierung der Oberpfalz - ANKER Oberpfalz", "L100042.LB.26624"),
        ("asylblg_behoerde", "Regierung der Oberpfalz - Sachgebiet 14.1 - Erstaufnahme", "L100042.LB.26624"),
        // What PVOG named as the Sozialamt of 705 municipalities in June, Dresden and Düsseldorf among them
        ("sozialamt", "Kommunaler Sozialverband Sachsen (KSV)", "L100009.LB.6006571-99107012017002"),
        ("sozialamt", "Niedersächsisches Landesamt für Soziales, Jugend und Familie", "L100040.LB.611438282"),
        ("sozialamt", "Landschaftsverband Rheinland", "L100002.LB.121392480"),
        ("sozialamt", "Landesamt für Soziales und Versorgung", "L100041.LB.125720432"),
        ("sozialamt", "Landesamt für Soziales, Jugend und Versorgung Rheinland-Pfalz - \"Soziale Entschädigung\"", "L100039.LB.311038211"),
        ("sozialamt", "Ministerium für Arbeit, Soziales, Frauen und Gesundheit - Referat B 4 - Sozialhilfe, Freie Wohlfahrtspflege", "L100010.LB.103151739"),
        ("sozialamt", "Landeswohlfahrtsverband Hessen, Fachbereich f. Menschen mit körperl. oder Sinnesbehinderung", "L100001.LB.8960973"),
        ("sozialamt", "Bezirk Oberbayern - Sozialverwaltung", ""),
        ("auslaenderbehoerde", "Niedersächsisches Landesamt für Soziales, Jugend und Familie", "L100040.LB.309353017"),
        ("asylblg_behoerde", "Landschaftsverband Rheinland - Dezernat 7 Soziales", ""),
        ("asylblg_behoerde", "Niedersächsisches Landesamt für Soziales, Jugend und Familie - Außenstelle Hannover", ""),
        // What PVOG named first, by the alphabet, as the Gewerbeamt of 3,227 municipalities
        ("gewerbeamt", "Handwerkskammer für Unterfranken", "L100042.LB.29865"),
        ("gewerbeamt", "Industrie- und Handelskammer zu Schwerin", "L100027.LB.9530695"),
        ("gewerbeamt", "IHK Ostwestfalen zu Bielefeld", "L100002.LB.121347623"),
        ("gewerbeamt", "Finanzamt Gifhorn", "L100040.LB.436778464"),
        ("gewerbeamt", "Einheitliche Ansprechpartner bei der Struktur- und Genehmigungsdirektion Nord", "L100039.LB.8938634"),
        ("gewerbeamt", "Einheitlicher  Ansprechpartner Landkreis Schaumburg", "L100040.LB.8664844"),
        ("gewerbeamt", "Landesverwaltungsamt Sachsen-Anhalt - Stabsstelle Einheitlicher Ansprechpartner", "L100008.LB.183751"),
    ] {
        assert!(excludes_local_unit(kind, name, service), "{kind} {name}");
    }
    assert!(!excludes_local_unit("jugendamt", "Jugendamt am Amtsgericht", ""));
    assert!(!excludes_local_unit("buergeramt", "Stadt Altötting - Einwohnermeldeamt", "L100042.LB.362"));
    assert!(!excludes_local_unit("standesamt", "Stadt Rees - Standesamt", "L100002.LB.121417823"));
    assert!(!excludes_local_unit("auslaenderbehoerde", "Kreis Kleve", "L100002.LB.121309876"));
    assert!(excludes_local_unit("auslaenderbehoerde", "Bezirksregierung Köln, Dezernat 21, Zentralstelle Fachkräfteeinwanderung Nordrhein-Westfalen", "L100002.LB.121309869"));
    assert!(!excludes_local_unit("auslaenderbehoerde", "Ministerium für Inneres, Bauen und Sport - Landesverwaltungsamt - Zentrale Ausländerbehörde", "L100010.LB.102896928"));
    assert!(!excludes_local_unit("asylblg_behoerde", "Sozialamt", "L100040.LB.12280162"));
    // Offices of a district or a city keep their place, whatever else their name says.
    for name in ["Sozialamt", "Landkreis Saarlouis - Dezernat II - Kreissozialamt", "Sozial- und Versorgungsamt", "Bezirksamt Altona - Soziales Dienstleistungszentrum Altona", "Kreisverwaltung Mayen-Koblenz - Referat 5.2.95 / Soziale Grundleistungen SGB XII", "Landratsamt Unterallgäu - SG 12 - Soziales, Senioren"] {
        assert!(!excludes_local_unit("sozialamt", name, ""), "{name}");
    }
    assert!(!excludes_local_unit("auslaenderbehoerde", "Landesamt für Einwanderung (LEA) Berlin", ""));
    for name in ["Gemeinde Kammerstein", "Landeshauptstadt München", "Verwaltungsgemeinschaft Röttingen", "Gewerbeamt und Einheitlicher Ansprechpartner", "Abschnitt Z61 Gewerbemeldestelle - Die Senatorin für Wirtschaft", "Ordnungsamt"] {
        assert!(!excludes_local_unit("gewerbeamt", name, ""), "{name}");
    }
}

/// The harvest of June searched by words. What it took for the office of another task is asked for again by the
/// exact service (pvog_local.rs), and there such a unit does count when the portal names it.
#[test]
fn a_unit_for_another_task_found_by_words_is_doubtful() {
    for (kind, name, doubtful) in [
        ("asylblg_behoerde", "Kreis Dithmarschen - Fachdienst 121 - Wirtschaftliche Jugendhilfe", true),
        ("asylblg_behoerde", "Kreis Schleswig-Flensburg - Fachbereich Jugend und Familie - Sachgebiet Kita und Tagespflege", true),
        ("asylblg_behoerde", "Kreisverwaltung Kusel - Abteilung 2 - Ordnung und Verkehr", true),
        ("asylblg_behoerde", "Kreisverwaltung Donnersbergkreis - Ref. 43 Hilfe zur Pflege, Wohngeldstelle", true),
        ("asylblg_behoerde", "Stadt Heringen (Werra) - FB 3 Bauen", true),
        ("asylblg_behoerde", "Landkreis Emsland - Fachbereich Arbeit", true),
        ("asylblg_behoerde", "Regierung von Schwaben - Sachgebiet 14.1 - ANKER-Einrichtung", true),
        ("asylblg_behoerde", "Kreis Dithmarschen - Fachdienst 110 - Soziale Teilhabe - Standorte: Heide & Brunsbüttel", true),
        ("asylblg_behoerde", "Landratsamt Ansbach", false),
        ("asylblg_behoerde", "Sozialamt", false),
        ("asylblg_behoerde", "Sozial- und Jugendbehörde", false),
        ("asylblg_behoerde", "Fachdienst Jugend, Soziales und Asyl", false),
        ("asylblg_behoerde", "50.3 SG Asylbewerberleistungen/ Ausländische Flüchtlinge", false),
        ("jugendamt", "FG Unterhaltsangelegenheiten", true),
        ("jugendamt", "Wirtschaftliche Unterstützung, Sportförderung und Kindertagesbetreuung", true),
        ("jugendamt", "Kreisverwaltung Bad Kreuznach - Amt 5 - Abstammungs- u. Unterhaltsangelegenheiten", true),
        ("jugendamt", "Jugendamt, Unterhaltsvorschusskasse / Beistandschaften", false),
        ("jugendamt", "Landratsamt Heilbronn", false),
        ("jugendamt", "Gesundheitsaufsicht und gesundheitlicher Umweltschutz", true),
        ("jugendamt", "Amt für besondere soziale Leistungen", true),
        ("jugendamt", "Gemeinde Wurster Nordseeküste", true),
        ("jugendamt", "Stadtverwaltung Kaiserslautern", false),
        ("jugendamt", "Amt für Kinder, Jugend und Familie", false),
        ("buergeramt", "Amt Schlei-Ostsee - Abteilung Finanzen", true),
        ("buergeramt", "Gewerbe", true),
        ("buergeramt", "Kreisverwaltung Westerwaldkreis - Kreis Westerwaldkreis", true),
        ("buergeramt", "Amt Preetz-Land", false),
        ("buergeramt", "Bürgerbüro", false),
        ("buergeramt", "Deutsche Gesetzliche Unfallversicherung e.V. (DGUV)", true),
        ("buergeramt", "Staatliches Schulamt Cottbus", true),
        ("buergeramt", "Führerscheinstelle", true),
        ("buergeramt", "330 Stadtbüro mit KFZ-Zulassung", false),
        ("standesamt", "Datenschutz", true),
        ("standesamt", "Haupt- und Personalamt", true),
        ("standesamt", "Personenstandswesen", false),
        ("standesamt", "Standesamt / Friedhofswesen", false),
        ("standesamt", "Hauptamt", false),
        ("gewerbeamt", "Fachdienst Finanzen", false),
    ] {
        assert_eq!(doubtful_hit(kind, name), doubtful, "{kind} {name}");
    }
}

/// The office for another task goes with what the benefits inherited from it. The card is closed if nothing else
/// needs it.
#[test]
fn a_doubtful_hit_goes_with_its_benefits() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (1,'jugendamt','Kreis Dithmarschen - Wirtschaftliche Jugendhilfe','x','pvog','x'),(2,'sonstige','Kreis Kusel - Ordnung und Verkehr','x','pvog','x'),(3,'asylblg_behoerde','Sozialamt','x','pvog','x');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref) VALUES (1,'asylblg_behoerde','gemeinde','01051001',0,'pvog','L1@1'),(1,'asylblg_grund','gemeinde','01051001',0,'pvog','L1@1'),(1,'jugendamt','gemeinde','01051001',0,'pvog','L2@1'),
            (2,'asylblg_behoerde','gemeinde','07336001',0,'pvog','L1@2'),(2,'asylblg_analog','gemeinde','07336001',0,'pvog','L1@2'),(3,'asylblg_behoerde','gemeinde','07336001',0,'pvog','L1@2'),(3,'asylblg_grund','gemeinde','07336001',0,'pvog','L1@2');").unwrap();
    remove_doubtful_hits(&db, "2026-12-23").unwrap();
    let left: Vec<String> = db.prepare("SELECT authority_id||' '||kind FROM competence ORDER BY 1").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(left, ["1 jugendamt", "3 asylblg_behoerde", "3 asylblg_grund"]);
    let closed: Vec<i64> = db.prepare("SELECT id FROM authority WHERE valid_to IS NOT NULL").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(closed, [2]);
}

/// The number stands under „Telefon Festnetz“, hardly ever under „Telefon“. Of several contacts of one sort the
/// first is the main one, the others are those of branches and clerks.
#[test]
fn a_card_has_the_first_contact_of_each_sort() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    let contact = |code: &str, name: &str, value: &str| json!({"code":code,"name":name,"value":value});
    let record = json!({"title":"Jobcenter","location":{"communications":[
        contact("01", "E-Mail", "jc-kontakt@example.org"), contact("01", "E-Mail", "jobcenter-lebach@example.org"),
        contact("04", "Fax", "06831 444-8282"), contact("04", "Fax", "06831 444-8850"),
        contact("02", "Telefon Festnetz", "06831 444-0"), contact("02", "Telefon Festnetz", "06831 444-99"),
        contact("08", "De-Mail", "jc@example.de-mail.de")]}});
    let id = card(&db, "L1.OE.1", &record, "2026-06-10").unwrap();
    let contacts: Vec<Option<String>> = db
        .query_row("SELECT phone,fax,email FROM authority WHERE id=?", [id], |r| (0..3).map(|i| r.get(i)).collect())
        .unwrap();
    assert_eq!(contacts, ["06831 444-0", "06831 444-8282", "jc-kontakt@example.org"].map(|v| Some(v.to_owned())));
}
#[test]
fn portals_are_not_jobcenters() {
    assert!(excludes_jobcenter("Service-Bereich auf der Internetseite der Bundesagentur für Arbeit"));
    assert!(excludes_jobcenter("Bundesagentur für Arbeit (BA), Dienststellenfinder"));
    assert!(excludes_jobcenter("Sozialamt, SGB XII"));
    assert!(!excludes_jobcenter("Bundesagentur für Arbeit - Regionaldirektion Bayern - Jobcenter Fürth Land"));
    assert!(!excludes_jobcenter("Soziale Leistungen SGB II und SGB XII"));
}
pub(super) fn street(addr: &Value) -> Option<String> {
    let street = s(addr, "street").trim();
    // A few directory entries contain the fully formatted address in
    // the street field. Strip only a redundant, exact ZIP and city pair.
    let zip = s(addr, "zip").trim();
    let city = s(addr, "city").trim();
    let street = match street.rsplit_once(", ") {
        Some((line, suffix)) if !line.trim().is_empty() && zip.len() == 5
            && zip.bytes().all(|c| c.is_ascii_digit()) && !city.is_empty()
            && suffix.strip_prefix(zip).and_then(|s| s.strip_prefix(' ')) == Some(city) => line.trim(),
        _ => street,
    };
    if street.is_empty() {
        return None;
    }
    let num = match &addr["houseNumber"] {
        Value::String(v) => v.trim().to_owned(),
        Value::Number(v) => v.to_string(),
        _ => String::new(),
    };
    let first = num.chars().next();
    if !(first.is_some_and(char::is_numeric)
        || num.len() == 1 && first.is_some_and(|c| c.is_ascii_alphabetic()))
    {
        return Some(street.into());
    }
    let compact = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_lowercase()
            .replace('–', "-")
    };
    let line = compact(street);
    let suffix = compact(&num);
    if line
        .strip_suffix(&suffix)
        .is_some_and(|p| !p.chars().next_back().is_some_and(char::is_numeric))
    {
        Some(street.into())
    } else {
        Some(format!("{street} {num}"))
    }
}
fn values<'a>(r: &'a Value, key: &str) -> &'a [Value] {
    r[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}
pub(super) struct AssignmentSource<'a> {
    pub name: &'a str,
    pub date: &'a str,
    pub reference: &'a str,
    pub url: &'a str,
    pub derivation: Option<&'a str>,
}
pub(super) fn add_assignment(
    db: &Connection,
    id: i64,
    kind: &str,
    level: &str,
    area: &str,
    rank: i64,
    evidence: AssignmentSource<'_>,
) -> Result<()> {
    let AssignmentSource {
        name: source,
        date,
        reference,
        url,
        derivation,
    } = evidence;
    db.prepare_cached("INSERT OR IGNORE INTO competence(authority_id,kind,level,area,rank,source,observed_on,source_ref,source_url,derivation,review_due) VALUES (?,?,?,?,?,?,?,?,?,?,NULL)")?.execute(params![id,kind,level,area,rank,source,date,reference,url,derivation])?;
    Ok(())
}
/// The title of a PVOG unit, else its name.
pub(super) fn title(record: &Value) -> &str {
    ["title", "name"].into_iter().map(|key| s(record, key)).find(|v| !v.is_empty()).unwrap_or("?")
}
pub(super) const CONTACTS: [&str; 11] = ["street", "plz", "city", "postal_address", "phone", "fax", "email", "web", "hours", "lat", "lon"];

#[test]
fn read_postbox_only_for_mail_and_do_not_mix_it_with_the_street() {
    let house = json!({"type":"Hausanschrift","zip":"73061","city":"Ebersbach","street":"Marktplatz","houseNumber":"1"});
    let cases = [
        ("11 29", "Postfach 11 29"), ("Postfach 1362", "Postfach 1362"),
        ("  PF 3153 ", "Postfach 3153"), ("03", "Postfach 03"), ("1", "Postfach 1"),
    ];
    for (number, first) in cases {
        let postal = json!({"type":"Postanschrift","zip":"73055","city":"Ebersbach",
            "street":"Marktplatz","houseNumber":"1","postbox":number});
        let row = contact_fields(&json!({"location":{"addresses":[postal,house]}}));
        assert_eq!(row[0], "Marktplatz 1");
        assert_eq!(row[1], "73061");
        assert_eq!(row[3], format!("{first}, 73055, Ebersbach"));
    }
    for text in ["300131 oder 300141", "1220 , 78556 Gosheim", "Postfach", "0000", "1234567"] {
        let mail = json!({"type":"Postanschrift","zip":"73055","city":"Ebersbach","postbox":text});
        assert!(contact_fields(&json!({"location":{"addresses":[house,mail]}}))[3].is_null());
    }
    let large = json!({"type":"Postanschrift","zip":"76124","city":"Karlsruhe","postbox":""});
    assert_eq!(contact_fields(&json!({"location":{"addresses":[large]}}))[3], "76124, Karlsruhe");
}

#[test]
fn a_post_box_is_never_an_office_entrance() {
    let only = json!({"type":"Hausanschrift","zip":"24170","city":"Kiel","street":"Postfach",
        "houseNumber":"7007","geo":{"latitude":"54.32","longitude":"10.13"}});
    let row = contact_fields(&json!({"location":{"addresses":[only]}}));
    assert!(row[0].is_null() && row[9].is_null() && row[10].is_null());
    assert_eq!(row[3], "Postfach 7007, 24170, Kiel");
    let office = json!({"type":"Hausanschrift","zip":"24143","city":"Kiel","street":"Ort 2"});
    let row = contact_fields(&json!({"location":{"addresses":[only,office]}}));
    assert_eq!(row[0], "Ort 2");
    assert_eq!(row[1], "24143");
    assert_eq!(row[3], "Postfach 7007, 24170, Kiel");
}

#[test]
fn a_repeated_postal_placeholder_does_not_hide_the_only_house() {
    let stub = json!({"type":"Hausanschrift","city":"Güstrow","zip":"18264"});
    let postal = json!({"type":"Postanschrift","city":"Güstrow","zip":"18264","postbox":"1455"});
    let visitor = json!({"type":"Hausanschrift","city":"Bad Doberan","zip":"18209","street":"August-Bebel-Straße 3"});
    let contact = |rows| contact_fields(&json!({"location":{"addresses":rows}}));
    let result = contact(json!([stub,postal,visitor]));
    assert_eq!(result[0], "August-Bebel-Straße 3");
    assert_eq!(result[1], "18209");
    assert_eq!(result[3], "Postfach 1455, 18264, Güstrow");
    assert!(contact(json!([stub,visitor]))[0].is_null());
    assert!(contact(json!([stub,postal,visitor,visitor]))[0].is_null());
    let mut delivery = visitor.clone();
    delivery["type"] = json!("Lieferanschrift");
    assert!(contact(json!([stub,postal,delivery]))[0].is_null());
}

#[test]
fn split_only_an_exact_trailing_locality_from_the_street() {
    let address = |line: &str| json!({"type":"Hausanschrift","zip":"54470",
        "city":"Bernkastel-Kues","street":line});
    let line = "Gestade 18, 54470 Bernkastel-Kues";
    let mut postal = address(line);
    postal["type"] = json!("Postanschrift");
    let both = contact_fields(&json!({"location":{"addresses":[address(line),postal]}}));
    assert_eq!(both[0], "Gestade 18");
    assert_eq!(both[3], "Gestade 18, 54470, Bernkastel-Kues");
    for other in ["Gestade 18, 54471 Bernkastel-Kues", "Gestade 18, 54470 Kues",
            "Gestade 18, 54470 Bernkastel-Kues, Haus A", "Postfach 54470 Bernkastel-Kues", "Am Markt, Haus A"] {
        assert_eq!(street(&address(other)).as_deref(), Some(other));
    }
}

#[test]
fn complete_only_one_unambiguous_visiting_address_at_the_same_place() {
    let incomplete = json!({"type":"Hausanschrift","zip":"72644","city":"Oberboihingen"});
    let full = json!({"type":"Hausanschrift","zip":"72644","city":"Oberboihingen",
        "street":"Rathausgasse","houseNumber":"3","geo":{"latitude":"48.647172","longitude":"9.366094"}});
    let mail = json!({"type":"Postanschrift","zip":"72643","city":"Oberboihingen","street":"Postfach 5"});
    let results = |rows| contact_fields(&json!({"location":{"addresses":rows}}));
    let one = results(json!([incomplete,mail,full]));
    assert_eq!(one[0], "Rathausgasse 3");
    assert_eq!(one[3], "Postfach 5, 72643, Oberboihingen");
    assert_eq!(one[9], "48.647172");
    assert!(results(json!([incomplete,mail]))[0].is_null());
    let mut branch = full.clone();
    branch["street"] = json!("Zweigstelle");
    assert!(results(json!([incomplete,full,branch]))[0].is_null());
    assert_eq!(results(json!([full,branch]))[0], "Rathausgasse 3");
    for (field, value) in [("city","Anderer Ort"),("zip","72645")] {
        branch = full.clone();
        branch[field] = json!(value);
        assert!(results(json!([incomplete,branch]))[0].is_null());
    }
}
fn mail_line(addr: &Value) -> Option<String> {
    let line = street(addr);
    let number = s(addr, "postbox").trim();
    let first = if number.is_empty() {
        line
    } else {
        // A genuine box replaces the street on a postal line. Do not
        // truncate a list of alternative numbers or a conflicting ZIP.
        let label = post_box(number, true)?;
        if let Some(written) = line.as_deref().and_then(|v| post_box(v, false))
            && written.replace(' ', "") != label.replace(' ', "")
        {
            return None;
        }
        Some(label)
    };
    let parts = [first, addr["zip"].as_str().map(str::to_owned), addr["city"].as_str().map(str::to_owned)];
    let value = parts.iter().flatten().map(|p| p.trim()).filter(|p| !p.is_empty())
        .collect::<Vec<_>>().join(", ");
    (!value.is_empty()).then_some(value)
}

/// Address and contacts of a record, in the order of `CONTACTS`.
pub(super) fn contact_fields(record: &Value) -> [Value; 11] {
    let location = &record["location"];
    let addresses = values(location, "addresses");
    let addr = addresses
        .iter()
        .find(|a| a["type"] == "Hausanschrift")
        .or(addresses.first())
        .unwrap_or(&Value::Null);
    let post = addresses.iter().find(|a| a["type"] == "Postanschrift");
    let box_line = |a: &Value| street(a).and_then(|v| post_box(&v, false));
    let mail_only = box_line(addr).is_some();
    let postal = post.or(mail_only.then_some(addr)).and_then(mail_line);
    // A city-only placeholder is usually completed only in the same
    // place. An exception is a repeated mailbox locality: a unique, complete
    // Hausanschrift may be in a different municipality. Take the whole row.
    let repeated_box = post.is_some_and(|p| p["zip"] == addr["zip"] && p["city"] == addr["city"]
        && post_box(s(p, "postbox"), true).is_some());
    let addr = if addr["type"] == "Hausanschrift" && (mail_only || street(addr).is_none())
        && !s(addr, "zip").is_empty() && !s(addr, "city").is_empty()
    {
        let mut complete = addresses.iter().filter(|a| a["type"] == "Hausanschrift"
            && (mail_only || repeated_box || (a["zip"] == addr["zip"] && a["city"] == addr["city"]))
            && !s(a, "zip").is_empty() && !s(a, "city").is_empty()
            && street(a).is_some() && box_line(a).is_none());
        match (complete.next(), complete.next()) {
            (Some(full), None) => full,
            _ => addr,
        }
    } else {
        addr
    };
    let physical = box_line(addr).is_none();
    // The first contact of each sort is the main one; those of branches and clerks follow.
    let contact = |code: &str| values(location, "communications").iter().find(|v| v["code"] == code).map(|v| &v["value"]);
    let info = values(record, "additionalInformation")
        .iter()
        .find(|v| v["type"] == "INFO_TIMES")
        .map(|v| &v["text"]);
    let web = values(record, "internetAddresses")
        .first()
        .map(|v| &v["uri"]);
    [
        json!(street(addr).filter(|_| physical)),
        addr["zip"].clone(),
        addr["city"].clone(),
        json!(postal),
        json!(contact("02")),
        json!(contact("04")),
        json!(contact("01")),
        json!(web),
        json!(info),
        if physical { addr["geo"]["latitude"].clone() } else { Value::Null },
        if physical { addr["geo"]["longitude"].clone() } else { Value::Null },
    ]
}
/// The card of a PVOG unit with the address and contacts of its record. What the portal said is kept aside for this
/// build, so that a later step can tell it from what was corrected (`refresh`).
pub(super) fn card(db: &Connection, oe: &str, record: &Value, date: &str) -> Result<i64> {
    let name = title(record);
    let mut args = vec![json!(name), json!(normalize(name))];
    args.extend(contact_fields(record));
    args.extend([json!(format!("pvog:organisationunit:{oe}")), json!(date), record["lastUpdate"].clone()]);
    exec(
        db,
        "INSERT INTO authority(kind,name,name_norm,street,plz,city,postal_address,phone,fax,email,web,hours,lat,lon,source,source_url,fetched_at,source_updated_at) VALUES ('sonstige',?,?,?,?,?,?,?,?,?,?,?,?,?,'pvog',?,?,?)",
        &args,
    )?;
    let id = db.last_insert_rowid();
    remember_contact(db, id)?;
    db.prepare_cached(
        "INSERT OR IGNORE INTO authority_external_id VALUES (?,'pvog_oe',?)",
    )?
    .execute(params![id, oe])?;
    Ok(id)
}

/// Save only at insertion. A subsequent service match must not reset the
/// comparison point to a later manual correction or inherited address.
pub(super) fn remember_contact(db: &Connection, id: i64) -> Result<()> {
    let columns = CONTACTS.join(",");
    db.execute_batch(&format!("CREATE TEMP TABLE IF NOT EXISTS pvog_read(id INTEGER PRIMARY KEY,name,{columns})"))?;
    db.prepare_cached(&format!("INSERT INTO temp.pvog_read SELECT id,name,{columns} FROM main.authority WHERE id=?"))?.execute([id])?;
    Ok(())
}
pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    let date = day(path)?;
    let mut units = HashMap::new();
    let mut excluded = HashSet::new();
    for file in pieces(path, "units")? {
        stream(&file, |v| {
            let oe = s(&v, "oe_id");
            if units.contains_key(oe) {
                return Ok(());
            }
            let record = &v["detail"];
            if excludes_jobcenter(title(record)) {
                excluded.insert(oe.to_owned());
            }
            units.insert(oe.to_owned(), card(db, oe, record, date)?);
            Ok(())
        })?;
    }
    let mut groups: IndexMap<(String, String), Vec<Value>> = IndexMap::new();
    // Updating a card can split a SQLite page. Visit cards in row-id order
    // so identical inputs also produce the same physical layout on rebuild.
    let mut assigned: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
    let mut add = |c: &Value, rank: i64, derived: Option<&str>| -> Result<Option<i64>> {
        let oe = s(c, "oe_id");
        let Some(&id) = units.get(oe) else {
            return Ok(None);
        };
        let kind = s(c, "kind");
        let ags = s(c, "ags");
        let service = c["lb_id"].as_str().filter(|v| !v.is_empty()).unwrap_or("?");
        let area = c["ars"].as_str().filter(|v| !v.is_empty()).unwrap_or(ags);
        add_assignment(
            db,
            id,
            kind,
            "gemeinde",
            ags,
            rank,
            AssignmentSource {
                name: "pvog",
                date,
                reference: &format!("{service}@{area}"),
                url: &format!("pvog:organisationunit:{oe}"),
                derivation: derived,
            },
        )?;
        assigned.entry(id).or_default().insert(kind.to_owned());
        Ok(Some(id))
    };
    for file in pieces(path, "competences")? {
        stream(&file, |c| {
            let kind = s(&c, "kind");
            if kind == "jobcenter"
                && (excluded.contains(s(&c, "oe_id")) || excludes_jobcenter(s(&c, "oe_title")))
            {
                return Ok(());
            }
            if kind == "asylblg_behoerde" {
                groups
                    .entry((s(&c, "ags").into(), kind.into()))
                    .or_default()
                    .push(c)
            } else {
                // Keep the original insertion order through the legacy card
                // allocation. Drop unverified assignments before derivation.
                let tag = if kind == "jobcenter" && !verified_jobcenter(&c,date) {
                    Some("unverified_jobcenter_service")
                } else if kind == "jobcenter" && c["ambiguous"] == true {
                    Some("pvog_parallel_jobcenter_service")
                } else {
                    None
                };
                add(&c, 0, tag)?;
            }
            Ok(())
        })?
    }
    let mut edges = BTreeSet::new();
    for rows in groups.values() {
        let mut seen = HashSet::new();
        let unique: Vec<_> = rows.iter().filter(|v| seen.insert(s(v, "oe_id"))).collect();
        let mut kept: Vec<_> = unique
            .iter()
            .copied()
            .filter(|v| ASYL_CORE.is_match(s(v, "oe_title")) && !noisy(s(v, "oe_title")))
            .collect();
        if kept.is_empty() {
            kept = unique
                .iter()
                .copied()
                .filter(|v| !noisy(s(v, "oe_title")))
                .collect()
        }
        if kept.is_empty() {
            kept = unique;
        }
        let (mut high, mut local): (Vec<_>, Vec<_>) = kept
            .into_iter()
            .partition(|v| ASYL_HIGHER.is_match(s(v, "oe_title")));
        if local.is_empty() {
            std::mem::swap(&mut high, &mut local)
        }
        let mut locals = vec![];
        let mut higher = vec![];
        for v in local {
            if let Some(id) = add(v, 0, Some("asylblg_title_filter"))? {
                locals.push(id)
            }
        }
        for v in high {
            if let Some(id) = add(v, 1, Some("asylblg_title_filter_higher_level"))? {
                higher.push(id)
            }
        }
        for a in locals {
            for b in &higher {
                edges.insert((a, *b));
            }
        }
    }
    for (a, b) in edges {
        db.prepare_cached("INSERT OR IGNORE INTO authority_edge(from_authority,to_authority,relation,matter,note,delta,trust,source,source_url) VALUES (?,?,'supervision',NULL,'asylblg: übergeordnete Behörde',0.7,0.75,'pvog','https://pvog.fitko.net/suchdienst/api')")?.execute([a,b])?;
    }
    for (id, kinds) in assigned {
        if kinds.len() == 1 {
            db.prepare_cached("UPDATE authority SET kind=? WHERE id=? AND kind='sonstige'")?
                .execute(params![kinds.first(), id])?;
        }
    }
    let msg = string(&REF["caveat_texts"]["AsylbLG in Bayern"]);
    db.execute("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) SELECT 'kreis',ags,'asylblg_behoerde','info',?,'https://www.gesetze-bayern.de/Content/Document/BayDVAsyl-14' FROM kreis WHERE land_code='09'",[msg])?;
    db.execute_batch("DELETE FROM authority_external_id WHERE authority_id IN (SELECT a.id FROM authority a WHERE a.source='pvog' AND NOT EXISTS(SELECT 1 FROM competence c WHERE c.authority_id=a.id));DELETE FROM authority WHERE source='pvog' AND NOT EXISTS(SELECT 1 FROM competence c WHERE c.authority_id=authority.id)")?;
    Ok(())
}

/// Use the same geographic scopes as the resolver. A desk listed at two
/// levels counts once. Do this separately for each matter. Conditional
/// branches (e.g. Berlin after selecting district and status) are evaluated
/// at request time and must not trigger an unconditional municipal warning.
pub(super) fn asyl_caveats(db: &Connection) -> Result<()> {
    db.execute(
        "WITH active AS MATERIALIZED (
            SELECT c.level,c.area,c.kind,c.source,a.id FROM competence c
            JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
            WHERE c.rank=0 AND c.conditions IS NULL
              AND c.kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog')
         ), hits(ags,kind,id,source) AS (
            SELECT area,kind,id,source FROM active WHERE level='gemeinde'
            UNION ALL SELECT g.ags,a.kind,a.id,a.source FROM active a JOIN gemeinde g
              ON a.level='kreis' AND a.area=g.kreis_ags
            UNION ALL SELECT g.ags,a.kind,a.id,a.source FROM active a JOIN gemeinde g
              ON a.level='land' AND a.area=substr(g.ags,1,2)
            UNION ALL SELECT p.ags,a.kind,a.id,a.source FROM active a JOIN gemeinde_plz p
              ON a.level='plz' AND a.area=p.plz
         )
         INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source)
         SELECT 'gemeinde',h.ags,h.kind,'warn',?,
                CASE WHEN min(h.source='pvog') THEN 'pvog' ELSE 'taper' END
         FROM hits h JOIN gemeinde g ON h.ags=g.ags
         WHERE coalesce(g.kind,'') NOT LIKE '%(unbewohnt)%'
           AND NOT EXISTS (SELECT 1 FROM service_review rev WHERE rev.ags=h.ags AND rev.kind=h.kind AND rev.primary_count=1)
         GROUP BY h.ags,h.kind HAVING count(DISTINCT h.id)>1 ORDER BY h.ags,h.kind",
        ["Für Leistungen nach dem Asylbewerberleistungsgesetz sind hier mehrere Stellen verzeichnet. Bitte klären Sie vor der Antragstellung, welche Stelle Ihren Fall bearbeitet."],
    )?;
    Ok(())
}

#[test]
fn withdrawing_a_local_service_prunes_only_inferred_supervision_for_that_service() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at)
          SELECT value,'asylblg_behoerde','Amt','amt','pvog','2026-06-10' FROM json_each('[1,2,3,4,5,6]');
        INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES
          (1,'asylblg_behoerde','gemeinde','01001001',0,'pvog'),
          (2,'sozialamt','gemeinde','01001001',0,'pvog');
        INSERT INTO authority_edge(from_authority,to_authority,relation,note,source,source_url)
          SELECT id,6,'supervision','asylblg: übergeordnete Behörde','pvog','https://pvog.fitko.net/suchdienst/api'
          FROM authority WHERE id<6;
        UPDATE authority_edge SET source='override' WHERE from_authority=3;
        UPDATE authority_edge SET matter='other' WHERE from_authority=4;").unwrap();
    prune_asyl_edges(&db, "2026-12-23").unwrap();
    let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM authority_edge"), 3);
    assert_eq!(count("SELECT count(*) FROM authority_edge WHERE from_authority IN (1,3,4)"), 3);
    assert_eq!(count("SELECT count(*) FROM authority WHERE valid_to IS NOT NULL"), 1);
    assert_eq!(count("SELECT count(*) FROM authority WHERE id=5 AND valid_to='2026-12-23'"), 1);
}

#[test]
fn ambiguity_counts_distinct_active_primary_offices_across_scopes() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO gemeinde VALUES ('09123001','091230001001','09123','Ort','Ort','ort',NULL,100);
        INSERT INTO gemeinde_plz VALUES ('09123001','91234');
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at)
          SELECT value,'asylblg_behoerde','Amt','amt','pvog','2026-06-10' FROM json_each('[1,2,3]');
        UPDATE authority SET valid_to='2026-12-01' WHERE id=3;
        INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES
          (1,'asylblg_behoerde','gemeinde','09123001',0,'pvog'),
          (1,'asylblg_behoerde','kreis','09123',0,'pvog'),
          (2,'asylblg_behoerde','plz','91234',1,'override'),
          (3,'asylblg_behoerde','land','09',0,'pvog');").unwrap();
    asyl_caveats(&db).unwrap();
    let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM caveat"), 0);
    db.execute_batch("UPDATE competence SET rank=0 WHERE authority_id=2").unwrap();
    asyl_caveats(&db).unwrap();
    assert_eq!(count("SELECT count(*) FROM caveat WHERE source='taper' AND scope_key='09123001'"), 1);
    db.execute_batch("DELETE FROM caveat;UPDATE competence SET source='pvog' WHERE authority_id=2").unwrap();
    asyl_caveats(&db).unwrap();
    assert_eq!(count("SELECT count(*) FROM caveat WHERE source='pvog' AND severity='warn'"), 1);
}

#[test]
fn asyl_benefit_ambiguity_is_independent_and_excludes_conditional_branches() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO gemeinde VALUES ('09123001','091230001001','09123','Ort','Ort','ort',NULL,100);
        INSERT INTO authority(id,kind,name,name_norm,source,fetched_at)
          SELECT value,'asylblg_behoerde','Amt','amt','pvog','2026-06-10' FROM json_each('[1,2]');
        INSERT INTO competence(authority_id,kind,level,area,rank,source,conditions) VALUES
          (1,'asylblg_behoerde','gemeinde','09123001',0,'pvog',NULL),
          (1,'asylblg_grund','gemeinde','09123001',0,'pvog',NULL),
          (2,'asylblg_grund','kreis','09123',0,'override',NULL),
          (1,'asylblg_analog','gemeinde','09123001',0,'pvog',NULL),
          (2,'asylblg_analog','land','09',0,'override','{}');").unwrap();
    asyl_caveats(&db).unwrap();
    let matters = || db.query_row(
        "SELECT coalesce(group_concat(matter,','),'') FROM (SELECT matter FROM caveat ORDER BY matter)",
        [], |r| r.get::<_, String>(0)).unwrap();
    assert_eq!(matters(), "asylblg_grund");
    db.execute_batch("DELETE FROM caveat; UPDATE competence SET conditions=NULL").unwrap();
    asyl_caveats(&db).unwrap();
    assert_eq!(matters(), "asylblg_analog,asylblg_grund");
}
