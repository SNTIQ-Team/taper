//! The body the law of the Land names for a kind of office, in the municipalities where neither a register nor
//! the page of an office names one. The norms were read on the day in competent_bodies.json; address and mail of
//! the body are those of its administration in the directory of the Federal Statistical Office (snapshot
//! `destatis-addresses`). The unit inside the house is not known then, and the answer says so.
use super::*;
use std::collections::BTreeMap;

const METHOD: &str = "competent_body_by_law";
const SOURCE: &str = "destatis";
pub(super) const ADDRESS_DIRECTORY: &str =
    "https://www.destatis.de/DE/Themen/Laender-Regionen/Regionales/Publikationen/Downloads/anschriftenverzeichnis-5119101.html";
static DATA: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("competent_bodies.json")).unwrap());
static TRADE: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("trade.json")).unwrap());
static SAXONY: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("saxon_seats.json")).unwrap());
pub(crate) const TRADE_METHOD: &str = "trade_notification_by_law";

/// Administrations by the key of the directory: Kreis 5 digits, association 9, municipality 8 (AGS).
type Places = BTreeMap<String, Value>;

/// Table 4 of the Saxon municipality directory names the fulfilling municipality.
/// A matching name or a shared building is insufficient when the keys disagree.
pub(super) fn saxon_seat<'a>(key: &str, places: &'a Places) -> Option<&'a Value> {
    let association = places.get(key)?;
    if key.len() != 9 || !key.starts_with("14") || association["kind"] != "Verwaltungsgemeinschaft" {
        return None;
    }
    let seat = places.get(SAXONY["seats"][key].as_str()?)?;
    s(seat, "ars").starts_with(key).then_some(seat)
}

