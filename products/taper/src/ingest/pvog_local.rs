//! The local office of a kind in the municipalities where the register had none, or only a body that is not
//! one: what the PVOG names there for the exact service of the kind (LeiKa key). The harvest of June searched
//! by words and kept the first unit, and the portal lists units by the alphabet: a Handwerkskammer before
//! "Markt …", an Einheitlicher Ansprechpartner before the Gewerbeamt.
//! The snapshot keeps every unit the portal names (acquire/local.rs). Which of them answers is decided here.
use super::*;
use regex::Regex;
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const BASE: &str = "https://pvog.fitko.net/suchdienst/api";
pub(super) const METHOD: &str = "pvog_local_service";
/// How the offices of a kind are found among the units of the portal.
struct Rule {
    kind: &'static str,
    /// The services that stand for the kind. The next one is asked for only where the ones before name no office.
    services: &'static [&'static str],
    /// Services of the same office, asked for last. A unit named only there must have a title that fits, and
    /// be no body above the districts.
    further: &'static [&'static str],
    further_fit: u8,
    /// Titles of such offices, titles that go with them, and titles of units that decide about something else.
    best: Regex,
    fair: Regex,
    other: Regex,
    /// What a title without any such word must have to count: the name of the body itself.
    bare: Regex,
}
static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rx = |s: &str| Regex::new(&format!("(?i){s}")).unwrap();
    let nothing = r"\z\A.";
    vec![
        Rule {
            kind: "gewerbeamt",
            services: &["99050012104000"],                 // Gewerbe anmelden
            further: &["99050012071000", "99050012070000"], // ummelden, abmelden (§ 14 Abs. 1 GewO)
            further_fit: 3,
            best: rx("gewerbe"),
            fair: rx("ordnung"),
            other: rx(nothing),
            bare: rx(""),
        },
        Rule {
            kind: "sozialamt",
            // Hilfe zum Lebensunterhalt, Grundsicherung im Alter und bei Erwerbsminderung
            services: &["99107012017000", "99107009017000"],
            // Bestattungskosten (§ 74 SGB XII), Hilfen zur Gesundheit, Hilfe zur Pflege
            further: &["99101014080000", "99107013017000", "99107014017000"],
            further_fit: 2,
            best: rx(r"lebensunterhalt|sozialhilfe|sozialamt|SGB\s*XII|grundsicherung|existenzsicher|(?:soziale|materielle) (?:hilfe|leistung|sicherung)"),
            fair: rx("sozial"),
            other: rx("eingliederung|teilhabe|behinder|pflege|betreuung|migration|asyl|flücht|jugend|wohngeld|bafög|unterhaltsvor|rente"),
            bare: rx(""),
        },
        Rule {
            kind: "asylblg_behoerde",
            services: &["99107029017000"], // Leistungen nach dem Asylbewerberleistungsgesetz
            further: &[],
            further_fit: 0,
            best: rx("asyl|flücht|migration|zuwander|integration"),
            fair: rx("sozial|leistung|grundsicherung"),
            other: rx("ausländer(?:behörde|recht|wesen|angelegenheit)|duldung|gestattung|aufenthalt|einbürger|jugend|kita|teilhabe|pflege|wohngeld|ordnung"),
            bare: rx(""),
        },
        Rule {
            kind: "standesamt",
            // Eheschließung anmelden, Geburt anzeigen, Sterbefall anzeigen
            services: &["99059001104000", "99027006261000", "99101011261000"],
            further: &["99059004012000"], // Eheurkunde
            further_fit: 1,
            best: rx("standesamt|personenstand|eheschließ|heirat|trauung"),
            fair: rx("bürger|einwohner|melde|ordnung"),
            other: rx("kfz|zulassung|friedhof"),
            bare: BODY.clone(),
        },
        Rule {
            kind: "jugendamt",
            // Beistandschaft, Hilfe zur Erziehung
            services: &["99016001000000", "99060006080000"],
            // Beistand in Fragen des Unterhalts, gemeinsame Sorge
            further: &["99072002077000", "99013005026000"],
            further_fit: 0,
            best: rx("jugend(?:amt|hilfe|\\b)"),
            fair: rx("famil|sozial(?:e|er) dienst|sozialpädagog|sozialzentrum|sozialraum|kindschaft|beistand|vormund|erziehung"),
            other: rx("kita|kindertag|tagespflege|elterngeld|unterhaltsvor|bafög|standesamt|sport|schul|jugend(?:arbeit|pflege|zentrum|haus)|gericht|notar"),
            // The Kreis has the Jugendamt, a town only where the law of the Land lets it.
            bare: rx(r"kreis|landratsamt|region"),
        },
        Rule {
            kind: "buergeramt",
            // Wohnsitz anmelden (auch als Hauptwohnung), Personalausweis, Meldebescheinigung
            services: &["99115005104000", "99115005104001", "99008001012000", "99115009001000"],
            further: &[],
            further_fit: 0,
            best: rx("bürger(?:büro|amt|service|dienst|zentrum)|einwohner|melde(?:amt|behörde|wesen|stelle)|passamt|ausweis"),
            fair: rx("bürger|ordnung|melde|service"),
            other: rx("bürgermeister|gewerbe|finanz|kfz|zulassung|standesamt$"),
            bare: BODY.clone(),
        },
    ]
});
static HOTLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)hotline").unwrap());
// "Amt Kellinghusen" is a body, "Amt für Soziales" is none.
static BODY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:[Ss]tadt|[Gg]emeinde(?:verwaltung)?|Verwaltungsgemeinschaft|[Kk]reis(?:verwaltung)?|Landratsamt|Amtsverwaltung|Magistrat|Markt|Regionalverband|Bezirksamt)\b|\bAmt [A-ZÄÖÜ]").unwrap()
});
// The word before the name of the branch.
static BRANCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:sozialzentrum|standort|standesamt bremen)\b").unwrap());

