use super::{Http, write_rows};
use anyhow::{Context, Result, ensure};
use calamine::{Data, Reader, Xlsx, open_workbook};
use regex::Regex;
use serde_json::{Value, json};
use std::{fs, path::Path, sync::LazyLock};

const STRUCTURE: &str = "https://statistik.arbeitsagentur.de/DE/Statischer-Content/Grundlagen/Klassifikationen/Regionale-Gliederungen/Gebietsstruktur-Traeger-Grundsicherung/Generische-Publikationen/Gebietsstruktur-Traeger-Grundsicherung-XLS.xlsx";
const ASSIGNMENT: &str = "https://statistik.arbeitsagentur.de/DE/Statischer-Content/Grundlagen/Klassifikationen/Regionale-Gliederungen/Generische-Publikationen/Zuordnung-Jobcenter.xlsx";
const DIRECTORY: &str = "https://www.destatis.de/DE/Themen/Laender-Regionen/Regionales/Gemeindeverzeichnis";

const ADDRESSES: &str = "https://www.destatis.de/DE/Themen/Laender-Regionen/Regionales/Publikationen/Downloads/anschriftenverzeichnis-5119101.xlsx?__blob=publicationFile";

fn obtain(http: &mut Http, out: &Path, source: Option<&Path>, name: &str, url: &str) -> Result<()> {
    match source {
        Some(dir) => {
            fs::copy(dir.join(name), out.join(name))?;
        }
        None => fs::write(out.join(name), http.bytes(url, &[])?)?,
    }
    Ok(())
}
fn rows(path: &Path, keyword: &str) -> Result<Vec<Vec<String>>> {
    let mut book: Xlsx<_> = open_workbook(path)?;
    let names = book.sheet_names();
    let sheet = names
        .iter()
        .find(|n| n.contains(keyword))
        .or_else(|| names.first())
        .context("no worksheet")?
        .clone();
    let range = book.worksheet_range(&sheet)?;
    let left = range.start().context("empty sheet")?.1 as usize;
    Ok(range
        .rows()
        .map(|r| {
            std::iter::repeat_n(String::new(), left)
                .chain(r.iter().map(|c| match c {
                    Data::Empty => String::new(),
                    _ => c.to_string().trim().to_owned(),
                }))
                .collect()
        })
        .collect())
}
fn cell(row: &[String], idx: usize) -> &str {
    row.get(idx).map(String::as_str).unwrap_or_default()
}
fn header<'a>(rows: &'a [Vec<String>], need: &[&str]) -> Result<(usize, &'a Vec<String>)> {
    rows.iter()
        .enumerate()
        .find(|(_, r)| need.iter().all(|n| column(r, n).is_some()))
        .context("workbook column headings changed")
}
fn column(head: &[String], needle: &str) -> Option<usize> {
    let needle = needle.to_lowercase();
    head.iter().position(|s| s.to_lowercase().contains(&needle))
}
pub fn ba(http: &mut Http, out: &Path, input: Option<&Path>) -> Result<Value> {
    obtain(http, out, input, "struktur.xlsx", STRUCTURE)?;
    obtain(http, out, input, "zuordnung.xlsx", ASSIGNMENT)?;
    let tab = rows(&out.join("struktur.xlsx"), "")?;
    let (row, head) = header(&tab, &["Typ", "Träger-Nr", "Jobcenterbezirk", "Land"])?;
    let (typ, nr, name, land) = (
        column(head, "Typ").unwrap(),
        column(head, "Träger-Nr").unwrap(),
        column(head, "Jobcenterbezirk").unwrap(),
        column(head, "Land").unwrap(),
    );
    let units=tab[row+1..].iter().filter(|r|matches!(cell(r,typ),"gE"|"zkT")).map(|r|json!({"traeger_nr":cell(r,nr),"name":cell(r,name),"legal_form":cell(r,typ),"land":cell(r,land)}));
    let n = write_rows(out, "traeger", units)?;
    let tab = rows(&out.join("zuordnung.xlsx"), "")?;
    let (row, head) = header(&tab, &["Träger-Nr", "Kreisschlüssel"])?;
    let (nr, kreis, name, split) = (
        column(head, "Träger-Nr").unwrap(),
        column(head, "Kreisschlüssel").unwrap(),
        head.iter().position(|v| v.eq_ignore_ascii_case("Kreis")).context("missing Kreis name column")?,
        column(head, "mehrere Jobcenterbezirke").context("missing district split indicator")?,
    );
    let links=tab[row+1..].iter().filter(|r|!cell(r,nr).is_empty() && cell(r,kreis).starts_with(|c:char|c.is_ascii_digit())).map(|r|json!({"traeger_nr":cell(r,nr),"kreis_ags":format!("{:0>5}",cell(r,kreis)),"kreis_name":cell(r,name),"split":!cell(r,split).is_empty()}));
    let m = write_rows(out, "zuordnung", links)?;
    ensure!(n > 0 && m > 0, "empty BA registry");
    Ok(
        json!({"traeger":n,"zuordnung":m,"source":if input.is_some(){"saved workbook"}else{"publisher download"}}),
    )
}
/// Four quarterly files stand side by side, each replaced a year later. The page of each names its day.
fn newest_quarter(pages: &[(u8, String)]) -> Result<u8> {
    static DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"am (\d\d)\.(\d\d)\.(\d{4})").unwrap());
    pages
        .iter()
        .filter_map(|(quarter, page)| DAY.captures(page).map(|d| (format!("{}{}{}", &d[3], &d[2], &d[1]), *quarter)))
        .max()
        .map(|(_, quarter)| quarter)
        .context("no quarterly extract states its day")
}
/// The lists of the last two years that have one: a finished year is `2025`, the current one `2026-11`.
fn change_lists(page: &str) -> Result<Vec<String>> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Namens-Grenz-Aenderung/((\d{4})(?:-\d\d)?)\.html").unwrap());
    let mut latest = std::collections::BTreeMap::<String, String>::new();
    for link in LINK.captures_iter(page) {
        let list = latest.entry(link[2].to_owned()).or_default();
        if link[1] > **list {
            *list = link[1].to_owned();
        }
    }
    ensure!(latest.len() >= 2, "the page of territorial changes links no lists");
    Ok(latest.into_values().rev().take(2).rev().collect())
}
/// The workbook mixes days written out with the day numbers of a spreadsheet.
fn effective(day: &str) -> Result<String> {
    let date = match day.parse::<f64>() {
        Ok(number) => chrono::NaiveDate::from_ymd_opt(1899, 12, 30).unwrap().checked_add_signed(chrono::Duration::days(number as i64)),
        Err(_) => chrono::NaiveDate::parse_from_str(day, "%d.%m.%Y").ok(),
    };
    Ok(date.with_context(|| format!("no day in the list of changes: {day:?}"))?.to_string())
}
/// Which municipality, association or Kreis was dissolved, got another key or name, and what became of it.
fn change_rows(tab: &[Vec<String>]) -> Result<Vec<Value>> {
    // The headings stand in one row or in two, by year.
    let row = tab.iter().position(|r| column(r, "juristisch").is_some()).context("the list of changes has no headings")?;
    let heading = |i: usize| tab[row.saturating_sub(1)..=row].iter().rev().map(|r| cell(r, i)).find(|c| !c.is_empty()).unwrap_or_default().to_owned();
    let head = &(0..tab[row].len()).map(heading).collect::<Vec<_>>();
    ensure!(["Kennziffer", "Regionaleinheit", "Änderungsart", "juristisch"].iter().all(|n| column(head, n).is_some()), "the list of changes has other headings");
    let both = |name: &str| head.iter().enumerate().filter(|(_, h)| h.contains(name)).map(|(i, _)| i).collect::<Vec<_>>();
    let (ars, ags, name) = (both("(ARS)"), both("(AGS)"), both("Name"));
    ensure!(ars.len() == 2 && ags.len() == 2 && name.len() == 2, "the list of changes has other columns");
    let at = |name: &str| column(head, name).unwrap();
    let (number, unit, kind, day) = (at("Kennziffer"), at("Regionaleinheit"), at("Änderungsart"), at("juristisch"));
    let people = column(head, "Einwohner").context("no column of inhabitants")?;
    let some = |r: &[String], i: usize| Some(cell(r, i).to_owned()).filter(|v| !v.is_empty());
    let mut out = Vec::new();
    for r in tab[row + 1..].iter().filter(|r| matches!(cell(r, unit), "Gemeinde" | "Gemeindeverband" | "Kreis")) {
        let new = cell(r, ars[0]) == "NEUAUFNAHME";
        let change = match cell(r, kind) {
            _ if new => "new",
            "1" => "dissolved",
            "2" => "part",
            "3" => "key",
            "4" => "name",
            other => anyhow::bail!("unknown kind of territorial change {other:?} in {}", cell(r, number)),
        };
        out.push(json!({"number":cell(r, number),"unit":cell(r, unit),"change":change,
            "from_ars":some(r, ars[0]).filter(|_| !new),"from_ags":some(r, ags[0]),"from_name":some(r, name[0]),
            "to_ars":some(r, ars[1]),"to_ags":some(r, ags[1]),"to_name":some(r, name[1]),
            "population":cell(r, people).parse::<f64>().ok().map(|n| n as i64),"effective":effective(cell(r, day))?}));
    }
    ensure!(!out.is_empty(), "the list of changes is empty");
    Ok(out)
}
fn changes(http: &mut Http, out: &Path, input: Option<&Path>) -> Result<Vec<Value>> {
    let lists = match input {
        Some(dir) => {
            let mut names = fs::read_dir(dir)?.map(|f| Ok(f?.file_name().to_string_lossy().into_owned())).collect::<Result<Vec<_>>>()?;
            names.retain(|n| n.starts_with("Gebietsaenderungen-") && n.ends_with(".xlsx"));
            names.sort();
            names.iter().map(|n| n["Gebietsaenderungen-".len()..n.len() - ".xlsx".len()].to_owned()).collect()
        }
        None => change_lists(&String::from_utf8_lossy(&http.bytes(&format!("{DIRECTORY}/Namens-Grenz-Aenderung/namens-grenz-aenderung.html"), &[])?))?,
    };
    let mut all = Vec::new();
    for list in &lists {
        let file = format!("Gebietsaenderungen-{list}.xlsx");
        obtain(http, out, input, &file, &format!("{DIRECTORY}/Namens-Grenz-Aenderung/{list}.xlsx?__blob=publicationFile"))?;
        for mut change in change_rows(&rows(&out.join(&file), "Gebietsaenderungen")?).with_context(|| file.clone())? {
            change["list"] = json!(list);
            all.push(change);
        }
    }
    Ok(all)
}
pub fn destatis(http: &mut Http, out: &Path, input: Option<&Path>) -> Result<Value> {
    let quarterly = |quarter: u8, ending: &str| format!("{DIRECTORY}/Administrativ/Archiv/GVAuszugQ/AuszugGV{quarter}QAktuell.{ending}");
    let quarter = match input {
        Some(_) => 0,
        None => {
            let mut pages = Vec::new();
            for quarter in 1..=4 {
                pages.push((quarter, String::from_utf8_lossy(&http.bytes(&quarterly(quarter, "html"), &[])?).into_owned()));
            }
            newest_quarter(&pages)?
        }
    };
    obtain(http, out, input, "AuszugGV.xlsx", &quarterly(quarter, "xlsx?__blob=publicationFile"))?;
    let changes = changes(http, out, input)?;
    let changes = write_rows(out, "aenderungen", changes)?;
    let tab = rows(&out.join("AuszugGV.xlsx"), "Online")?;
    let mut values = Vec::new();
    for row in tab.iter().filter(|r| cell(r, 0) == "60") {
        let land = format!("{:0>2}", cell(row, 2));
        let rb = if cell(row, 3).is_empty() {
            "0"
        } else {
            cell(row, 3)
        };
        let kreis = format!("{:0>2}", cell(row, 4));
        let vb = format!("{:0>4}", cell(row, 5));
        let gem = format!("{:0>3}", cell(row, 6));
        if ![&land, &kreis, &gem]
            .iter()
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let plz = match cell(row, 13) {
            s if s.len() == 4 => format!("0{s}"),
            other => other.to_owned(),
        };
        values.push(json!({"ags":format!("{land}{rb}{kreis}{gem}"),"ars":format!("{land}{rb}{kreis}{vb}{gem}"),"name":cell(row,7),"plz":(plz.len()==5 && plz.bytes().all(|b|b.is_ascii_digit())).then_some(plz)}));
    }
    ensure!(
        values.len() >= 10000
            && values
                .iter()
                .any(|v| v["ags"] == "09779194" && v["ars"] == "097790194194"),
        "Destatis layout sentinel failed"
    );
    Ok(
        json!({"gemeinden":write_rows(out,"gemeinden",values)?,"aenderungen":changes,"source":if input.is_some(){"saved workbook"}else{"publisher download"}}),
    )
}

