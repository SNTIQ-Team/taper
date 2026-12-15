use crate::Letter;
use anyhow::{Context, Result, bail};
use regex::Regex;
use roxmltree::Node;
use std::{
    io::{Cursor, Read, Write},
    ops::Range,
    sync::LazyLock,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
static POSTAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\d{4,5})\s+(.*)$").unwrap());
fn is(n: Node, name: &str) -> bool {
    n.has_tag_name((W, name))
}
fn xml(s: &str) -> String {
    let mut r = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '&' => r.push_str("&amp;"),
            '<' => r.push_str("&lt;"),
            '>' => r.push_str("&gt;"),
            c if c >= ' ' => r.push(c),
            _ => {}
        }
    }
    r
}
fn run(text: &str) -> String {
    let mut body = String::new();
    let mut buf = String::new();
    let flush = |buf: &mut String, body: &mut String| {
        if buf.is_empty() {
            return;
        }
        let preserve = buf.starts_with(char::is_whitespace) || buf.ends_with(char::is_whitespace);
        body.push_str(if preserve {
            "<w:t xml:space=\"preserve\">"
        } else {
            "<w:t>"
        });
        body.push_str(&xml(buf));
        body.push_str("</w:t>");
        buf.clear();
    };
    for c in text.chars() {
        if matches!(c, '\t' | '\r' | '\n') {
            flush(&mut buf, &mut body);
            body.push_str(if c == '\t' { "<w:tab/>" } else { "<w:br/>" });
        } else {
            buf.push(c)
        }
    }
    flush(&mut buf, &mut body);
    body
}
fn opening(raw: &str) -> &str {
    &raw[..=raw.find('>').unwrap()]
}
fn fragment(n: Node, source: &str) -> String {
    source[n.range()].to_owned()
}
#[derive(Clone)]
struct Para {
    range: Range<usize>,
    raw: String,
    tag: String,
    props: String,
    run_props: String,
    body: bool,
    text: String,
    dirty: bool,
    deleted: bool,
    before: Vec<Para>,
    after: Vec<Para>,
}
impl Para {
    fn read(p: Node, source: &str) -> Self {
        let raw = fragment(p, source);
        let runs: Vec<_> = p.children().filter(|n| is(*n, "r")).collect();
        let mut text = String::new();
        for r in &runs {
            for n in r.children() {
                if is(n, "t") {
                    text.push_str(n.text().unwrap_or(""))
                } else if is(n, "tab") {
                    text.push('\t')
                } else if is(n, "br") || is(n, "cr") {
                    text.push('\n')
                }
            }
        }
        let props = p
            .children()
            .find(|n| is(*n, "pPr"))
            .map(|n| fragment(n, source))
            .unwrap_or_default();
        let run_props = runs
            .first()
            .and_then(|r| r.children().find(|n| is(*n, "rPr")))
            .map(|n| fragment(n, source))
            .unwrap_or_default();
        Self {
            range: p.range(),
            tag: opening(&raw).to_owned(),
            raw,
            props,
            run_props,
            body: p.parent().is_some_and(|n| is(n, "body")),
            text,
            dirty: false,
            deleted: false,
            before: vec![],
            after: vec![],
        }
    }
    fn set(&mut self, text: String) {
        if self.text != text {
            self.text = text;
            self.dirty = true;
        }
    }
    fn added(&self, text: &str, inherit: bool) -> Self {
        Self {
            range: 0..0,
            raw: String::new(),
            tag: "<w:p>".into(),
            props: if inherit {
                self.props.clone()
            } else {
                String::new()
            },
            run_props: String::new(),
            body: true,
            text: text.to_owned(),
            dirty: true,
            deleted: false,
            before: vec![],
            after: vec![],
        }
    }
    fn rendered(&self, out: &mut String) {
        for p in &self.before {
            p.rendered(out)
        }
        if !self.deleted {
            if !self.dirty {
                out.push_str(&self.raw)
            } else {
                out.push_str(&self.tag);
                out.push_str(&self.props);
                out.push_str("<w:r>");
                out.push_str(&self.run_props);
                out.push_str(&run(&self.text));
                out.push_str("</w:r></w:p>")
            }
        }
        for p in &self.after {
            p.rendered(out)
        }
    }
}
fn cleaned(text: &str) -> String {
    let mut lines: Vec<&str> = vec![];
    let norm = |s: &str| {
        s.replace(
            ['\u{200b}', '\u{200c}', '\u{200d}', '\u{feff}', '\u{2060}'],
            "",
        )
        .trim()
        .to_owned()
    };
    for line in text.split('\n') {
        let n = norm(line);
        if matches!(
            n.as_str(),
            "Per Fax vorab:" | "Tel.:" | "Fax:" | "E-Mail:" | "Ihr Schreiben vom"
        ) {
            continue;
        }
        if n.split_once('/')
            .is_some_and(|(a, b)| matches!(a.trim(), "-" | "–") && matches!(b.trim(), "-" | "–"))
        {
            if lines.last().is_some_and(|l| {
                matches!(
                    norm(l).as_str(),
                    "Unser Az. / Schr. v." | "Unser Az.." | "Unser Az."
                )
            }) {
                lines.pop();
            }
            continue;
        }
        lines.push(line);
    }
    let mut result = vec![];
    for line in lines {
        if !line.trim().is_empty() || result.last().is_none_or(|v: &&str| !v.trim().is_empty()) {
            result.push(line)
        }
    }
    result.join("\n")
}
fn add_tabs(props: &mut String) {
    let tabs = "<w:tab w:val=\"left\" w:pos=\"1587\"/><w:tab w:val=\"left\" w:pos=\"3288\"/>";
    if let Some(pos) = props.find("</w:tabs>") {
        props.insert_str(pos, tabs)
    } else if let Some(pos) = props.find("</w:pPr>") {
        props.insert_str(pos, &format!("<w:tabs>{tabs}</w:tabs>"))
    } else {
        *props = format!("<w:pPr><w:tabs>{tabs}</w:tabs></w:pPr>")
    }
}
fn layout(letter: &Letter, source: &str) -> Result<String> {
    let tree = roxmltree::Document::parse(source)?;
    let mut paras: Vec<_> = tree
        .descendants()
        .filter(|n| is(*n, "p") && n.parent().is_some_and(|p| is(p, "tc") || is(p, "body")))
        .map(|n| Para::read(n, source))
        .collect();
    if paras.is_empty() {
        bail!("template has no Word paragraphs")
    }
    let sender = |i: usize| letter.sender.get(i).map(String::as_str).unwrap_or("");
    let postal = sender(2);
    let captures = POSTAL.captures(postal);
    let zip = captures.as_ref().map_or("", |c| c.get(1).unwrap().as_str());
    let mut town = captures
        .as_ref()
        .map_or(postal, |c| c.get(2).unwrap().as_str());
    if town.is_empty() {
        town = letter.ort.as_deref().unwrap_or("")
    }
    let recipient: Vec<_> = letter
        .recipient
        .iter()
        .map(String::as_str)
        .filter(|l| !l.trim().is_empty())
        .collect();
    let r = |i: usize| recipient.get(i).copied().unwrap_or("");
    let last = recipient.get(3..).unwrap_or(&[]).join(", ");
    let info: Vec<_> = letter
        .info_lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.split_once(':').map_or(l.as_str(), |(_, v)| v).trim())
        .collect();
    let vars = [
        ("%NAME_A%", sender(0)),
        ("%STR_A%", sender(1)),
        ("%POST_A%", zip),
        ("%ORT_A%", town),
        ("%NAME_B%", r(0)),
        ("%ADR_1%", r(1)),
        ("%ADR_2%", r(2)),
        ("%ADR_3%", &last),
        ("%DATE%", &letter.date),
        ("%FAX_B%", letter.fax_vorab.as_deref().unwrap_or("")),
        ("%TEL_A%", ""),
        ("%FAX_A%", ""),
        ("%EMAIL_A%", ""),
        ("%B_ACT%", info.first().copied().unwrap_or("–")),
        ("%B_DATE%", info.get(1).copied().unwrap_or("–")),
        ("%S_AZ%", "–"),
        ("%S_DATE%", "–"),
        ("%THEME_1%", &letter.subject),
        ("%DATE_B%", ""),
    ];
    let mut tab_values = false;
    let mut dots = false;
    let mut signed = false;
    let mut stub = false;
    let signature = letter.signature_name.as_deref().unwrap_or("");
    let names: Vec<_> = signature
        .split('\n')
        .filter(|s| !s.trim().is_empty())
        .collect();
    let main = names.first().copied().unwrap_or("");
    let dot_count = |s: &str| "…".repeat((s.chars().count() + 6).clamp(14, 34));
    let adjust = Regex::new(r#"<w:sz w:val="[^"]*"\s*/>"#).unwrap();
    for p in &mut paras {
        let orig = p.text.clone();
        let mut filled = orig.clone();
        if filled.contains('%') {
            for (k, v) in vars {
                filled = filled.replace(k, v);
            }
        }
        p.set(cleaned(&filled));
        if p.body && orig.trim() == "Mustertext" {
            let mut body: Vec<_> = letter.body.split("\n\n").collect();
            if body.first().is_some_and(|v| v.starts_with("Sehr geehrte")) {
                body.remove(0);
            }
            if body
                .last()
                .is_some_and(|v| v.trim() == "Mit freundlichen Grüßen")
            {
                body.pop();
            }
            p.set(body.first().copied().unwrap_or("").into());
            for b in body.iter().skip(1) {
                p.after.push(p.added("", true));
                p.after.push(p.added(b, true));
            }
        }
        if p.body
            && matches!(
                orig.trim(),
                "Anlagen" | "Anlage X" | "Anlage Y" | "Anlage Z"
            )
        {
            if let Some(a) = letter.attachments.as_deref().filter(|a| !a.is_empty())
                && !stub
            {
                stub = true;
                for line in a
                    .replace("Anlagen:", "")
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    p.after.push(p.added(line, true));
                }
            } else {
                p.deleted = true
            }
        }
        if p.text.contains("●") {
            p.set(p.text.replace(" ● ", " • "));
            if adjust.is_match(&p.run_props) {
                p.run_props = adjust
                    .replace_all(&p.run_props, r#"<w:sz w:val="16"/>"#)
                    .to_string()
            } else if let Some(pos) = p.run_props.find("</w:rPr>") {
                p.run_props.insert_str(pos, r#"<w:sz w:val="16"/>"#)
            }
        }
        if !p.body && orig.replace('\t', " ").trim().starts_with("Ort") {
            p.set("Ort\tDatum\tIhr Az. / Schr. v.".into());
            add_tabs(&mut p.props);
            p.dirty = true;
            tab_values = true;
        } else if !p.body && tab_values && !p.text.trim().is_empty() {
            let value = p
                .text
                .trim()
                .split('\t')
                .filter(|s| !s.is_empty())
                .take(3)
                .collect::<Vec<_>>()
                .join("\t");
            p.set(value);
            add_tabs(&mut p.props);
            p.dirty = true;
            tab_values = false;
        }
        if p.body && !orig.trim().is_empty() && orig.trim().chars().all(|c| c == '…') {
            dots = true;
            p.set(dot_count(if main.is_empty() { sender(0) } else { main }));
        } else if p.body && dots && !signed && orig.trim() == "%NAME_A%" {
            signed = true;
            if letter.signature_name.as_deref() == Some("") {
                p.set(String::new());
            }
            if !names.is_empty() {
                p.set(main.into());
                for other in names.iter().skip(1) {
                    p.after.push(p.added("", true));
                    p.after.push(p.added(&dot_count(other), true));
                    p.after.push(p.added(other, true));
                }
            }
        }
    }
    // The template contains deliberate pre-address blanks and numerous optional body slots.
    // Follow Word's direct body-paragraph ordering, ignoring table-cell paragraphs.
    let mut indexes = vec![];
    for (i, p) in paras.iter().enumerate() {
        if p.body && !p.deleted {
            indexes.push((i, None));
            for j in 0..p.after.len() {
                indexes.push((i, Some(j)))
            }
        }
    }
    let get = |p: &[Para], i: usize, j: Option<usize>| {
        j.map_or_else(
            || p[i].text.trim().is_empty(),
            |j| p[i].after[j].text.trim().is_empty(),
        )
    };
    let mut trailing = 0;
    for &(i, j) in indexes.iter().rev() {
        if !get(&paras, i, j) {
            break;
        }
        trailing += 1;
        if trailing > 1 {
            if let Some(j) = j {
                paras[i].after[j].deleted = true
            } else {
                paras[i].deleted = true
            }
        }
    }
    let mut blanks = 0;
    let first = letter
        .subject
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(40)
        .collect::<String>();
    let mut found = false;
    for (i, j) in indexes {
        if j.map_or(paras[i].deleted, |j| paras[i].after[j].deleted) {
            continue;
        }
        if get(&paras, i, j) {
            blanks += 1;
            if blanks > 2 {
                if let Some(j) = j {
                    paras[i].after[j].deleted = true
                } else {
                    paras[i].deleted = true
                }
            }
        } else {
            if !found && j.is_none() && !first.is_empty() && paras[i].text.starts_with(&first) {
                found = true;
                for _ in blanks.min(2)..3 {
                    let p = paras[i].added("", false);
                    paras[i].before.push(p);
                }
            }
            blanks = 0;
        }
    }
    let mut out = String::with_capacity(source.len());
    let mut pos = 0;
    for p in paras {
        out.push_str(
            source
                .get(pos..p.range.start)
                .context("overlapping template paragraphs")?,
        );
        p.rendered(&mut out);
        pos = p.range.end;
    }
    out.push_str(&source[pos..]);
    Ok(out)
}
pub fn fill(letter: &Letter, template: &[u8]) -> Result<Vec<u8>> {
    let mut archive = ZipArchive::new(Cursor::new(template))?;
    let mut buffer = Cursor::new(Vec::new());
    let mut result = ZipWriter::new(&mut buffer);
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        if file.name()? == "word/document.xml" {
            let mut data = String::new();
            let mode = file.compression();
            let options = SimpleFileOptions::default().compression_method(mode);
            let mut file = file;
            file.read_to_string(&mut data)?;
            result.start_file("word/document.xml", options)?;
            result.write_all(layout(letter, &data)?.as_bytes())?;
        } else {
            result.raw_copy_file(file)?
        }
    }
    result.finish()?;
    Ok(buffer.into_inner())
}