fn rule(kind: &str, ags: &str) -> Option<&'static Value> {
    let data = if kind == "gewerbeamt" { &TRADE } else { &DATA };
    data["rules"].as_array().into_iter().flatten().find(|r| {
        let areas = r["areas"].as_array();
        r["kind"] == kind && ags.starts_with(s(r, "land")) && areas.is_none_or(|list| list.iter().any(|a| ags.starts_with(string(a))))
    })
}
/// Do not apply a newer review to an older register used with this binary.
pub(crate) fn trade_review(row: &Value) -> Option<&'static Value> {
    let rule = rule("gewerbeamt", s(row, "area"))?;
    (row["kind"] == "gewerbeamt" && row["level"] == "gemeinde" && row["source"] == "override"
        && row["observed_on"] == TRADE["read_on"] && row["source_url"] == rule["url"]
        && s(row,"source_ref").starts_with("law:gewerbeamt:")).then_some(rule)
}
fn has(list: &Value, ags: &str) -> bool {
    list.as_array().into_iter().flatten().any(|v| v == ags)
}
/// The administration that answers for a municipality under a rule. A rule can carry the office itself, read on
/// its page.
fn body<'a>(rule: &'a Value, ags: &str, ars: &str, places: &'a Places) -> Option<&'a Value> {
    let ags = rule["served_by"][ags].as_str().or(DATA["moved"][ags].as_str()).unwrap_or(ags);
    let own = || places.get(ags);
    let ars = places.get(ags).map_or(ars, |place| s(place, "ars"));
    match s(rule, "level") {
        // An independent city is its own Kreis; the row of the city has its full name.
        "kreis" if has(&rule["own"], ags) || ags.ends_with("000") => own(),
        "kreis" => places.get(&ags[..5]),
        "amt" if ars.starts_with("14") && ars.get(5..)?.starts_with('5') => {
            let key = ars.get(..9)?;
            let association = places.get(key)?;
            match s(association, "kind") {
                "Verwaltungsverband" => Some(association),
                "Verwaltungsgemeinschaft" => saxon_seat(key, places),
                _ => None,
            }
        }
        "amt" if ars.get(5..)?.starts_with('5') => places.get(ars.get(..9)?),
        "amt" | "gemeinde" => own(),
        "office" => Some(&rule["office"]),
        _ => None,
    }
}
/// "Dithmarschen" of the kind Kreis is the "Kreis Dithmarschen", "Freising, GKSt" the "Stadt Freising".
pub(super) fn official_name(place: &Value) -> String {
    let (name, kind) = (s(place, "name"), s(place, "kind"));
    let base = name.split(", ").next().unwrap_or(name);
    let land = &s(place, "ars")[..2];
    match s(place, "level") {
        "office" => name.to_owned(),
        "kreis" => {
            let named = base.to_lowercase().contains("kreis") || base.contains("egion");
            match land {
                "08" | "09" => format!("Landratsamt {base}"),
                "07" => format!("Kreisverwaltung {base}"),
                _ if named => base.to_owned(),
                _ => format!("{kind} {base}"),
            }
        }
        "verband" => match base.split_once(' ') {
            Some(("VG", rest)) => format!("Verwaltungsgemeinschaft {rest}"),
            Some(("EG", rest)) => format!("Erfüllende Gemeinde {rest}"),
            _ if kind == "Erfüllende Gemeinde" => format!("Stadt {base}"),
            _ if kind == "Verbandsgemeinde" && !base.starts_with(kind) => format!("Verbandsgemeinde {base}"),
            _ => base.to_owned(),
        },
        _ if kind.contains("tadt") => format!("Stadt {base}"),
        _ if kind == "Markt" => format!("Markt {base}"),
        _ if name.ends_with(", Flecken") => format!("Flecken {base}"),
        _ => format!("Gemeinde {base}"),
    }
}
/// The part of the body that has the task, where the law gives it a name.
fn unit(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "jugendamt" => "Jugendamt",
        "standesamt" => "Standesamt",
        "buergeramt" => "Meldebehörde",
        "wohngeldstelle" => "Wohngeldbehörde",
        _ => return None,
    })
}
fn note(kind: &str, rule: &Value, ags: &str) -> String {
    let task = match kind {
        "asylblg_behoerde" => "Leistungen nach dem Asylbewerberleistungsgesetz",
        "jugendamt" => "die Jugendhilfe",
        "standesamt" => "das Personenstandswesen",
        "buergeramt" => "das Meldewesen",
        _ => "das Wohngeld",
    };
    let mut text = if kind == "gewerbeamt" {
        format!("Für die Gewerbeanzeige nach § 14 GewO ist die Verwaltung am Ort der Betriebsstätte angegeben. Grundlage ist {}. Die Anschrift stammt aus dem Gemeindeverzeichnis des Statistischen Bundesamts. Angegeben sind die allgemeinen Kontaktdaten der Verwaltung. Die zuständige Abteilung und der Einreichungsweg sind gesondert zu prüfen. Für Erlaubnisse können andere Behörden zuständig sein.", s(rule, "norm"))
    } else if rule["office"].is_object() {
        format!("Zuständig für {task} ist diese Stelle nach {}. Die Anschrift steht auf ihrer Seite im Serviceportal.", s(rule, "norm"))
    } else {
        format!(
        "Ein Register nennt für diesen Ort keine Stelle. Zuständig für {task} ist diese Verwaltung nach {}. Die Anschrift stammt aus dem Gemeindeverzeichnis des Statistischen Bundesamts. Angegeben sind die allgemeinen Kontaktdaten der Verwaltung, nicht die des Fachamts.",
        s(rule, "norm")
        )
    };
    if let Some(more) = rule["note"].as_str()
        && rule["note_areas"].as_array().is_none_or(|areas| areas.iter().any(|a| ags.starts_with(string(a))))
    {
        text = format!("{text} {more}");
    }
    text
}
/// A last resort for an office with no address, after refreshing the portal.
/// A general address or mailbox must never become evidence for the body it came from.
pub(super) fn address_fallbacks(db: &Connection, places: &Places) -> Result<BTreeMap<i64, String>> {
    let mut homes: BTreeMap<i64, Vec<Option<&Value>>> = BTreeMap::new();
    for kind in ["buergeramt", "standesamt"] {
        let mut rows = db.prepare(
            "SELECT a.id,g.ags,g.ars FROM authority a JOIN competence c ON c.authority_id=a.id JOIN gemeinde g ON g.ags=c.area
             WHERE c.kind=? AND c.rank=0 AND c.level='gemeinde' AND a.valid_to IS NULL AND a.street IS NULL AND a.plz IS NULL AND a.postal_address IS NULL ORDER BY a.id,g.ags",
        )?;
        for row in rows.query_map([kind], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
            let (id, ags, ars) = row?;
            homes.entry(id).or_default().push(rule(kind, &ags).filter(|r| r["level"] != "kreis").and_then(|r| body(r, &ags, &ars, places)));
        }
    }
    let mut fallback = BTreeMap::new();
    for (id, found) in homes {
        let Some(place) = found[0].filter(|first| found.iter().all(|p| p.is_some_and(|p| p["ars"] == first["ars"]))) else {
            continue;
        };
        let key = if place["level"] == "gemeinde" { s(place, "ags") } else { s(place, "ars") };
        if places.contains_key(key) {
            fallback.insert(id, key.to_owned());
        }
    }
    Ok(fallback)
}
pub(super) fn load(db: &Connection, path: &Path) -> Result<()> {
    load_kinds(db, path, &["asylblg_behoerde", "standesamt", "jugendamt", "buergeramt", "wohngeldstelle"], &DATA)?;
    benefits::derive(db, Some(METHOD))?;
    Ok(())
}

