//! The directory of the Jobcenter the Bundesagentur für Arbeit publishes every month (Trägernummernverzeichnis
//! SGB II): number, phone, fax, mail and addresses of all 404. It is a PDF with fixed columns, read by the place of
//! each word (`pdftotext -tsv`).
use super::{Http, write_rows};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

const DIRECTORY: &str = "https://www.arbeitsagentur.de/datei/traegernummern-verzeichnis_ba037130.pdf";
const FILE: &str = "Traegernummernverzeichnis.pdf";
const NONE: &str = "keine Angaben vorhanden";
/// Heading in the PDF and field of the snapshot; the first three stand in the column of the contacts.
const FIELDS: [(&str, &str); 8] = [
    ("Telefonnummer:", "phone"), ("Faxnummer:", "fax"), ("E-Mail:", "email"),
    ("Standortbesucheranschrift:", "visitors"), ("Großempfängeranschrift:", "large_recipient"), ("Großkundenanschrift:", "large_customer"), ("Postfachanschrift:", "po_box"), ("Lieferanschrift:", "deliveries"),
];

struct Word<'a> {
    x: f64,
    y: f64,
    text: &'a str,
}
/// The words of a part of the page by lines, from top to bottom.
fn lines(words: &[&Word]) -> Vec<String> {
    let mut words: Vec<_> = words.to_vec();
    words.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut out: Vec<(f64, Vec<&Word>)> = Vec::new();
    for word in words {
        match out.last_mut().filter(|(y, _)| (word.y - y).abs() < 3.0) {
            Some((_, line)) => line.push(word),
            None => out.push((word.y, vec![word])),
        }
    }
    out.into_iter()
        .map(|(_, mut line)| {
            line.sort_by(|a, b| a.x.total_cmp(&b.x));
            line.iter().map(|w| w.text).collect::<Vec<_>>().join(" ")
        })
        .collect()
}
/// "Am Gorzberg Haus 10, 17489 Greifswald" in its parts. An address of a large customer has no street.
fn address(line: &str) -> Result<Value> {
    let (street, town) = match line.rsplit_once(", ") {
        Some((street, town)) => (Some(street.trim()), town),
        None => (None, line),
    };
    let (plz, city) = town.trim().split_once(' ').with_context(|| format!("no postcode in {line:?}"))?;
    ensure!(plz.len() == 5 && plz.bytes().all(|b| b.is_ascii_digit()) && !city.trim().is_empty(), "no postcode in {line:?}");
    Ok(json!({"street":street,"plz":plz,"city":city.trim()}))
}
fn entries(tsv: &str) -> Result<Vec<Value>> {
    let mut pages = BTreeMap::<u32, Vec<Word>>::new();
    for row in tsv.lines().skip(1) {
        let c: Vec<_> = row.split('\t').collect();
        if c.len() == 12 && c[0] == "5" {
            pages.entry(c[1].parse()?).or_default().push(Word { x: c[6].parse()?, y: c[7].parse()?, text: c[11] });
        }
    }
    let mut out = Vec::new();
    for (page, words) in &pages {
        let mut heads: Vec<f64> = words.iter().filter(|w| w.text == "Kreisschlüssel").map(|w| w.y).collect();
        heads.sort_by(f64::total_cmp);
        for (i, head) in heads.iter().enumerate() {
            let end = heads.get(i + 1).copied().unwrap_or(f64::MAX) - 1.0;
            let column = |from: f64, to: f64| words.iter().filter(|w| w.y > head + 8.0 && w.y < end && w.x >= from && w.x < to).collect::<Vec<_>>();
            let digits = |w: &&&Word| w.text.len() == 5 && w.text.bytes().all(|b| b.is_ascii_digit());
            let numbers: Vec<&str> = column(344.0, 404.0).iter().filter(digits).map(|w| w.text).collect();
            let [number] = numbers[..] else { anyhow::bail!("page {page}: an entry with the numbers {numbers:?}") };
            let form = column(404.0, 444.0).iter().map(|w| w.text).find(|t| matches!(*t, "gE" | "zKT")).with_context(|| format!("{number} without a legal form"))?;
            let mut entry = Map::new();
            entry.insert("traeger_nr".into(), json!(number));
            entry.insert("name".into(), json!(lines(&column(180.0, 344.0)).join(" ")));
            entry.insert("legal_form".into(), json!(if form == "zKT" { "zkT" } else { form }));
            let mut found = BTreeMap::<&str, Vec<String>>::new();
            for (from, to, fields) in [(520.0, 626.0, &FIELDS[..3]), (626.0, f64::MAX, &FIELDS[3..])] {
                let mut current = None;
                for line in lines(&column(from, to)) {
                    if let Some((_, field)) = fields.iter().find(|(heading, _)| *heading == line) {
                        current = Some(*field);
                        found.insert(*field, Vec::new());
                    } else if let Some(field) = current {
                        found.get_mut(field).unwrap().push(line);
                    }
                }
            }
            for (heading, field) in FIELDS {
                let text = found.remove(field).with_context(|| format!("{number} without {heading}"))?;
                let value = match field {
                    _ if text.is_empty() || text.join(" ") == NONE => Value::Null,
                    // A long mail address is broken at any place, without a sign.
                    "email" => json!(text.concat().replace(' ', "")),
                    "phone" | "fax" => json!(text.join(" ")),
                    _ => address(&text.join(" ")).with_context(|| format!("{number}, {heading}"))?,
                };
                entry.insert(field.into(), value);
            }
            ensure!(entry["email"].as_str().is_none_or(|m| m.matches('@').count() == 1 && m.contains('.')), "{number} with the mail {}", entry["email"]);
            out.push(Value::Object(entry));
        }
    }
    Ok(out)
}
pub fn collect(http: &mut Http, out: &Path) -> Result<Value> {
    fs::write(out.join(FILE), http.bytes(DIRECTORY, &[])?)?;
    let run = |args: &[&str]| -> Result<String> {
        let done = Command::new("pdftotext").args(args).arg(out.join(FILE)).arg("-").output().context("pdftotext (poppler) is needed to read the directory")?;
        ensure!(done.status.success(), "pdftotext: {}", String::from_utf8_lossy(&done.stderr));
        Ok(String::from_utf8(done.stdout)?)
    };
    let first = run(&["-l", "1"])?;
    let issued = first.split("generiert am:").nth(1).and_then(|t| t.split_whitespace().next()).context("the directory does not state its day")?;
    let issued = chrono::NaiveDate::parse_from_str(issued, "%d.%m.%Y")?.to_string();
    let mut rows = entries(&run(&["-tsv"])?)?;
    ensure!((395..=415).contains(&rows.len()), "the directory has {} Jobcenter", rows.len());
    ensure!(rows.iter().all(|r| !r["visitors"].is_null()), "a Jobcenter without an address");
    for row in &mut rows {
        row["issued"] = json!(issued);
    }
    Ok(json!({"jobcenter":write_rows(out, "directory", rows)?,"issued":issued,"url":DIRECTORY}))
}