impl Rule {
    /// How well a title fits the kind: 0 is best.
    fn fit(&self, title: &str) -> u8 {
        match (self.best.is_match(title), self.fair.is_match(title), self.other.is_match(title)) {
            (true, _, false) => 0,
            (_, true, false) => 1,
            (true, _, true) => 2,
            (false, _, false) => 3,
            (false, _, true) => 4,
        }
    }
}
pub(super) fn fit(kind: &str, title: &str) -> u8 {
    rule(kind).map_or(4, |r| r.fit(title))
}
pub(super) fn titles_url(ars: &str, service: &str) -> String {
    format!("{BASE}/v2/organisationunits/titles?ars={ars}&lbId={service}")
}
pub(super) fn evidence<'a>(reference: &'a str, url: &'a str, date: &'a str) -> pvog::AssignmentSource<'a> {
    pvog::AssignmentSource { name: "pvog", date, reference, url, derivation: Some(METHOD) }
}
fn rule(kind: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.kind == kind)
}
pub fn kinds() -> Vec<&'static str> {
    RULES.iter().map(|r| r.kind).collect()
}
/// The services to ask for, in this order.
pub fn services(kind: &str) -> Vec<&'static str> {
    rule(kind).into_iter().flat_map(|r| r.services.iter().chain(r.further)).copied().collect()
}
/// An unconditional local assignment, as opposed to a referral (role 03).
/// The collector and the importer must agree on what a recheck can confirm.
pub fn responsible(kind: &str, u: &Value) -> bool {
    let title = s(u, "title");
    matches!(s(u, "role"), "01" | "02")
        && u["public"] == true
        && u["conditions"] == 0
        && !title.trim().is_empty()
        && !s(u, "oe").is_empty()
        && !s(u, "oe").starts_with('B')
        && !HOTLINE.is_match(title)
        && !excludes_local_unit(kind, title, s(u, "service"))
}
/// The units that can answer for the kind, in the portal's order and with how well their title fits:
/// competent for everybody there and no body of another level.
fn fitting<'a>(kind: &str, units: &'a [Value]) -> Vec<(u8, &'a Value)> {
    let Some(rule) = rule(kind) else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    units
        .iter()
        .filter(|u| responsible(kind, u))
        .map(|u| (rule.fit(s(u, "title")), u))
        .filter(|(fit, u)| *fit <= 2 || rule.bare.is_match(s(u, "title")))
        .filter(|(fit, u)| !rule.further.contains(&s(u, "leika")) || (*fit <= rule.further_fit && !pvog::above_districts(s(u, "title"))))
        .filter(|(_, u)| seen.insert(s(u, "oe")))
        .collect()
}
/// The unit that answers for the kind among those the portal names for its service. Of two that fit alike the
/// one whose title names its body, then the portal's first.
pub fn best<'a>(kind: &str, units: &'a [Value]) -> Option<&'a Value> {
    fitting(kind, units).into_iter().min_by_key(|(fit, u)| (*fit, !BODY.is_match(s(u, "title")))).map(|(_, u)| u)
}
/// Whether no other service need be asked for: a unit is named for the kind itself, or one of the best titles.
pub fn settled(kind: &str, units: &[Value]) -> bool {
    rule(kind).is_some_and(|r| fitting(kind, units).iter().any(|(fit, u)| *fit == 0 || !r.further.contains(&s(u, "leika"))))
}
/// That unit, and with it the other branches of the same office: each has its part of the town, and the
/// portal does not say which.
pub fn offices<'a>(kind: &str, units: &'a [Value]) -> Vec<&'a Value> {
    let branch = |u: &'a Value| {
        let title = s(u, "title");
        BRANCH.find(title).map(|m| &title[..m.end()])
    };
    let Some(one) = best(kind, units) else {
        return Vec::new();
    };
    let mut all = vec![one];
    if branch(one).is_some() {
        all.extend(fitting(kind, units).into_iter().map(|(_, u)| u).filter(|u| *u != one && branch(u) == branch(one)));
    }
    all
}
/// What the answer leaves out: other units that fit as well, or the one-stop shop where the portal names no
/// Gewerbeamt.
pub(super) fn note(kind: &str, offices: &[&Value], units: &[Value]) -> Option<String> {
    let [one] = offices else {
        let shop = units.iter().map(|u| s(u, "title")).find(|t| offices.is_empty() && kind == "gewerbeamt" && pvog::one_stop_shop(t))?;
        return Some(format!("Ein Gewerbeamt nennt das Verwaltungsportal hier nicht. Die Gewerbeanzeige nimmt auch der Einheitliche Ansprechpartner entgegen und leitet sie weiter (§ 6b Abs. 1 GewO, § 71b Abs. 1 VwVfG): {shop}."));
    };
    let all = fitting(kind, units);
    let fit = all.iter().find(|(_, u)| u == one)?.0;
    let shown = s(one, "title");
    let others: Vec<&str> = all.iter().filter(|(f, _)| *f == fit).map(|(_, u)| s(u, "title")).filter(|t| !t.contains(shown) && !shown.contains(t)).collect();
    (!others.is_empty()).then(|| {
        format!("Das Verwaltungsportal nennt für diese Leistung hier mehrere passende Stellen. Angezeigt wird die erste, genannt ist auch: {}.", others.join("; "))
    })
}
/// Municipalities without an office of the kind, for the collector.
pub fn uncovered(db: &Connection, kind: &str) -> Result<BTreeSet<String>> {
    geo::uncovered(db, kind)
}

