//! Whose office it is. The portal calls thousands of offices only "Standesamt" or "Leistung" and names no body above
//! them. The body is one of those that govern the place: the municipality, its association or its Kreis. Mail, website
//! and address of the office decide which, compared with the directory of the Federal Statistical Office. An office
//! that fits none, or two alike, keeps the name it has.
use super::{competent_bodies::official_name, day, s, stream, verified};
use crate::store::{norm_street, normalize};
use anyhow::Result;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::LazyLock,
};
mod contacts;
pub(super) mod published;

/// Tasks of the municipality or its association in every Land.
const MUNICIPAL: [&str; 3] = ["standesamt", "buergeramt", "gewerbeamt"];
/// Bodies of their own, or above the Kreise: the directory does not have them.
const OTHER_BODIES: [&str; 6] = ["jobcenter", "sgb2_traeger", "asylblg_aufnahme", "sgb12_ueberortlich", "bamf", "bundespolizei"];

/// Units for which the portal gives the mail of another town. Read against the directory on 23 December 2026: of
/// 12,313 offices with a mail this is the only one whose mail belongs to an administration it has nothing to do with.
const MAIL_OF_ANOTHER_TOWN: [(&str, &str, &str, &str); 1] = [("L100001.OE.9205838", "info@lorch-rhein.de", "Lorch", "06531011")];

#[derive(Default)]
struct Directory {
    places: BTreeMap<String, Value>,
    members: BTreeMap<String, Vec<String>>,
    domains: BTreeMap<String, Vec<String>>,
}
#[derive(Default)]
struct Office {
    name: String,
    city: String,
    plz: String,
    street: String,
    mail: String,
    web: String,
    kinds: BTreeSet<String>,
    without_address: bool,
    /// Municipal keys with the association their regional key names.
    places: BTreeMap<String, String>,
    kreise: BTreeSet<String>,
}
#[derive(Debug, PartialEq)]
struct Found {
    key: String,
    evidence: Vec<&'static str>,
}

/// The words that tell one place from another: "Bad Orb, Stadt" is "orb".
fn words(name: &str) -> BTreeSet<String> {
    const COMMON: [&str; 40] = [
        "stadt", "gemeinde", "markt", "landkreis", "kreis", "region", "bad", "sankt", "amt", "samtgemeinde", "verbandsgemeinde", "verbandsgemeindeverwaltung", "verwaltungsgemeinschaft", "verwaltungsverband",
        "gemeindeverwaltungsverband", "der", "die", "am", "an", "im", "in", "bei", "und", "ob", "vor", "von", "neu", "alt", "zu", "auf", "kreisstadt", "hansestadt", "landeshauptstadt", "vg", "gvv", "land", "eg", "flecken", "ost", "west",
    ];
    normalize(name).split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() > 1 && !COMMON.contains(w)).map(str::to_owned).collect()
}
/// "Lugau/Erzgeb.", "Schleife / Slepo" and "Singen (Hohentwiel)" are called by the first part alone.
fn called(name: &str) -> BTreeSet<String> {
    words(name.split(['(', '/']).next().unwrap_or(name))
}
fn host(web: &str) -> String {
    let web = web.trim().to_lowercase();
    let web = web.strip_prefix("https://").or(web.strip_prefix("http://")).unwrap_or(&web);
    let host = web.split(['/', ':', '?']).next().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host).to_owned()
}
fn within(host: &str, domain: &str) -> bool {
    !domain.is_empty() && (host == domain || host.strip_suffix(domain).is_some_and(|h| h.ends_with('.')))
}
/// "stadt-buehl.de" and "buehl.de" are the name of Bühl, "landkreis-calw.de" is not that of Calw.
fn is_named_after(host: &str, place: &str) -> bool {
    let label = host.rsplit('.').nth(1).unwrap_or_default();
    let own = ["stadt-", "gemeinde-", "markt-", "rathaus-", "stadt", "gemeinde"].iter().find_map(|p| label.strip_prefix(p).filter(|l| !l.is_empty())).unwrap_or(label);
    let plain = |v: &str| v.chars().filter(char::is_ascii_alphanumeric).collect::<String>();
    let name = normalize(place.split(['(', '/']).next().unwrap_or(place));
    // "Endingen am Kaiserstuhl" writes as endingen.de.
    let short = [" am ", " an ", " im ", " in ", " bei ", " ob ", " unter ", " vor ", " auf "].iter().filter_map(|w| name.split_once(w)).map(|n| n.0).min_by_key(|n| n.len()).unwrap_or(&name);
    host.matches('.').count() == 1 && !name.is_empty() && [label, own].iter().any(|l| plain(l) == plain(&name) || plain(l) == plain(short))
}

