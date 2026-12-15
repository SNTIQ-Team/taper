use super::{Http, write_rows};
use anyhow::{Context, Result, ensure};
use calamine::{Data, Reader, Xlsx, open_workbook};
use serde_json::{Value, json};
use std::{fs, path::Path};

const STRUCTURE: &str = "https://statistik.arbeitsagentur.de/DE/Statischer-Content/Grundlagen/Klassifikationen/Regionale-Gliederungen/Gebietsstruktur-Traeger-Grundsicherung/Generische-Publikationen/Gebietsstruktur-Traeger-Grundsicherung-XLS.xlsx";
const ASSIGNMENT: &str = "https://statistik.arbeitsagentur.de/DE/Statischer-Content/Grundlagen/Klassifikationen/Regionale-Gliederungen/Generische-Publikationen/Zuordnung-Jobcenter.xlsx";
const MUNICIPALITIES: &str = "https://www.destatis.de/DE/Themen/Laender-Regionen/Regionales/Gemeindeverzeichnis/Administrativ/Archiv/GVAuszugQ/AuszugGV2QAktuell.xlsx?__blob=publicationFile";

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
        column(head, "Kreis").unwrap(),
        column(head, "mehrere"),
    );
    let links=tab[row+1..].iter().filter(|r|!cell(r,nr).is_empty() && cell(r,kreis).starts_with(|c:char|c.is_ascii_digit())).map(|r|json!({"traeger_nr":cell(r,nr),"kreis_ags":format!("{:0>5}",cell(r,kreis)),"kreis_name":cell(r,name),"split":split.is_some_and(|i|!cell(r,i).is_empty())}));
    let m = write_rows(out, "zuordnung", links)?;
    ensure!(n > 0 && m > 0, "empty BA registry");
    Ok(
        json!({"traeger":n,"zuordnung":m,"source":if input.is_some(){"saved workbook"}else{"publisher download"}}),
    )
}
pub fn destatis(http: &mut Http, out: &Path, input: Option<&Path>) -> Result<Value> {
    obtain(http, out, input, "AuszugGV.xlsx", MUNICIPALITIES)?;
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
        json!({"gemeinden":write_rows(out,"gemeinden",values)?,"source":if input.is_some(){"saved workbook"}else{"publisher download"}}),
    )
}