/// BW allows chambers to take a notification for forwarding. That alone cannot
/// identify the municipal authority in § 8 GewOZuVO. Keep other services intact.
fn remove_chambers(db: &Connection, stamp: &str) -> Result<()> {
    let ids = db.prepare(
        "DELETE FROM competence WHERE kind='gewerbeamt' AND level='gemeinde' AND area LIKE '08%' AND rank=0
         AND source='pvog' AND source_ref LIKE 'L100022.LB.987-99058017060000@%'
         AND authority_id IN (SELECT authority_id FROM authority_external_id
           WHERE scheme='pvog_oe' AND value IN ('L100022.OE.6052697','L100022.OE.6014044'))
         RETURNING authority_id"
    )?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    pvog::retire_unused(db, &ids, stamp)
}

/// Add general administration cards only after all register observations. Keeping
/// these last also preserves the numbers of previously published authorities.
pub(super) fn trade(db: &Connection, path: &Path, stamp: &str) -> Result<()> {
    if day(path)? >= s(&TRADE, "read_on") {
        remove_chambers(db, stamp)?;
        load_kinds(db, path, &["gewerbeamt"], &TRADE)?;
    }
    Ok(())
}

fn load_kinds(db: &Connection, path: &Path, kinds: &[&str], data: &Value) -> Result<()> {
    let date = day(path)?;
    verified(path, "destatis-addresses", &["addresses.jsonl", "http-requests.jsonl"])?;
    let mut places = Places::new();
    stream(&path.join("addresses.jsonl"), |r| {
        let key = if s(&r, "level") == "gemeinde" { s(&r, "ags") } else { s(&r, "ars") }.to_owned();
        anyhow::ensure!(places.insert(key.clone(), r).is_none(), "{key} twice in the directory");
        Ok(())
    })?;
    let read_on = s(data, "read_on");
    // The build comes here twice: the second time for what a fresh look at the portal left without an office.
    let mut cards: BTreeMap<(String, String), i64> = BTreeMap::new();
    let mut earlier = db.prepare("SELECT DISTINCT source_ref,authority_id FROM competence WHERE source IN (?,'override') AND source_ref LIKE 'law:%' ORDER BY 2")?;
    for row in earlier.query_map([SOURCE], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (reference, id) = row?;
        if let [_, kind, key] = reference.split(':').collect::<Vec<_>>()[..] {
            cards.entry((key.to_owned(), kind.to_owned())).or_insert(id);
        }
    }
    for &kind in kinds {
        let (source, method) = if kind == "gewerbeamt" { ("override", TRADE_METHOD) } else { (SOURCE, METHOD) };
        for ags in geo::uncovered(db, kind)? {
            let Some(rule) = rule(kind, &ags) else {
                continue;
            };
            let ars: String = db.query_row("SELECT ars FROM gemeinde WHERE ags=?", [&ags], |r| r.get(0))?;
            let Some(place) = body(rule, &ags, &ars, &places) else {
                continue;
            };
            let key = s(place, "ars").to_owned();
            let id = match cards.get(&(key.clone(), kind.to_owned())) {
                Some(id) => *id,
                None => {
                    let body = official_name(place);
                    let name = unit(kind).map_or_else(|| body.clone(), |unit| format!("{body} - {unit}"));
                    // Large recipients have a postcode of their own and no street.
                    let postal = place["street"].is_null().then(|| format!("{body}, {} {}", s(place, "plz"), s(place, "city")));
                    exec(
                        db,
                        "INSERT INTO authority(kind,name,name_norm,street,plz,city,postal_address,email,source,source_url,fetched_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                        &[json!(kind), json!(name), json!(crate::store::normalize(&name)), place["street"].clone(), place["plz"].clone(), place["city"].clone(), json!(postal), place["email"].clone(), json!(SOURCE),
                          json!(ADDRESS_DIRECTORY), json!(date)],
                    )?;
                    let id = db.last_insert_rowid();
                    exec(
                        db,
                        "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,?,'info',?,?)",
                        &[json!(id.to_string()), json!(kind), json!(note(kind, rule, &ags)), rule["url"].clone()],
                    )?;
                    cards.insert((key.clone(), kind.to_owned()), id);
                    id
                }
            };
            pvog::add_assignment(
                db,
                id,
                kind,
                "gemeinde",
                &ags,
                0,
                pvog::AssignmentSource { name: source, date: read_on, reference: &format!("law:{kind}:{key}"), url: s(rule, "url"), derivation: Some(method) },
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(level: &str, ars: &str, ags: &str, name: &str, kind: &str) -> Value {
        json!({"level":level,"ars":ars,"ags":ags,"name":name,"kind":kind,"street":"Markt 1","plz":"01234","city":"Ort","email":"post@example.org"})
    }

    #[test]
    fn a_body_has_the_name_it_uses_itself() {
        for (level, ars, name, kind, expected) in [
            ("kreis", "01051", "Dithmarschen", "Kreis", "Kreis Dithmarschen"),
            ("kreis", "14625", "Bautzen", "Landkreis", "Landkreis Bautzen"),
            ("kreis", "05954", "Ennepe-Ruhr-Kreis", "Kreis", "Ennepe-Ruhr-Kreis"),
            ("kreis", "03241", "Region Hannover", "Landkreis", "Region Hannover"),
            ("kreis", "08317", "Ortenaukreis", "Landkreis", "Landratsamt Ortenaukreis"),
            ("kreis", "09176", "Eichstätt", "Landkreis", "Landratsamt Eichstätt"),
            ("kreis", "07137", "Mayen-Koblenz", "Landkreis", "Kreisverwaltung Mayen-Koblenz"),
            ("verband", "010515163", "Amt Burg-St. Michaelisdonn", "Amt", "Amt Burg-St. Michaelisdonn"),
            ("verband", "071315001", "Verbandsgemeindeverwaltung Adenau", "Verbandsgemeinde", "Verbandsgemeindeverwaltung Adenau"),
            ("verband", "150895051", "Saale-Wipper", "Verbandsgemeinde", "Verbandsgemeinde Saale-Wipper"),
            ("verband", "160755051", "VG Oppurg", "Verwaltungsgemeinschaft", "Verwaltungsgemeinschaft Oppurg"),
            ("verband", "160745051", "EG Bürgel", "Erfüllende Gemeinde", "Erfüllende Gemeinde Bürgel"),
            ("verband", "120735051", "Schwedt/Oder, Stadt", "Erfüllende Gemeinde", "Stadt Schwedt/Oder"),
            ("gemeinde", "091780124124", "Freising, GKSt", "Große Kreisstadt", "Stadt Freising"),
            ("gemeinde", "010020000000", "Kiel, Landeshauptstadt", "Kreisfreie Stadt", "Stadt Kiel"),
            ("gemeinde", "091770112112", "Dorfen, M", "Markt", "Markt Dorfen"),
            ("gemeinde", "032515401004", "Barnstorf, Flecken", "Kreisangehörige Gemeinde", "Flecken Barnstorf"),
            ("gemeinde", "146260180180", "Kottmar", "Kreisangehörige Gemeinde", "Gemeinde Kottmar"),
        ] {
            assert_eq!(official_name(&place(level, ars, "", name, kind)), expected);
        }
    }

    /// Two villages and a town of one Kreis, a town with a Jugendamt of its own, a town served by its neighbour,
    /// and Hanau, which left its Kreis on 1 January 2026.
    #[test]
    fn the_law_of_the_land_names_the_body_where_no_register_does() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
                ('14625010','146250010010','14625','Arnsdorf','Arnsdorf','arnsdorf'),('14625020','146250020020','14625','Bautzen, Stadt','Bautzen','bautzen'),
                ('05954004','059540004004','05954','Breckerfeld','Breckerfeld','breckerfeld'),('05954008','059540008008','05954','Ennepetal, Stadt','Ennepetal','ennepetal'),
                ('06435014','064350000014','06435','Hanau','Hanau','hanau'),('03453012','034530012012','03453','Lastrup','Lastrup','lastrup'),('03251013','032515406013','03251','Ehrenburg','Ehrenburg','ehrenburg'),('03254008','032540008008','03254','Bockenem','Bockenem','bockenem'),('16071055','160710000055','16071','Mechelroda','Mechelroda','mechelroda'),('01051011','010515163011','01051','Burg','Burg','burg'),('11000000','110000000000','11000','Berlin','Berlin','berlin'),('04011000','040110000000','04011','Bremen','Bremen','bremen');
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (1,'jugendamt','Jugendamt','jugendamt','pvog','x');
            INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (1,'jugendamt','gemeinde','14625020',0,'pvog');").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-12-23");
        fs::create_dir(&path).unwrap();
        let mut large = place("kreis", "09188", "", "Starnberg", "Landkreis");
        large["street"] = Value::Null;
        let rows = [
            place("kreis", "14625", "", "Bautzen", "Landkreis"), place("gemeinde", "146250010010", "14625010", "Arnsdorf", "Kreisangehörige Gemeinde"), place("gemeinde", "146250020020", "14625020", "Bautzen, Stadt", "Große Kreisstadt"),
            place("kreis", "05954", "", "Ennepe-Ruhr-Kreis", "Kreis"), place("gemeinde", "059540004004", "05954004", "Breckerfeld, Hansestadt", "Stadt"), place("gemeinde", "059540008008", "05954008", "Ennepetal, Stadt", "Stadt"),
            place("kreis", "06415", "", "Hanau, Brüder-Grimm-Stadt", "Kreisfreie Stadt"), place("gemeinde", "064150000000", "06415000", "Hanau, Brüder-Grimm-Stadt", "Kreisfreie Stadt"), place("kreis", "06435", "", "Main-Kinzig-Kreis", "Landkreis"),
            place("kreis", "01051", "", "Dithmarschen", "Kreis"), place("verband", "010515163", "", "Amt Burg-St. Michaelisdonn", "Amt"), place("gemeinde", "010515163011", "01051011", "Burg", "Kreisangehörige Gemeinde"), large,
            place("kreis", "03453", "", "Cloppenburg", "Landkreis"), place("gemeinde", "034530012012", "03453012", "Lastrup", "Kreisangehörige Gemeinde"), place("kreis", "03251", "", "Diepholz", "Landkreis"), place("verband", "032515406", "", "Samtgemeinde Schwaförden", "Samtgemeinde"),
            place("gemeinde", "032515406013", "03251013", "Ehrenburg", "Kreisangehörige Gemeinde"), place("kreis", "03254", "", "Hildesheim", "Landkreis"), place("gemeinde", "032540008008", "03254008", "Bockenem, Stadt", "Stadt"),
            place("kreis", "16071", "", "Weimarer Land", "Landkreis"), place("verband", "160715008", "", "VG Mellingen", "Verwaltungsgemeinschaft"), place("gemeinde", "160715008056", "16071056", "Mellingen", "Kreisangehörige Gemeinde"),
        ];
        fs::write(path.join("addresses.jsonl"), rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
        fs::write(path.join("http-requests.jsonl"), "").unwrap();
        write_receipt(&path, "destatis-addresses");
        load(&db, &path).unwrap();
        let of = |kind: &str| -> Vec<String> {
            db.prepare("SELECT c.area||' '||a.name FROM competence c JOIN authority a ON a.id=c.authority_id WHERE c.kind=? ORDER BY 1").unwrap().query_map([kind], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        // Berlin has no rule. Mechelroda went into Mellingen, which has an association.
        assert_eq!(of("jugendamt"), ["01051011 Kreis Dithmarschen - Jugendamt", "03251013 Landkreis Diepholz - Jugendamt", "03254008 Landkreis Hildesheim - Jugendamt", "03453012 Landkreis Cloppenburg - Jugendamt",
            "05954004 Stadt Ennepetal - Jugendamt", "05954008 Stadt Ennepetal - Jugendamt", "06435014 Stadt Hanau - Jugendamt", "14625010 Landkreis Bautzen - Jugendamt", "14625020 Jugendamt", "16071055 Landkreis Weimarer Land - Jugendamt"]);
        assert!(of("standesamt").contains(&"16071055 Verwaltungsgemeinschaft Mellingen - Standesamt".to_owned()));
        // For Wohngeld the Landkreis can draw in its municipalities, and only some have.
        let wohngeld = of("wohngeldstelle");
        for expected in ["03251013 Samtgemeinde Schwaförden - Wohngeldbehörde", "03254008 Landkreis Hildesheim - Wohngeldbehörde", "03453012 Gemeinde Lastrup - Wohngeldbehörde"] {
            assert!(wohngeld.contains(&expected.to_owned()), "{expected}: {wohngeld:?}");
        }
        assert_eq!(of("asylblg_behoerde"), ["01051011 Kreis Dithmarschen", "03251013 Landkreis Diepholz", "03254008 Landkreis Hildesheim", "03453012 Landkreis Cloppenburg", "04011000 Amt für Soziale Dienste Bremen - Fachdienst Flüchtlinge, Integration & Familien - Wirtschaftliche Hilfen", "05954004 Stadt Breckerfeld", "05954008 Stadt Ennepetal", "06435014 Stadt Hanau", "14625010 Landkreis Bautzen", "14625020 Landkreis Bautzen", "16071055 Landkreis Weimarer Land"]);
        assert_eq!(of("asylblg_grund").len(), 11);
        assert!(of("standesamt").contains(&"01051011 Amt Burg-St. Michaelisdonn - Standesamt".to_owned()));
        assert!(of("buergeramt").contains(&"14625010 Gemeinde Arnsdorf - Meldebehörde".to_owned()));
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM authority WHERE source='destatis' AND name='Landkreis Bautzen'"), 1);
        // Later the portal names nobody for Breckerfeld any more: the card of Ennepetal serves it again.
        let state = |of: &dyn Fn(&str) -> Vec<String>| (count("SELECT count(*) FROM authority"), count("SELECT count(*) FROM caveat"), of("jugendamt"));
        let before = state(&of);
        assert_eq!(db.execute("DELETE FROM competence WHERE kind='jugendamt' AND area='05954004'", []).unwrap(), 1);
        load(&db, &path).unwrap();
        assert_eq!(state(&of), before);
        let text: String = db.query_row("SELECT v.text_de FROM caveat v JOIN authority a ON v.scope_key=CAST(a.id AS TEXT) WHERE v.scope_level='authority' AND a.name='Landkreis Bautzen'", [], |r| r.get(0)).unwrap();
        assert!(text.contains("§ 2 Abs. 1 Nr. 3 und Abs. 2 SächsFlüAG") && text.contains("nicht die des Fachamts") && text.contains("Aufnahmeeinrichtung"), "{text}");
        let before = count("SELECT count(*) FROM competence");
        load(&db, &path).unwrap();
        assert_eq!(count("SELECT count(*) FROM competence"), before);
    }

    /// 647 offices for registration stood in the register without any address: the portal gives none for them.
    #[test]
    fn an_office_without_an_address_gets_that_of_its_administration() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES ('01051012','010515163012','01051','Kuden','Kuden','kuden'),('01051013','010515163013','01051','Eggstedt','Eggstedt','eggstedt'),
                ('14625020','146250020020','14625','Bautzen, Stadt','Bautzen','bautzen'),('14625010','146250010010','14625','Arnsdorf','Arnsdorf','arnsdorf');
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at,email) VALUES (2,'buergeramt','Amt Burg-St. Michaelisdonn - Meldeamt','x','pvog','x',NULL),(3,'buergeramt','Einwohnermeldeamt','x','pvog','x','meldeamt@example.org'),
                (4,'standesamt','Standesamt','x','pvog','x',NULL),(5,'jugendamt','Jugendamt','x','pvog','x',NULL);
            INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (2,'buergeramt','gemeinde','01051012',0,'pvog'),(2,'buergeramt','gemeinde','01051013',0,'pvog'),(3,'buergeramt','gemeinde','14625020',0,'pvog'),
                (4,'standesamt','gemeinde','14625020',0,'pvog'),(4,'standesamt','gemeinde','14625010',0,'pvog'),(5,'jugendamt','gemeinde','14625020',0,'pvog');").unwrap();
        let places: Places = [("010515163", place("verband", "010515163", "", "Amt Burg-St. Michaelisdonn", "Amt")), ("14625020", place("gemeinde", "146250020020", "14625020", "Bautzen, Stadt", "Große Kreisstadt")),
            ("14625010", place("gemeinde", "146250010010", "14625010", "Arnsdorf", "Kreisangehörige Gemeinde"))].map(|(k, v)| (k.to_owned(), v)).into();
        let fallback = address_fallbacks(&db, &places).unwrap();
        assert_eq!(fallback, BTreeMap::from([(2,"010515163".into()),(3,"14625020".into())]));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("2026-12-23");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("addresses.jsonl"), places.values().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
        fs::write(path.join("http-requests.jsonl"), "").unwrap();
        write_receipt(&path, "destatis-addresses");
        bodies::load(&db, &path, &serde_json::json!({})).unwrap();
        let of = |id: i64| db.query_row("SELECT coalesce(street,'')||'|'||coalesce(plz,'')||'|'||coalesce(email,'') FROM authority WHERE id=?", [id], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!((of(2).as_str(), of(3).as_str()), ("Markt 1|01234|", "Markt 1|01234|meldeamt@example.org"));
        let email: String = db.query_row("SELECT d.email FROM administration d JOIN authority_body b ON b.body_key=d.key WHERE b.authority_id=2", [], |r|r.get(0)).unwrap();
        assert_eq!(email,"post@example.org");
        // One for two towns belongs to neither for certain. The Jugendamt is one of the Kreis.
        assert_eq!((of(4).as_str(), of(5).as_str()), ("||", "||"));
        let notes: i64 = db.query_row("SELECT count(*) FROM caveat WHERE scope_level='authority' AND scope_key IN ('2','3') AND source='destatis' AND matter IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(notes, 2);
    }

    #[test]
    fn trade_notification_follows_the_land_rule_and_the_recorded_saxon_seat() {
        let mut places = Places::new();
        for (level, ars, ags, name, kind) in [
            ("gemeinde","145215139080","14521080","Bockau","Gemeinde"),
            ("gemeinde","145215139700","14521700","Zschorlau","Gemeinde"),
            ("verband","145215139","","Verwaltungsgemeinschaft Zschorlau","Verwaltungsgemeinschaft"),
            ("gemeinde","145235131230","14523230","Mühlental","Gemeinde"),
            ("gemeinde","081275006025","08127025","Gaildorf, Stadt","Stadt"),
            ("gemeinde","120605003034","12060034","Breydin","Gemeinde"),
            ("verband","120605003","","Amt Biesenthal-Barnim","Amt"),
            ("gemeinde","160745052037","16074037","Hainspitz","Gemeinde"),
            ("kreis","16074","","Saale-Holzland-Kreis","Landkreis"),
        ] {
            let key = if level == "gemeinde" { ags } else { ars };
            places.insert(key.to_owned(), place(level,ars,ags,name,kind));
        }
        let resolve = |ags: &str| {
            let rule = rule("gewerbeamt",ags)?;
            body(rule, ags, s(&places[ags],"ars"), &places).map(|p|s(p,"ars").to_owned())
        };
        assert_eq!(resolve("14521080").as_deref(),Some("145215139700"));
        assert_eq!(resolve("14521700").as_deref(),Some("145215139700"));
        for kind in ["buergeramt", "standesamt"] {
            let r = rule(kind, "14521080").unwrap();
            let p = body(r, "14521080", "145215139080", &places).unwrap();
            assert_eq!(p["ags"], "14521700", "{kind}");
        }
        assert_eq!(resolve("14523230"),None); // Schöneck missing in this fragment
        assert_eq!(resolve("08127025").as_deref(),Some("081275006025"));
        assert_eq!(resolve("12060034").as_deref(),Some("120605003"));
        assert_eq!(resolve("16074037").as_deref(),Some("16074"));
        assert!(rule("gewerbeamt","16074018").is_none()); // Eisenberg has its own Gewerbebehörde
        assert!(rule("gewerbeamt","09162000").is_none());
    }

    #[test]
    fn a_chamber_can_receive_the_form_without_being_the_municipal_office() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES
                (1,'gewerbeamt','Recht und Handwerksrolle','x','pvog','2026-06-01'),
                (2,'gewerbeamt','Gewerbeamt','y','pvog','2026-06-01');
            INSERT INTO authority_external_id(authority_id,scheme,value) VALUES
                (1,'pvog_oe','L100022.OE.6052697'),(2,'pvog_oe','L100022.OE.100');
            INSERT INTO competence(authority_id,kind,level,area,rank,source,source_ref) VALUES
                (1,'gewerbeamt','gemeinde','08127025',0,'pvog','L100022.LB.987-99058017060000@081275006025'),
                (2,'gewerbeamt','gemeinde','08127026',0,'pvog','L100022.LB.987-99058017060000@081275006026'),
                (1,'other','gemeinde','08127025',0,'pvog','other');").unwrap();
        remove_chambers(&db, "2026-12-23").unwrap();
        assert_eq!(db.query_row("SELECT authority_id FROM competence WHERE kind='gewerbeamt'", [], |r| r.get::<_,i64>(0)).unwrap(), 2);
        assert_eq!(db.query_row("SELECT count(*) FROM authority WHERE valid_to IS NULL", [], |r| r.get::<_,i64>(0)).unwrap(), 2);
    }

    #[test]
    fn every_rule_names_its_norm_and_its_source() {
        let mut seen = std::collections::BTreeSet::new();
        for r in DATA["rules"].as_array().unwrap().iter().chain(TRADE["rules"].as_array().unwrap()) {
            assert!(seen.insert((s(r, "kind"), s(r, "land"), r["areas"].to_string())), "{r}");
            assert!((matches!(s(r, "level"), "kreis" | "amt" | "gemeinde") || s(&r["office"], "plz").len() == 5) && s(r, "url").starts_with("https://") && !s(r, "norm").is_empty() && s(r, "land").len() == 2, "{r}");
            for ags in r["own"].as_array().into_iter().flatten() {
                assert!(string(ags).len() == 8 && string(ags).starts_with(s(r, "land")) && s(r, "level") == "kreis", "{ags}");
            }
        }
    }
}