/// "Stadtverwaltung Trier - Bürgerdienste" says whose it is, and "Landratsamt Calw" is not the town.
fn says(name: &str, place: &Value) -> bool {
    let plain = |v: &str| normalize(&v.replace(',', " "));
    let (name, base) = (plain(name), normalize(s(place, "name")));
    let begins = |start: &str| name.strip_prefix(start).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()));
    let words: &[&str] = match s(place, "level") {
        "kreis" => &["landkreis", "kreis", "kreisverwaltung", "landratsamt"],
        "verband" => &["amt", "amtsverwaltung", "samtgemeinde", "verbandsgemeinde", "verbandsgemeindeverwaltung", "verwaltungsgemeinschaft", "vg", "verwaltungsverband", "gemeindeverwaltungsverband"],
        _ => &["stadt", "stadtverwaltung", "gemeinde", "gemeindeverwaltung", "markt", "flecken", "landeshauptstadt", "hansestadt", "universitatsstadt", "universitaetsstadt", "kreisstadt", "grosse kreisstadt", "magistrat der stadt", "einheitsgemeinde", "einheitsgemeinde stadt"],
    };
    !base.is_empty()
        && (begins(&plain(&official_name(place))) || s(place, "level") != "gemeinde" && (base.contains("kreis") || base.contains(' ')) && begins(&base) || words.iter().any(|w| begins(&format!("{w} {base}"))))
}