#[test]
fn each_entry_is_read_by_the_place_of_its_words() {
    let mut tsv = String::from("level\tpage_num\tpar_num\tblock_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n");
    let mut word = |x: f64, y: f64, text: &str| {
        for (i, w) in text.split(' ').enumerate() {
            tsv += &format!("5\t1\t0\t0\t0\t0\t{}\t{y}\t1\t1\t100\t{w}\n", x + i as f64 * 5.0);
        }
    };
    for (top, number, form, name, contacts, addresses) in [
        (100.0, "03102", "gE", "Jobcenter Mecklenburgische Seenplatte", [vec!["+49-395-766-4096"], vec!["+49-395-766-3333"], vec!["jobcenter-mecklenburgische-", "seenplatte@jobcen", "ter-ge.de"]],
            ["Ponyweg 37-43, 17034 Neubrandenburg", NONE, NONE, "Postfach 110265, 17042 Neubrandenburg", "Ponyweg 37-43, 17034 Neubrandenburg"]),
        (400.0, "23102", "zKT", "Jobcenter LK Göttingen", [vec![NONE], vec![NONE], vec![NONE]], ["Reinhäuser Landstr. 4, 37083 Göttingen", NONE, "37070 Göttingen", NONE, NONE]),
    ] {
        word(13.0, top, "Kreisschlüssel");
        word(349.0, top, "Trägernr.");
        word(14.0, top + 14.0, "13071");
        word(186.0, top + 20.0, name);
        word(352.0, top + 20.0, number);
        word(410.0, top + 20.0, form);
        for (i, text) in contacts.iter().enumerate() {
            word(526.0, top + 12.0 + 40.0 * i as f64, FIELDS[i].0);
            for (n, line) in text.iter().enumerate() {
                word(526.0, top + 22.0 + 40.0 * i as f64 + 10.0 * n as f64, line);
            }
        }
        for (i, text) in addresses.iter().enumerate() {
            word(631.0, top + 12.0 + 30.0 * i as f64, FIELDS[i + 3].0);
            word(631.0, top + 22.0 + 30.0 * i as f64, text);
        }
    }
    word(410.0, 600.0, "1");
    let rows = entries(&tsv).unwrap();
    let at = |street: Option<&str>, plz: &str, city: &str| json!({"street":street,"plz":plz,"city":city});
    assert_eq!(rows, [
        json!({"traeger_nr":"03102","name":"Jobcenter Mecklenburgische Seenplatte","legal_form":"gE","phone":"+49-395-766-4096","fax":"+49-395-766-3333","email":"jobcenter-mecklenburgische-seenplatte@jobcenter-ge.de",
            "visitors":at(Some("Ponyweg 37-43"), "17034", "Neubrandenburg"),"large_recipient":null,"large_customer":null,"po_box":at(Some("Postfach 110265"), "17042", "Neubrandenburg"),"deliveries":at(Some("Ponyweg 37-43"), "17034", "Neubrandenburg")}),
        json!({"traeger_nr":"23102","name":"Jobcenter LK Göttingen","legal_form":"zkT","phone":null,"fax":null,"email":null,
            "visitors":at(Some("Reinhäuser Landstr. 4"), "37083", "Göttingen"),"large_recipient":null,"large_customer":at(None, "37070", "Göttingen"),"po_box":null,"deliveries":null}),
    ]);
    assert!(entries(&tsv.replace("Faxnummer:", "Telefax:")).is_err(), "another layout must stop the collection");
}