/// Address and mail of the administration of every Kreis, association and municipality.
pub fn addresses(http: &mut Http, out: &Path, input: Option<&Path>) -> Result<Value> {
    const FILE: &str = "Anschriftenverzeichnis.xlsx";
    obtain(http, out, input, FILE, ADDRESSES)?;
    let mut values = address_rows(&rows(&out.join(FILE), "Anschriften_")?)?;
    keep_office_mail(&mut values);
    let count = |level: &str| values.iter().filter(|v| v["level"] == level).count();
    let found = (count("kreis"), count("verband"), count("gemeinde"));
    ensure!((390..=410).contains(&found.0) && found.1 > 1000 && found.2 > 10000, "the directory has {found:?} Kreise, associations and municipalities");
    Ok(json!({"kreise":found.0,"verbaende":found.1,"gemeinden":found.2,"rows":write_rows(out,"addresses",values)?,"source":if input.is_some(){"saved workbook"}else{"publisher download"}}))
}
/// Leaves out what is no mail of the administration: a contact form, the press office, one clerk, and for a Kreis
/// the address of a town in it.
fn keep_office_mail(rows: &mut [Value]) {
    static OTHERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:presse|redaktion|webmaster|marketing|touris)").unwrap());
    static PERSON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-zäöüß-]+[._][a-zäöüß-]+$").unwrap());
    static OFFICE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:vg|vgem|eg|gv|gde|st|sg|ob|amts?|lra|bgm|info|kontakt|mail|empfang|vorzimmer|sekretariat|telefonzentrale|(?:landkreis|kreis|stadt|post|gemeinde|markt|buero|büro|rathaus|buerger|bürger|oberbuerger|verwaltung|zentral|haupt|samtgemeinde|verband|service|landrat|ordnung|einwohner|melde|allgemein)[a-zäöüß-]*)$").unwrap()
    });
    let domain = |mail: &str| mail.rsplit('@').next().unwrap_or_default().to_lowercase();
    for row in rows.iter_mut() {
        let Some(mail) = row["email"].as_str().map(|m| m.replace("(at)", "@")) else {
            continue;
        };
        let good = mail.split_once('@').is_some_and(|(name, host)| {
            let person = PERSON.is_match(name) && !name.split(['.', '_']).any(|part| OFFICE.is_match(part));
            host.contains('.') && !host.contains('@') && !mail.contains([' ', ';', ',']) && !OTHERS.is_match(name) && !person
        });
        row["email"] = if good { json!(mail) } else { Value::Null };
        // The domain stays: a mail of one clerk still shows under which name the administration writes.
        let host = domain(&mail);
        let shared = ["t-online.de", "web.de", "gmx.de", "gmx.net", "gmail.com", "googlemail.com", "freenet.de", "aol.com", "online.de", "ewetel.net", "yahoo.de", "arcor.de", "vodafone.de", "outlook.de"];
        row["domain"] = if mail.contains('@') && host.contains('.') && !host.contains([' ', ';', ',']) && !shared.contains(&host.as_str()) { json!(host) } else { Value::Null };
    }
    let towns: std::collections::HashSet<(String, String)> = rows
        .iter()
        .filter(|r| r["level"] == "gemeinde")
        .filter_map(|r| Some((r["ars"].as_str()?, r["email"].as_str()?)))
        .filter(|(ars, _)| !ars[5..].starts_with("0000000"))
        .map(|(ars, mail)| (ars[..5].to_owned(), domain(mail)))
        .collect();
    for row in rows.iter_mut().filter(|r| r["level"] == "kreis") {
        let host = domain(row["email"].as_str().unwrap_or_default());
        let named = row["name"].as_str().unwrap_or_default().to_lowercase().split(['-', ' ', ',']).any(|word| word.len() > 3 && host.contains(word)) && !host.starts_with("stadt");
        if !named && towns.contains(&(row["ars"].as_str().unwrap_or_default().to_owned(), host)) {
            row["email"] = Value::Null;
            row["domain"] = Value::Null;
        }
    }
}
fn address_rows(tab: &[Vec<String>]) -> Result<Vec<Value>> {
    let (row, head) = header(tab, &["Satzart", "(ARS)", "(AGS)", "Gemeinde/Stadt", "Straße", "PLZ", "E-Mail"])?;
    let at = |name: &str| column(head, name).unwrap();
    let (level, ars, ags, name, street, plz, mail) = (at("Satzart"), at("(ARS)"), at("(AGS)"), at("Gemeinde/Stadt"), at("Straße"), at("PLZ"), at("E-Mail"));
    // The kind in words follows its number; the town follows the postcode under a heading of one word.
    let (kind, city) = (column(head, "Textkennzeichen").context("no kind column")? + 1, plz + 1);
    let some = |r: &[String], i: usize| Some(cell(r, i).split_whitespace().collect::<Vec<_>>().join(" ")).filter(|v| !v.is_empty());
    let mut out = Vec::new();
    for r in &tab[row + 1..] {
        let (level, digits) = match cell(r, level) {
            "40" => ("kreis", 5),
            "50" => ("verband", 9),
            "60" => ("gemeinde", 12),
            _ => continue,
        };
        let (key, code) = (cell(r, ars), cell(r, plz));
        ensure!(key.len() == digits && key.bytes().all(|b| b.is_ascii_digit()), "invalid key {key:?} in the address directory");
        let code = if code.len() == 4 { format!("0{code}") } else { code.to_owned() };
        ensure!(code.len() == 5 && code.bytes().all(|b| b.is_ascii_digit()) && !cell(r, name).is_empty(), "{key} without a postcode or a name");
        // A member of an association has two rows: the first repeats the association, the second is its own.
        if out.last().is_some_and(|v: &Value| v["ars"] == key) {
            out.pop();
        }
        out.push(json!({"level":level,"ars":key,"ags":some(r, ags),"name":some(r, name),"kind":some(r, kind),"street":some(r, street),"plz":code,"city":some(r, city),"email":some(r, mail)}));
    }
    Ok(out)
}
/// In the directory of 2026 the fourteen Landkreise of Brandenburg have the mail of the town they sit in, and some
/// towns that of the press office or of one clerk. A letter must not go there.
#[test]
fn only_a_mail_of_the_administration_itself_is_kept() {
    let place = |level: &str, ars: &str, name: &str, mail: &str| json!({"level":level,"ars":ars,"name":name,"email":mail});
    let mut rows = vec![
        place("kreis", "12072", "Teltow-Fläming", "info@luckenwalde.de"), place("gemeinde", "120720232232", "Luckenwalde, Stadt", "info@luckenwalde.de"),
        place("kreis", "03353", "Harburg", "buergerservice@lkharburg.de"), place("gemeinde", "033530020020", "Jesteburg", "info@lkharburg.de"),
        place("kreis", "12068", "Ostprignitz-Ruppin", "stadt@stadtneuruppin.example"), place("gemeinde", "120680320320", "Neuruppin, Stadt", "stadt@stadtneuruppin.example"),
        place("kreis", "09161", "Ingolstadt", "stadt@ingolstadt.de"), place("gemeinde", "091610000000", "Ingolstadt", "stadt@ingolstadt.de"),
        place("gemeinde", "064380006006", "Heusenstamm, Stadt", "presse@heusenstamm.de"), place("gemeinde", "010570005005", "Bösdorf", "dirk.mielke@example.org"), place("gemeinde", "094750001001", "Köfering", "gde.koefering@example.org"),
        place("verband", "120705001", "Amt Bad Wilsnack/Weisen", "info(at)example.org"), place("gemeinde", "032540001001", "Schellerten", "Kontaktformular"), place("gemeinde", "032540001002", "Elze", "poststelle@example.org"),
    ];
    keep_office_mail(&mut rows);
    let domains: Vec<_> = rows.iter().map(|r| r["domain"].as_str()).collect();
    assert_eq!(domains[..3], [None, Some("luckenwalde.de"), Some("lkharburg.de")]);
    assert_eq!((rows[8]["email"].as_str(), domains[8]), (None, Some("heusenstamm.de")));
    assert!(rows.iter().filter(|r| r["email"].is_string()).all(|r| r["domain"].is_string()), "{rows:?}");
    let left: Vec<_> = rows.iter().map(|r| r["email"].as_str()).collect();
    assert_eq!(left, [None, Some("info@luckenwalde.de"), Some("buergerservice@lkharburg.de"), Some("info@lkharburg.de"), None, Some("stadt@stadtneuruppin.example"), Some("stadt@ingolstadt.de"), Some("stadt@ingolstadt.de"), None, None, Some("gde.koefering@example.org"), Some("info@example.org"), None, Some("poststelle@example.org")]);
}
#[test]
fn the_directory_gives_each_level_its_address() {
    let line = |cells: &[(usize, &str)]| {
        let mut row = vec![String::new(); 13];
        for (i, v) in cells {
            row[*i] = (*v).to_owned();
        }
        row
    };
    let tab = [
        line(&[(0, "Anschriften der Gemeinde- und Stadtverwaltungen")]),
        line(&[(0, "Land"), (2, "Satzart"), (3, "Textkennzeichen"), (5, "Amtlicher Regionalschlüssel (ARS)"), (6, "Amtlicher Gemeindeschlüssel (AGS)"), (7, "Gemeinde/Stadt"), (8, "Verwaltungssitz"), (9, "Straße"), (10, "PLZ"), (11, "Ort"), (12, "E-Mail-Adressen ")]),
        line(&[(2, "10"), (5, "14"), (7, "Sachsen")]),
        line(&[(2, "40"), (3, "43"), (4, "Landkreis"), (5, "14625"), (7, "Bautzen"), (9, "Bahnhofstr.  9"), (10, "2625"), (11, "Bautzen"), (12, "post@example.org")]),
        line(&[(2, "60"), (3, "64"), (4, "Kreisangehörige Gemeinde"), (5, "146250010010"), (6, "14625010"), (7, "Arnsdorf"), (9, "Haus des Verbands 1"), (10, "01454"), (11, "Radeberg")]),
        line(&[(2, "60"), (3, "64"), (4, "Kreisangehörige Gemeinde"), (5, "146250010010"), (6, "14625010"), (7, "Arnsdorf"), (10, "01477"), (11, "Arnsdorf")]),
    ];
    let rows = address_rows(&tab).unwrap();
    assert_eq!(rows, [
        json!({"level":"kreis","ars":"14625","ags":null,"name":"Bautzen","kind":"Landkreis","street":"Bahnhofstr. 9","plz":"02625","city":"Bautzen","email":"post@example.org"}),
        json!({"level":"gemeinde","ars":"146250010010","ags":"14625010","name":"Arnsdorf","kind":"Kreisangehörige Gemeinde","street":null,"plz":"01477","city":"Arnsdorf","email":null}),
    ]);
    assert!(address_rows(&tab[..1]).is_err());
}
#[test]
fn the_list_of_changes_names_every_old_key_and_its_successor() {
    let line = |cells: &[(usize, &str)]| {
        let mut row = vec![String::new(); 13];
        for (i, v) in cells {
            row[*i] = (*v).to_owned();
        }
        row
    };
    let tab = [
        line(&[(0, "Gebietsänderungen vom 01.01. - 30.11.2026")]),
        line(&[(2, "Abgebende / Aufgelöste Gemeinde"), (8, "Aufnehmende / Neugebildete Gemeinde"), (11, "Wirksamkeitsdatum")]),
        line(&[(0, "Kennziffer"), (1, "Regionaleinheit"), (2, "Amtlicher Regionalschlüssel (ARS)"), (3, "Amtlicher Gemeindeschlüssel (AGS)"), (4, "Name"), (5, "Änderungsart 1)"), (6, "Fläche qm"), (7, "Einwohner"),
            (8, "Amtlicher Regionalschlüssel (ARS)"), (9, "Amtlicher Gemeindeschlüssel (AGS)"), (10, "Name"), (11, "juristisch"), (12, "statistisch")]),
        line(&[(0, "06/2026/0013-R"), (1, "Kreis"), (2, "NEUAUFNAHME"), (8, "06415"), (10, "Hanau, Brüder-Grimm-Stadt"), (11, "01.01.2026"), (12, "01.01.2026")]),
        line(&[(0, "06/2026/0013-R"), (1, "Gemeinde"), (2, "064350014014"), (3, "06435014"), (4, "Hanau, Brüder-Grimm-Stadt"), (5, "3"), (8, "064150000000"), (9, "06415000"), (10, "Hanau, Brüder-Grimm-Stadt"), (11, "01.01.2026"), (12, "01.01.2026")]),
        line(&[(0, "03/2026/0021-R"), (1, "Gemeinde"), (2, "033595407004"), (3, "03359004"), (4, "Balje"), (5, "1"), (6, "58093726"), (7, "881"), (8, "033590041041"), (9, "03359041"), (10, "Nordkehdingen"), (11, "46327"), (12, "01.11.2026")]),
        line(&[(0, "Bitte beachten Sie zur Erläuterung")]),
        line(&[(0, "    1 = Auflösung")]),
    ];
    let rows = change_rows(&tab).unwrap();
    assert_eq!(rows, [
        json!({"number":"06/2026/0013-R","unit":"Kreis","change":"new","from_ars":null,"from_ags":null,"from_name":null,"to_ars":"06415","to_ags":null,"to_name":"Hanau, Brüder-Grimm-Stadt","population":null,"effective":"2026-01-01"}),
        json!({"number":"06/2026/0013-R","unit":"Gemeinde","change":"key","from_ars":"064350014014","from_ags":"06435014","from_name":"Hanau, Brüder-Grimm-Stadt","to_ars":"064150000000","to_ags":"06415000","to_name":"Hanau, Brüder-Grimm-Stadt","population":null,"effective":"2026-01-01"}),
        json!({"number":"03/2026/0021-R","unit":"Gemeinde","change":"dissolved","from_ars":"033595407004","from_ags":"03359004","from_name":"Balje","to_ars":"033590041041","to_ags":"03359041","to_name":"Nordkehdingen","population":881,"effective":"2026-11-01"}),
    ]);
    assert!(change_rows(&tab[..2]).is_err());
    // In the list of 2025 the first two headings stand a row higher.
    let mut split = tab.clone();
    for i in [0, 1] {
        split[1][i] = std::mem::take(&mut split[2][i]);
    }
    assert_eq!(change_rows(&split).unwrap(), rows);
    let mut unknown = tab.clone();
    unknown[5][5] = "7".into();
    assert!(change_rows(&unknown).is_err(), "a kind of change we do not know must stop the collection");
}
#[test]
fn the_newest_quarter_and_the_latest_lists_are_taken() {
    let page = |day: &str| format!("<h1>Alle politisch selbständigen Gemeinden am {day} (Quartal)</h1>");
    let pages = [(1, page("31.03.2026")), (2, page("30.06.2026")), (3, page("30.09.2026")), (4, page("31.12.2025"))];
    assert_eq!(newest_quarter(&pages).unwrap(), 3);
    assert!(newest_quarter(&[(1, "<h1>Fehler</h1>".into())]).is_err());
    let links = r#"<a href="https://x.example/Namens-Grenz-Aenderung/2024.html"><a href="/Namens-Grenz-Aenderung/2025.html"><a href="/Namens-Grenz-Aenderung/2026-09.html"><a href="/Namens-Grenz-Aenderung/2026-11.html"><a href="/Namens-Grenz-Aenderung/namens-grenz-aenderung.html">"#;
    assert_eq!(change_lists(links).unwrap(), ["2025", "2026-11"]);
    assert!(change_lists("<a href=\"/x.html\">").is_err());
}