pub(super) fn check_service(kind: &str, ars: &str, service: &Value) -> Result<()> {
    let statewide = service["statewide"] == true
        && service["territory"] == json!([format!("{}0000000000", &ars[..2])])
        && s(service, "queried_ars").get(..2) == ars.get(..2);
    anyhow::ensure!(
        services(kind).contains(&s(service, "leika")) && (statewide || s(service, "queried_ars") == ars),
        "{} is no service for {kind} in {ars}",
        s(service, "id")
    );
    Ok(())
}
/// A card of the register for this very unit, if it still reads the same. A closed one is opened again with
/// `reopen`: what a search by words had misplaced can be the right office elsewhere.
fn known(db: &Connection, oe: &str, record: &Value, reopen: bool) -> Result<Option<i64>> {
    let addresses = record["location"]["addresses"].as_array();
    let postcodes: Vec<&str> = addresses.into_iter().flatten().map(|a| s(a, "zip")).collect();
    let card = db
        .prepare_cached(
            "SELECT a.id,a.name,coalesce(a.plz,'') FROM authority a JOIN authority_external_id e ON e.authority_id=a.id
             WHERE e.scheme='pvog_oe' AND e.value=?1 AND (a.valid_to IS NULL OR ?2) ORDER BY a.valid_to IS NULL DESC,a.id DESC LIMIT 1",
        )?
        .query_row(rusqlite::params![oe, reopen], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .optional()?;
    let id = card
        .filter(|(_, name, plz)| name == pvog::title(record) && (postcodes.contains(&plz.as_str()) || postcodes.is_empty() && plz.is_empty()))
        .map(|(id, ..)| id);
    if let Some(id) = id.filter(|_| reopen) {
        db.prepare_cached("UPDATE authority SET valid_to=NULL WHERE id=? AND valid_to IS NOT NULL")?.execute([id])?;
    }
    Ok(id)
}

/// Fills the kinds in `wanted`. The build comes here twice: cards of kinds that joined later (`reopen`) follow
/// all others.
pub(super) fn load(db: &Connection, path: &Path, wanted: &[&str], reopen: bool) -> Result<()> {
    let date = day(path)?;
    verified(path, "pvog-local", &["local.jsonl", "units.jsonl", "http-requests.jsonl"])?;
    let mut records = HashMap::new();
    stream(&path.join("units.jsonl"), |mut r| {
        records.insert(s(&r, "oe_id").to_owned(), r["detail"].take());
        Ok(())
    })?;
    let mut missing = HashMap::new();
    for kind in kinds() {
        missing.insert(kind, geo::uncovered(db, kind)?);
    }
    let mut seen = BTreeSet::new();
    let mut cards = HashMap::new();
    let mut new: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
    stream(&path.join("local.jsonl"), |row| {
        let (ags, ars, kind) = (s(&row, "ags"), s(&row, "ars"), s(&row, "kind"));
        geo::check_region(ags, ars)?;
        anyhow::ensure!(seen.insert((ags.to_owned(), kind.to_owned())), "{ags} twice for {kind}");
        for service in row["services"].as_array().context("missing services")? {
            check_service(kind, ars, service)?;
        }
        if !missing.get(kind).with_context(|| format!("no rule for {kind}"))?.contains(ags) || !wanted.contains(&kind) {
            return Ok(());
        }
        let units = row["units"].as_array().context("missing units")?;
        let chosen = offices(kind, units);
        if let Some(text) = note(kind, &chosen, units) {
            exec(db, "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('gemeinde',?,?,'info',?,'pvog')", &[json!(ags), json!(kind), json!(text)])?;
        }
        for unit in chosen {
            let (oe, service) = (s(unit, "oe"), s(unit, "service"));
            let id = match cards.get(oe) {
                Some(id) => *id,
                None => {
                    let record = records.get(oe).with_context(|| format!("no record of {oe}"))?;
                    let id = match known(db, oe, record, reopen)? {
                        Some(id) => id,
                        None => {
                            let id = pvog::card(db, oe, record, date)?;
                            new.insert(id, BTreeSet::new());
                            id
                        }
                    };
                    cards.insert(oe.to_owned(), id);
                    id
                }
            };
            if let Some(kinds) = new.get_mut(&id) {
                kinds.insert(kind.to_owned());
            }
            pvog::add_assignment(db, id, kind, "gemeinde", ags, 0, evidence(&format!("{service}@{ars}"), &titles_url(ars, service), date))?;
        }
        Ok(())
    })?;
    for (id, kinds) in new.iter().filter(|(_, kinds)| kinds.len() == 1) {
        exec(db, "UPDATE authority SET kind=? WHERE id=?", &[json!(kinds.first()), json!(id)])?;
    }
    // The chapters of the SGB XII follow from the Sozialamt as they did for the offices known before.
    benefits::derive(db, Some(METHOD))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(title: &str) -> Value {
        json!({"service":"L1.LB.1","oe":format!("L1.OE.{title}"),"title":title,"role":"02","public":true,"conditions":0})
    }

    /// Real lists of the portal, in its order (23 December 2026).
    #[test]
    fn the_office_of_the_kind_is_chosen_not_the_first_by_the_alphabet() {
        for (kind, place, units, expected) in [
            ("gewerbeamt", "Walpertskirchen", vec!["Handwerkskammer für München und Oberbayern", "Industrie- und Handelskammer für München und Oberbayern", "Verwaltungsgemeinschaft Hörlkofen - Sachgebiet 1.6 Gewerbewesen"], 2),
            ("gewerbeamt", "Osthofen", vec!["Einheitliche Ansprechpartner bei der Struktur- und Genehmigungsdirektion Süd", "Fachbereich 5 - Bürgerservice", "Gewerbeamt", "Verbandsgemeinde Wonnegau"], 2),
            ("gewerbeamt", "Königshügel", vec!["Einheitlicher Ansprechpartner Schleswig-Holstein", "Fachteam 2.3 Ordnung, Sicherheit", "Leitung Fachdienst 2 - Bürgerdienste"], 1),
            ("gewerbeamt", "Melle", vec!["Einheitlicher Ansprechpartner Landkreis und Stadt Osnabrück", "Einheitsgemeinde Melle, Stadt", "Gewerbe"], 2),
            ("sozialamt", "Saarbrücken", vec!["Ministerium für Arbeit, Soziales, Frauen und Gesundheit - Referat B 4", "Regionalverband Saarbrücken - Fachdienst 50 – Sozialamt"], 1),
            ("sozialamt", "Sevenig", vec!["Kreisverwaltung Eifelkreis Bitburg-Prüm - Eingliederungshilfe", "Verbandsgemeinde Südeifel - Soziales"], 1),
            ("sozialamt", "Ehweiler", vec!["Abteilung 4 - Soziales", "Referat 40 - Leistungen zur Sicherung des Lebensunterhalts"], 1),
            ("sozialamt", "Düsseldorf", vec!["Fachbereich Unterstützung im Alter , bei Pflegebedürftigkeit"], 0),
            // Of two that fit alike the one that names its body: it is the first line of a letter.
            ("gewerbeamt", "Alsbach", vec!["Einheitliche Ansprechpartner bei der Struktur- und Genehmigungsdirektion Nord", "Fachbereich 3", "Verbandsgemeindeverwaltung Ransbach-Baumbach"], 2),
            ("sozialamt", "Labenz", vec!["Amt für Soziale Hilfen", "Amt Sandesneben-Nusse - Sozialamt", "Grundsicherung"], 1),
            ("sozialamt", "Pinneberg", vec!["Stadt Pinneberg", "Fachdienst Existenzsicherung, Wohngeld und Ausbildungsförderung"], 1),
            ("asylblg_behoerde", "Poppenhausen", vec!["Kreis Fulda", "Kreisverwaltung Fulda - Fachdienst  Zuwanderung", "Regierungspräsidium Gießen - Dezernat 73 - Sozialleistungen"], 1),
            ("asylblg_behoerde", "Oldenbüttel", vec!["Amt Mittelholstein - Fachdienst - Soziale Sicherung", "Kreis Rendsburg-Eckernförde"], 0),
            ("asylblg_behoerde", "Germaringen", vec!["Landratsamt Ostallgäu", "Regierung von Schwaben - Sachgebiet 14.1 - ANKER-Einrichtung, Asyl"], 0),
            ("asylblg_behoerde", "Ewighausen", vec!["Ausländerbehörde", "Fachbereich 3 Bürgerdienste"], 1),
            ("asylblg_behoerde", "Altrip", vec!["Kreisverwaltung Rhein-Pfalz-Kreis - (22) Asyl / Duldung /Gestattung", "Kreisverwaltung Rhein-Pfalz-Kreis - (41) Sozialhilfe"], 1),
            ("standesamt", "Groß-Bieberau", vec!["Stadtverwaltung Groß-Bieberau", "Stadtverwaltung Groß-Bieberau - Einwohnermeldeamt / Passamt"], 1),
            ("standesamt", "Sierscheid", vec!["3 - Ordnung, Soziales und Schulen", "Standesamt"], 1),
            ("jugendamt", "Quedlinburg", vec!["Landkreis Harz - Kindertagesbetreuung", "Landkreis Harz - Jugendamt"], 1),
            ("buergeramt", "Bünsdorf", vec!["Amt Hüttener Berge - Finanzen", "Amt Hüttener Berge - Einwohnermeldeamt"], 1),
        ] {
            let list: Vec<_> = units.iter().map(|t| unit(t)).collect();
            assert_eq!(best(kind, &list).map(|u| s(u, "title")), Some(units[expected]), "{kind} {place}");
        }
    }

    /// Hesse knows no Jugendamt in Calden, and a cemetery does not marry anybody. The law of the Land names the
    /// body then (competent_bodies.rs).
    #[test]
    fn a_unit_without_a_word_for_the_kind_must_at_least_name_the_body() {
        for (kind, title, answers) in [
            ("jugendamt", "Gemeinde Calden - Bürgerbüro", false), ("jugendamt", "Stadt Langenselbold - Soziales, Kultur, Personal", false), ("jugendamt", "Unterhaltssicherung", false),
            ("jugendamt", "Landkreis Wolfenbüttel", true), ("jugendamt", "Landratsamt Heilbronn", true), ("jugendamt", "Landkreis Rostock - Sachgebiet Sozialpädagogischer Dienst Süd", true), ("jugendamt", "Sozialzentrum Nord", true),
            ("standesamt", "Friedhof", false), ("standesamt", "Bauamt", false), ("standesamt", "Amt Trave-Land", true), ("standesamt", "Stadt Hilden", true),
            ("buergeramt", "Gewerbeamt", false), ("buergeramt", "Steuerung", false), ("buergeramt", "Verwaltungsgemeinschaft Aiterhofen", true),
            ("asylblg_behoerde", "Fachbereich 3 Bürgerdienste", true), ("asylblg_behoerde", "Ausländeramt", true), ("gewerbeamt", "Fachbereich 3", true),
        ] {
            assert_eq!(best(kind, &[unit(title)]).is_some(), answers, "{kind} {title}");
        }
    }

    /// Bremen has four centres, each for its part of the town. The portal does not say which is whose.
    #[test]
    fn branches_of_one_office_all_stay() {
        let count = |kind: &str, titles: &[&str]| offices(kind, &titles.iter().map(|t| unit(t)).collect::<Vec<_>>()).len();
        assert_eq!(count("sozialamt", &["Amt für Soziale Dienste Sozialzentrum 1 - Nord - Bereich Soziales", "Amt für Soziale Dienste Sozialzentrum 2 - Gröpelingen / Walle - Bereich Soziales", "Eingliederungshilfe"]), 2);
        assert_eq!(count("sozialamt", &["Amt für Soziale Hilfen Standort Eutin", "Amt für Soziale Hilfen Standort Oldenburg", "Amt für Soziale Hilfen Standort Ratekau"]), 3);
        assert_eq!(count("sozialamt", &["Fachbereich 5 - Soziales und Generationen", "Fachgebiet 5.4 - Soziale Angelegenheiten"]), 1);
        assert_eq!(count("gewerbeamt", &["Handwerkskammer Ulm"]), 0);
    }

    /// Where the portal names nobody for the services of the kind, a neighbouring one can name its office.
    #[test]
    fn a_unit_of_a_further_service_answers_only_by_its_title() {
        for (kind, place, leika, title, answers) in [
            ("sozialamt", "Gifhorn", "99107014017000", "Landkreis Gifhorn - 5.2 - Leistungen zum Lebensunterhalt", true),
            ("sozialamt", "Stuhr", "99101014080000", "Fachdienst 50 Soziales", true),
            ("sozialamt", "Stuhr", "99107014017000", "Hilfe zur Pflege (stationär)", false),
            ("sozialamt", "Stuhr", "99107013017000", "Hilfe zur Gesundheit", false),
            ("sozialamt", "Duisburg", "99107014017000", "Landesamt für Soziales - Hilfe zur Pflege", false),
        ] {
            let mut u = unit(title);
            u["leika"] = json!(leika);
            assert!(services(kind).contains(&leika));
            assert_eq!(best(kind, &[u]).is_some(), answers, "{place}: {title}");
        }
        assert!(best("sozialamt", &[unit("Stadt Remscheid")]).is_some());
        // Darmstadt: the costs of a funeral lead to one department of the office, the next service to the right one.
        let of = |leika: &str, title: &str| {
            let mut u = unit(title);
            u["leika"] = json!(leika);
            u
        };
        let mut units = vec![of("99101014080000", "Amt für Soziales und Prävention, Abteilung Altenhilfe")];
        assert!(!settled("sozialamt", &units));
        units.push(of("99107013017000", "Amt für Soziales und Prävention, Abteilung Existenzsicherung SGB XII"));
        assert!(settled("sozialamt", &units));
        assert_eq!(best("sozialamt", &units), Some(&units[1]));
        assert!(settled("sozialamt", &[unit("Stadt Remscheid")]));
    }

    #[test]
    fn a_contact_point_or_a_unit_for_special_cases_is_not_the_office() {
        assert!(best("sozialamt", &[unit("Sozialamt")]).is_some());
        for (key, value) in [("role", json!("03")), ("public", json!(false)), ("conditions", json!(1)), ("title", json!("")), ("oe", json!("B100019.OE.1")), ("title", json!("Hotline \"Arbeiten und Leben in Deutschland\""))] {
            let mut other = unit("Sozialamt");
            other[key] = value;
            assert!(best("sozialamt", &[other]).is_none(), "{key}");
        }
    }

    /// Two villages of one district. The first has its office already. The second gets the one of the snapshot
    /// for the kind and for the chapters of the SGB XII that follow from it. The next build adds nothing.
    #[test]
    fn only_a_municipality_without_an_office_gets_one() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF;
            INSERT INTO gemeinde(ags,ars,kreis_ags,name,name_simple,name_norm) VALUES
                ('07336018','073365004018','07336','Ehweiler','Ehweiler','ehweiler'), ('07336089','073365004089','07336','Rutsweiler','Rutsweiler','rutsweiler');
            INSERT INTO authority(id,kind,name,name_norm,source,fetched_at) VALUES (5,'sozialamt','Sozialamt','sozialamt','pvog','x');
            INSERT INTO competence(authority_id,kind,level,area,rank,source) VALUES (5,'sozialamt','gemeinde','07336018',0,'pvog');").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-12-23");
        fs::create_dir(&path).unwrap();
        let service = json!([{"id":"L1.LB.1","leika":"99107012017000","queried_ars":"073365004018","statewide":true,"territory":["070000000000"]}]);
        let row = |ags: &str, ars: &str| json!({"ags":ags,"ars":ars,"kind":"sozialamt","services":service,"units":[unit("Abteilung 4 - Soziales"), unit("Referat 40 - Sicherung des Lebensunterhalts")]}).to_string();
        let detail = |t: &str| json!({"oe_id":format!("L1.OE.{t}"),"detail":{"title":t,"location":{"addresses":[{"type":"Hausanschrift","street":"Trierer Straße 49","zip":"66869","city":"Kusel"}]}}}).to_string();
        fs::write(path.join("local.jsonl"), [row("07336018", "073365004018"), row("07336089", "073365004089")].join("\n")).unwrap();
        fs::write(path.join("units.jsonl"), detail("Referat 40 - Sicherung des Lebensunterhalts")).unwrap();
        fs::write(path.join("http-requests.jsonl"), "").unwrap();
        write_receipt(&path, "pvog-local");
        load(&db, &path, &["sozialamt"], false).unwrap();
        let rows = || db.prepare("SELECT c.kind,c.area,a.name,a.street,coalesce(c.derivation,'') FROM competence c JOIN authority a ON a.id=c.authority_id ORDER BY c.area,c.kind").unwrap()
            .query_map([], |r| Ok([r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get::<_, Option<String>>(3)?.unwrap_or_default(), r.get(4)?])).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        let expected = |kind: &str, by: &str| [kind.to_owned(), "07336089".into(), "Referat 40 - Sicherung des Lebensunterhalts".into(), "Trierer Straße 49".into(), by.into()];
        let derived = "pvog_local_service;benefit_kind_from_register_office";
        assert_eq!(rows(), [
            ["sozialamt".to_owned(), "07336018".into(), "Sozialamt".into(), String::new(), String::new()],
            expected("sgb12_kap3_ortlich", derived), expected("sgb12_kap4", derived), expected("sgb12_kap5_9_ortlich", derived),
            expected("sozialamt", "pvog_local_service"),
        ]);
        let kind: String = db.query_row("SELECT kind FROM authority WHERE street IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(kind, "sozialamt");
        load(&db, &path, &["sozialamt"], false).unwrap();
        assert_eq!(rows().len(), 5);
        fs::write(path.join("units.jsonl"), "{}").unwrap();
        assert!(load(&db, &path, &["sozialamt"], false).is_err(), "a changed file does not pass");
    }

    #[test]
    fn what_else_the_portal_names_is_said() {
        let note = |kind: &str, titles: &[&str]| {
            let units: Vec<_> = titles.iter().map(|t| unit(t)).collect();
            note(kind, &offices(kind, &units), &units)
        };
        assert_eq!(note("gewerbeamt", &["Gewerbeamt", "Einheitlicher Ansprechpartner Schleswig-Holstein"]), None);
        assert_eq!(note("gewerbeamt", &["Landesverwaltungsamt Sachsen-Anhalt - Stabsstelle Einheitlicher Ansprechpartner"]).unwrap(),
            "Ein Gewerbeamt nennt das Verwaltungsportal hier nicht. Die Gewerbeanzeige nimmt auch der Einheitliche Ansprechpartner entgegen und leitet sie weiter (§ 6b Abs. 1 GewO, § 71b Abs. 1 VwVfG): Landesverwaltungsamt Sachsen-Anhalt - Stabsstelle Einheitlicher Ansprechpartner.");
        assert_eq!(note("sozialamt", &["Fachbereich 5 - Soziales und Generationen", "Fachgebiet 5.4 - Soziale Angelegenheiten", "Wohngeld"]).unwrap(),
            "Das Verwaltungsportal nennt für diese Leistung hier mehrere passende Stellen. Angezeigt wird die erste, genannt ist auch: Fachgebiet 5.4 - Soziale Angelegenheiten.");
        assert_eq!(note("sozialamt", &["Amt Berkenthin", "Amt Berkenthin - Bürgerbüro"]), None);
        assert_eq!(note("sozialamt", &["Amt für Soziale Hilfen Standort Eutin", "Amt für Soziale Hilfen Standort Oldenburg"]), None);
    }
}