impl Directory {
    fn read(path: &Path) -> Result<Self> {
        let mut d = Directory::default();
        stream(&path.join("addresses.jsonl"), |v| {
            let key = if s(&v, "level") == "gemeinde" { s(&v, "ags") } else { s(&v, "ars") }.to_owned();
            if key.len() == 8 {
                d.members.entry(s(&v, "ars")[..9].to_owned()).or_default().push(key.clone());
            }
            d.insert(key, v);
            Ok(())
        })?;
        Ok(d)
    }
    fn insert(&mut self, key: String, place: Value) {
        if !s(&place, "domain").is_empty() {
            self.domains.entry(s(&place, "domain").to_owned()).or_default().push(key.clone());
        }
        self.places.insert(key, place);
    }
    fn in_the_house_of(&self, office: &Office, place: &Value) -> bool {
        !office.street.is_empty() && office.plz == s(place, "plz") && norm_street(&office.street) == norm_street(s(place, "street"))
    }
    /// The administrations that write under the domain of the office.
    fn writers(&self, office: &Office) -> &[String] {
        let keys = self.domains.get(&office.mail).map_or(&[][..], Vec::as_slice);
        // Administrations of several Kreise under one domain have only the same provider.
        if keys.iter().any(|k| k[..5] != keys[0][..5]) { &[] } else { keys }
    }
    fn place(&self, key: &str) -> Option<&Value> {
        self.places.get(key)
    }
    /// Amt, Samtgemeinde, Verbandsgemeinde and the like run the offices of their members.
    fn governs(&self, association: &str) -> bool {
        self.place(association).is_some_and(|v| match (s(v, "kind"), &association[..2]) {
            ("Erfüllende Gemeinde", _) | (_, "08") => false,
            ("Verwaltungsgemeinschaft", land) => land != "14",
            _ => true,
        })
    }
    /// In an agreed association one member does the work for the others: the one it has its name and house from.
    fn seat(&self, association: &str) -> Option<String> {
        let v = self.place(association)?;
        if association.starts_with("14") && v["kind"] == "Verwaltungsgemeinschaft" {
            return super::competent_bodies::saxon_seat(association, &self.places).map(|p| s(p, "ags").to_owned());
        }
        if self.governs(association) || s(v, "kind") == "Verwaltungsverband" {
            return None;
        }
        let named = words(s(v, "name"));
        let house = |v: &Value| (s(v, "plz").to_owned(), norm_street(s(v, "street")));
        let mut seats = self.members.get(association)?.iter().filter(|m| {
            self.place(m).is_some_and(|m| called(s(m, "name")).is_subset(&named) && house(m) == house(v))
        });
        seats.next().filter(|_| seats.next().is_none()).cloned()
    }
    fn candidates(&self, office: &Office) -> BTreeSet<String> {
        let mut keys = office.kreise.clone();
        for (ags, association) in &office.places {
            keys.extend([ags.clone(), association.clone(), ags[..5].to_owned()]);
            keys.extend(self.seat(association));
        }
        // A neighbour that does the work by agreement: the office has both its mail and its house.
        keys.extend(self.writers(office).iter().filter(|k| self.place(k).is_some_and(|v| self.in_the_house_of(office, v))).cloned());
        // An agreed association has no administration, and a free city is town and Kreis in one.
        keys.retain(|k| match k.len() {
            9 => self.governs(k) || self.place(k).is_some_and(|v| s(v, "kind") == "Verwaltungsverband"),
            5 => self.place(&format!("{k}000")).is_none(),
            _ => true,
        });
        keys.retain(|k| self.places.contains_key(k));
        keys
    }
    fn body(&self, office: &Office) -> Option<Found> {
        let candidates = self.candidates(office);
        // The mail of somebody else: one of the two is wrong, and nothing says which.
        let writers = self.writers(office);
        let named = candidates.iter().filter_map(|k| self.place(k)).any(|v| says(&office.name, v));
        if !named && !writers.is_empty() && !writers.iter().any(|k| candidates.contains(k) || k.len() == 5 && candidates.contains(&format!("{k}000")) || office.places.values().any(|a| a == k)) {
            return None;
        }
        let city = called(&office.city);
        let name = |key: &str| self.place(key).map(|v| called(s(v, "name"))).unwrap_or_default();
        let mut found = BTreeMap::<&str, (u8, Vec<&'static str>)>::new();
        for key in &candidates {
            let v = self.place(key)?;
            let domain = if self.domains.get(s(v, "domain")).is_some_and(|keys| keys.iter().any(|k| k[..5] != key[..5])) { "" } else { s(v, "domain") };
            // A domain the directory gives to nobody can still be the name of the town.
            let named = |host: &str| s(v, "domain").is_empty() && key.len() == 8 && !self.domains.contains_key(host) && is_named_after(host, s(v, "name"));
            let mut note = |points, what| {
                let entry = found.entry(key).or_default();
                entry.0 += points;
                entry.1.push(what);
            };
            if !office.mail.is_empty() && (within(&office.mail, domain) || named(&office.mail)) {
                note(2, "mail");
            }
            if !office.web.is_empty() && (within(&office.web, domain) || named(&office.web)) {
                note(1, "website");
            }
            if self.in_the_house_of(office, v) {
                note(2, "address");
            }
            if says(&office.name, v) {
                note(6, "name");
            }
        }
        let several = office.places.len() > 1;
        let pick = |key: &str| found.get(key).map(|f| Found { key: key.to_owned(), evidence: f.1.clone() });
        let Some(top) = found.values().map(|f| f.0).max() else { return self.by_task(office, &candidates, &city) };
        // An association in one house with a member, whose mail the directory does not know, is not behind it.
        let best: Vec<&str> = found
            .iter()
            .filter(|(k, f)| f.0 == top || several && k.len() == 9 && self.governs(k) && f.1.contains(&"address") && self.place(k).is_some_and(|v| s(v, "domain").is_empty()))
            .map(|(k, _)| *k)
            .collect();
        let associations: Vec<&str> = best.iter().copied().filter(|k| k.len() == 9 && (self.governs(k) || several)).collect();
        let towns: Vec<&str> = best.iter().copied().filter(|k| k.len() == 8).collect();
        let only = |keys: &[&str]| match keys {
            [one] => pick(one),
            _ => {
                let here: Vec<_> = keys.iter().filter(|k| !city.is_empty() && name(k) == city).collect();
                if let [one] = here.as_slice() { pick(one) } else { None }
            }
        };
        match (best.len(), associations.is_empty()) {
            (1, _) => pick(best[0]),
            _ if best.iter().any(|k| k.len() == 5) => None,
            (_, false) => only(&associations),
            _ => only(&towns),
        }
    }
    /// Without mail or address the task still names the body, if only one body at this place can have it.
    fn by_task(&self, office: &Office, candidates: &BTreeSet<String>, city: &BTreeSet<String>) -> Option<Found> {
        let one = || (office.places.len() == 1).then(|| office.places.keys().next()).flatten();
        if let Some(town) = one().filter(|a| a.ends_with("000")) {
            // The offices of Berlin and Hamburg belong to their districts.
            return (!["11000000", "02000000"].contains(&town.as_str())).then(|| Found { key: town.clone(), evidence: vec!["only_body_of_the_place"] });
        }
        if office.kinds.iter().any(|k| !MUNICIPAL.contains(&k.as_str())) || city.is_empty() {
            return None;
        }
        let here = |ags: &str| self.place(ags).is_some_and(|v| called(s(v, "name")) == *city);
        let governing: Vec<&String> = candidates.iter().filter(|k| k.len() == 9 && self.governs(k)).collect();
        let key = match governing.as_slice() {
            [] => one().filter(|a| here(a))?,
            [association] if office.places.len() > 1 && office.places.values().all(|a| a == *association) && self.members.get(*association)?.iter().any(|m| here(m)) => association,
            _ => return None,
        };
        Some(Found { key: key.clone(), evidence: vec!["municipal_task"] })
    }
    /// Does the name already say where the office is?
    fn is_named(&self, office: &Office) -> bool {
        let name = normalize(&office.name.replace(',', " "));
        let parts: BTreeSet<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        let joined: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
        let mut keys = self.candidates(office);
        keys.extend(office.places.values().filter(|a| self.places.contains_key(*a)).cloned());
        let mut places = words(&office.city);
        places.extend(keys.iter().filter_map(|k| self.place(k)).flat_map(|v| words(s(v, "name"))));
        places.iter().any(|w| parts.contains(w.as_str()) || w.len() > 4 && joined.contains(w.as_str()))
    }
}
/// "Stadt Suhl" and "Stadtverwaltung - Standesamt" make "Stadt Suhl - Standesamt".
fn full_name(body: &str, name: &str) -> String {
    static GENERAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:(?:stadt|gemeinde|kreis|amts|markt|samtgemeinde|verbandsgemeinde)verwaltung|landratsamt|rathaus|bürgermeisteramt|stadt|gemeinde|markt|landkreis)\s*(?:[-:,/|]\s*|$)").unwrap()
    });
    let rest = GENERAL.replace(name.trim(), "");
    if rest.is_empty() { body.to_owned() } else { format!("{body} - {rest}") }
}
pub(super) fn load(db: &Connection, path: &Path, sources: &Value) -> Result<usize> {
    verified(path, "destatis-addresses", &["addresses.jsonl", "http-requests.jsonl"])?;
    let directory = Directory::read(path)?;
    let mut corrected = Vec::new();
    for (unit, mail, town, own) in MAIL_OF_ANOTHER_TOWN {
        let id: Option<i64> = db
            .query_row("SELECT id FROM authority WHERE source='pvog' AND source_url LIKE '%'||?1 AND email=?2 AND valid_to IS NULL", [unit, mail], |r| r.get(0))
            .optional()?;
        if let Some(id) = id {
            db.execute("UPDATE authority SET email=NULL WHERE id=?", [id])?;
            corrected.push((id, mail, town, own));
        }
    }
    let mut offices = BTreeMap::<i64, Office>::new();
    let mut rows = db.prepare(
        "SELECT a.id,a.name,coalesce(a.city,''),coalesce(a.plz,''),coalesce(a.street,''),coalesce(a.email,''),coalesce(a.web,''),c.kind,c.level,c.area,g.ars,a.street IS NULL AND a.plz IS NULL AND a.postal_address IS NULL
         FROM authority a JOIN competence c ON c.authority_id=a.id AND c.rank=0 LEFT JOIN gemeinde g ON c.level='gemeinde' AND g.ags=c.area
         WHERE a.valid_to IS NULL AND a.source IN ('pvog','bayernportal')",
    )?;
    let mut rows = rows.query([])?;
    while let Some(r) = rows.next()? {
        let office = offices.entry(r.get(0)?).or_default();
        (office.name, office.city, office.plz, office.street) = (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
        let mail: String = r.get(5)?;
        office.mail = mail.rsplit_once('@').map(|m| m.1.trim().to_lowercase()).unwrap_or_default();
        office.web = host(&r.get::<_, String>(6)?);
        office.kinds.insert(r.get(7)?);
        office.without_address = r.get(11)?;
        let (level, area): (String, String) = (r.get(8)?, r.get(9)?);
        match (level.as_str(), r.get::<_, Option<String>>(10)?) {
            ("gemeinde", Some(ars)) => {
                office.places.insert(area, ars[..9].to_owned());
            }
            ("kreis", _) => {
                office.kreise.insert(area);
            }
            _ => {}
        }
    }
    let fallback = super::competent_bodies::address_fallbacks(db, &directory.places)?;
    let mut named = 0;
    for (id, office) in &offices {
        // The departments of the Senate of Bremen say themselves what they are.
        if office.kinds.iter().any(|k| OTHER_BODIES.contains(&k.as_str())) || office.name.contains("Senator") || office.places.is_empty() && office.kreise.is_empty() {
            continue;
        }
        let Some(found) = directory.body(office).or_else(|| {
            fallback.get(id).map(|key| Found { key: key.clone(), evidence: vec!["municipal_task"] })
        }) else { continue };
        let place = directory.place(&found.key).unwrap();
        let body = official_name(place);
        let name = if directory.is_named(office) { office.name.clone() } else { full_name(&body, &office.name) };
        db.prepare_cached("INSERT OR IGNORE INTO administration(key,name,street,plz,city,email,observed_on) VALUES (?,?,?,?,?,?,?)")?
            .execute(params![found.key, body, place["street"].as_str(), s(place, "plz"), s(place, "city"), place["email"].as_str(), day(path)?])?;
        if office.without_address {
            db.prepare_cached("UPDATE authority SET street=?2,plz=?3,city=?4 WHERE id=?1")?.execute(params![id, place["street"].as_str(), s(place, "plz"), s(place, "city")])?;
            db.prepare_cached("INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,NULL,'info','Das Verwaltungsportal nennt für diese Stelle keine Anschrift. Angegeben ist die der Verwaltung laut Gemeindeverzeichnis des Statistischen Bundesamts.','destatis')")?
                .execute([id.to_string()])?;
        }
        db.prepare_cached("INSERT INTO authority_body(authority_id,body,body_key,source_name,evidence,observed_on) VALUES (?,?,?,?,?,?)")?
            .execute(params![id, body, found.key, office.name, json!(found.evidence).to_string(), day(path)?])?;
        if name != office.name {
            db.prepare_cached("UPDATE authority SET name=?2, name_norm=?3 WHERE id=?1")?.execute(params![id, name, normalize(&name)])?;
            named += 1;
        }
    }
    named += published::apply(db, &directory, day(path)?, sources)?;
    // Keep independently checked contacts out of the name and domain matching above.
    contacts::apply(db, &directory, day(path)?)?;
    for (id, _, town, own) in corrected {
        let note = if db.prepare_cached("SELECT 1 FROM authority_body b JOIN administration d ON d.key=b.body_key
               WHERE b.authority_id=? AND b.body_key=? AND d.email IS NOT NULL")?.exists(params![id,own])? {
            "Die allgemeine E-Mail-Adresse der eigenen Verwaltung ist getrennt ausgewiesen."
        } else {
            "Bitte an die Postanschrift schreiben oder die E-Mail-Adresse bei der Stelle erfragen."
        };
        db.execute(
            "INSERT INTO caveat(scope_level,scope_key,matter,severity,text_de,source) VALUES ('authority',?,NULL,'warn',?,'https://pvog.fitko.net/')",
            params![id.to_string(), format!("Die E-Mail-Adresse im Verwaltungsportal gehört der Stadt {town} (geprüft am 23.12.2026). {note}")],
        )?;
    }
    Ok(named)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> Directory {
        let mut d = Directory::default();
        for (level, ars, name, kind, street, plz, domain) in [
            ("kreis", "14511", "Chemnitz, Stadt", "Kreisfreie Stadt", "Markt 1", "09111", "stadt-chemnitz.de"), ("gemeinde", "145110000000", "Chemnitz, Stadt", "Kreisfreie Stadt", "Markt 1", "09111", "stadt-chemnitz.de"),
            ("kreis", "08235", "Calw", "Landkreis", "Vogteistraße 42-46", "75365", "kreis-calw.de"), ("gemeinde", "082350085085", "Calw, Stadt", "Große Kreisstadt", "Marktplatz 9", "75365", ""), ("verband", "082350085", "Verwaltungsgemeinschaft der Stadt Calw", "Verwaltungsgemeinschaft", "Marktplatz 9", "75365", ""),
            ("gemeinde", "082350085050", "Oberreichenbach", "Kreisangehörige Gemeinde", "Schulstr. 3", "75394", "oberreichenbach.de"),
            ("kreis", "03353", "Harburg", "Landkreis", "Schloßplatz 6", "21423", "lkharburg.de"), ("verband", "033535404", "Samtgemeinde Jesteburg", "Samtgemeinde", "Niedersachsenplatz 5", "21266", "lkharburg.de"),
            ("gemeinde", "033535404020", "Jesteburg", "Kreisangehörige Gemeinde", "Niedersachsenplatz 5", "21266", "lkharburg.de"), ("gemeinde", "033535404004", "Bendestorf", "Kreisangehörige Gemeinde", "Niedersachsenplatz 5", "21266", "lkharburg.de"),
            ("kreis", "14521", "Erzgebirgskreis", "Landkreis", "Paulus-Jenisius-Straße 24", "09456", "kreis-erz.de"), ("verband", "145215116", "Verwaltungsgemeinschaft Lugau", "Verwaltungsgemeinschaft", "Obere Hauptstraße 26", "09385", "stv.lugau.de"),
            ("gemeinde", "145215116370", "Lugau/Erzgeb., Stadt", "Stadt", "Obere Hauptstraße 26", "09385", "stv.lugau.de"), ("gemeinde", "145215116440", "Niederwürschnitz", "Kreisangehörige Gemeinde", "Stollberger Straße 2", "09399", "niederwuerschnitz.de"),
            ("kreis", "01058", "Rendsburg-Eckernförde", "Kreis", "Kaiserstraße 8", "24768", "kreis-rd.de"), ("verband", "010585822", "Amt Fockbek", "Amt", "Rendsburger Straße 42", "24787", "fockbek.de"), ("verband", "010585847", "Amt Hohner Harde", "Amt", "Rendsburger Straße 42", "24787", "fockbek.de"),
            ("gemeinde", "010585822054", "Fockbek", "Kreisangehörige Gemeinde", "Rendsburger Straße 42", "24787", "fockbek.de"), ("gemeinde", "010585847007", "Bargstall", "Kreisangehörige Gemeinde", "Rendsburger Straße 42", "24787", "fockbek.de"),
            ("kreis", "03458", "Oldenburg", "Landkreis", "Delmenhorster Str. 6", "27793", "oldenburg-kreis.de"), ("gemeinde", "034580014014", "Wildeshausen, Stadt", "Stadt", "Am Markt 1", "27793", "wildeshausen.de"),
        ] {
            let key = if level == "gemeinde" { format!("{}{}", &ars[..5], &ars[9..]) } else { ars.to_owned() };
            if level == "gemeinde" {
                d.members.entry(ars[..9].to_owned()).or_default().push(key.clone());
            }
            d.insert(key.clone(), json!({"level":level,"ars":ars,"ags":key,"name":name,"kind":kind,"street":street,"plz":plz,"city":name,"domain":domain}));
        }
        d
    }
    /// name, kinds, municipalities (key and association), city, address, mail host, web host
    #[allow(clippy::too_many_arguments)]
    fn office(name: &str, kind: &str, places: &[(&str, &str)], city: &str, street: &str, plz: &str, mail: &str, web: &str) -> Office {
        Office {
            name: name.into(), city: city.into(), plz: plz.into(), street: street.into(), mail: mail.into(), web: web.into(), kinds: [kind.to_owned()].into(), without_address: street.is_empty(),
            places: places.iter().map(|(a, v)| ((*a).to_owned(), (*v).to_owned())).collect(), kreise: BTreeSet::new(),
        }
    }
    fn told(o: &Office) -> Option<(String, Vec<&'static str>)> {
        let d = directory();
        let found = d.body(o)?;
        Some((full_name(&official_name(d.place(&found.key).unwrap()), &o.name), found.evidence))
    }

    #[test]
    fn mail_website_and_address_tell_whose_office_it_is() {
        let is = |o: Office, name: &str, evidence: &[&str]| assert_eq!(told(&o), Some((name.to_owned(), evidence.iter().map(|e| directory_word(e)).collect())), "{}", o.name);
        is(office("Leistung", "asylblg_behoerde", &[("14511000", "145110000")], "Chemnitz", "Bahnhofstr. 53", "09111", "", ""), "Stadt Chemnitz - Leistung", &["only_body_of_the_place"]);
        is(office("Jugendamt", "jugendamt", &[("14511000", "145110000")], "Chemnitz", "", "", "stadt-chemnitz.de", "chemnitz.de"), "Stadt Chemnitz - Jugendamt", &["mail"]);
        // Town and Landkreis have one name. The town's mail is not in the directory, but it is its name.
        is(office("Jugendhilfe", "jugendamt", &[("08235085", "082350085")], "Calw", "Vogteistr. 42-46", "75365", "kreis-calw.de", "kreis-calw.de"), "Landratsamt Calw - Jugendhilfe", &["mail", "website", "address"]);
        is(office("Standesamt", "standesamt", &[("08235085", "082350085")], "Calw", "Marktplatz 9", "75365", "calw.de", "rathauscalw.de"), "Stadt Calw - Standesamt", &["mail", "address"]);
        // biberach.de is the Kreis, though it reads like the town.
        let mut upper = directory();
        for (key, level, ars, name, kind, domain) in [("08426", "kreis", "08426", "Biberach", "Landkreis", "biberach.de"), ("08426021", "gemeinde", "084265001021", "Biberach an der Riß, Stadt", "Große Kreisstadt", "")] {
            upper.insert(key.into(), json!({"level":level,"ars":ars,"ags":key,"name":name,"kind":kind,"street":"Weg 1","plz":"88400","domain":domain}));
        }
        assert_eq!(upper.body(&office("Kreisjugendamt", "jugendamt", &[("08426021", "084265001")], "Biberach an der Riß", "", "", "biberach.de", "")), Some(Found { key: "08426".into(), evidence: vec!["mail"] }));
        // The whole Kreis writes under one domain: the house decides.
        let both = [("03353020", "033535404"), ("03353004", "033535404")];
        is(office("Bürgerbüro", "buergeramt", &both, "Jesteburg", "Niedersachsenplatz 5", "21266", "lkharburg.de", ""), "Samtgemeinde Jesteburg - Bürgerbüro", &["mail", "address"]);
        is(office("Soziale Leistungen", "sozialamt", &both, "Winsen (Luhe)", "Schloßplatz 6", "21423", "lkharburg.de", ""), "Landkreis Harburg - Soziale Leistungen", &["mail", "address"]);
        // Lugau does the work of its association, also for a member that has a town hall of its own.
        is(office("Amt 4 - Öffentliche Ordnung", "gewerbeamt", &[("14521440", "145215116")], "Lugau/ Erzgeb.", "Obere Hauptstraße 26", "09385", "stv.lugau.de", ""), "Stadt Lugau/Erzgeb. - Amt 4 - Öffentliche Ordnung", &["mail", "address"]);
        // Two associations in one house: the one of the town in the address.
        is(office("Fachteam 2.4 Standesamt", "standesamt", &[("01058054", "010585822"), ("01058007", "010585847")], "Fockbek", "Rendsburger Straße 42", "24787", "fockbek.de", ""), "Amt Fockbek - Fachteam 2.4 Standesamt", &["mail", "address"]);
        // Oberreichenbach has given its Standesamt to Wildeshausen: house and mail are there.
        is(office("Standesamt", "standesamt", &[("08235050", "082350085")], "Wildeshausen", "Am Markt 1", "27793", "wildeshausen.de", ""), "Stadt Wildeshausen - Standesamt", &["mail", "address"]);
        is(office("Einwohnermeldeamt", "buergeramt", &[("03458014", "034580014")], "Wildeshausen", "Bahnhofstr. 1", "27793", "", ""), "Stadt Wildeshausen - Einwohnermeldeamt", &["municipal_task"]);
    }
    fn directory_word(e: &str) -> &'static str {
        ["mail", "website", "address", "only_body_of_the_place", "municipal_task"].into_iter().find(|w| *w == e).unwrap()
    }
    #[test]
    fn an_office_that_fits_no_body_keeps_its_name() {
        // The Kreis has the task too, and nothing tells the two apart.
        assert_eq!(told(&office("Wohngeld", "wohngeldstelle", &[("03458014", "034580014")], "Wildeshausen", "Bahnhofstr. 1", "27793", "", "")), None);
        assert_eq!(told(&office("Standesamt", "standesamt", &[("03458014", "034580014")], "Bremen", "", "", "t-online.de", "")), None);
        assert_eq!(told(&office("Bürgerbüro", "buergeramt", &[("03353020", "033535404")], "Jesteburg", "", "", "", "")), None);
        // One provider for two Kreise is no evidence, neither for a body nor against one.
        let mut shared = directory();
        for (key, ars) in [("14627060", "146275226060"), ("14730180", "147300180180")] {
            shared.insert(key.into(), json!({"level":"gemeinde","ars":ars,"ags":key,"name":"Dorf","kind":"Kreisangehörige Gemeinde","street":"Weg 1","plz":"01612","domain":"kin-sachsen.de"}));
        }
        let mut lugau = office("Bürgerbüro", "buergeramt", &[("14521370", "145215116")], "Lugau", "Obere Hauptstraße 26", "09385", "kin-sachsen.de", "");
        assert_eq!(shared.body(&lugau), Some(Found { key: "14521370".into(), evidence: vec!["address"] }));
        lugau.street.clear();
        assert_eq!(shared.body(&lugau), Some(Found { key: "14521370".into(), evidence: vec!["municipal_task"] }));
        // The house of Wildeshausen, the mail of Oberreichenbach.
        assert_eq!(told(&office("Bürgerbüro", "buergeramt", &[("03458014", "034580014")], "Wildeshausen", "Am Markt 1", "27793", "oberreichenbach.de", "")), None);
        let d = directory();
        for (name, named) in [("Standesamt Calw", true), ("Bürgerbüro", false), ("Kreisverwaltung Calw", true), ("Amt für Soziales", false), ("Chemnitzer Bürgerservice", false)] {
            assert_eq!(d.is_named(&office(name, "buergeramt", &[("08235085", "082350085")], "Calw", "", "", "", "")), named, "{name}");
        }
        assert!(d.is_named(&office("Stadtverwaltung Lugau - Meldeamt", "buergeramt", &[("14521440", "145215116")], "", "", "", "", "")));
    }
    #[test]
    fn a_name_with_its_body_in_it_is_evidence_too() {
        let d = directory();
        let calw = [("08235085", "082350085")];
        let body = |name: &str| d.body(&office(name, "jugendamt", &calw, "Calw", "", "", "", "")).map(|f| (f.key, f.evidence));
        assert_eq!(body("Landratsamt Calw - Jugendhilfe"), Some(("08235".to_owned(), vec!["name"])));
        assert_eq!(body("Stadtverwaltung Calw - Jugendpflege"), Some(("08235085".to_owned(), vec!["name"])));
        assert_eq!(body("Landkreis Calw"), Some(("08235".to_owned(), vec!["name"])));
        assert_eq!((body("Calw - Jugendpflege"), body("Stadt Calwerhof - Jugend")), (None, None));
        let of = |key: &str, name: &str| says(name, d.place(key).unwrap());
        assert!(of("14521", "Erzgebirgskreis - Referat Jugendhilfe") && of("033535404", "Samtgemeinde Jesteburg: Bürgerbüro") && !of("03353020", "Samtgemeinde Jesteburg") && !of("03353", "Harburg"));
    }
    #[test]
    fn general_words_give_way_to_the_name_of_the_body() {
        for (name, full) in [("Stadtverwaltung - Standesamt", "Stadt Suhl - Standesamt"), ("Rathaus", "Stadt Suhl"), ("Gemeindeverwaltung", "Stadt Suhl"), ("Stadtkasse", "Stadt Suhl - Stadtkasse"), ("Landratsamt, Jugendamt", "Stadt Suhl - Jugendamt")] {
            assert_eq!(full_name("Stadt Suhl", name), full);
        }
        assert_eq!((host("https://www.Calw.de/rathaus?x=1"), host("")), ("calw.de".to_owned(), String::new()));
        assert!(is_named_after("singen.de", "Singen (Hohentwiel), Stadt") && is_named_after("stadt-buehl.de", "Bühl, Stadt") && is_named_after("bad-orb.de", "Bad Orb, Stadt") && is_named_after("endingen.de", "Endingen am Kaiserstuhl, Stadt"));
        assert!(!is_named_after("landkreis-calw.de", "Calw, Stadt") && !is_named_after("amt.calw.de", "Calw, Stadt") && !is_named_after("calw-hirsau.de", "Calw, Stadt"));
    }
}
