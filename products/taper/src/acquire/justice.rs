use super::{Http, read_rows, write_rows};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
    sync::LazyLock,
};
const BASE: &str = "https://www.justizadressen.nrw.de/de/justiz";
const MATTERS: [&str; 14] = [
    "zivil",
    "familie",
    "mahn",
    "insolv",
    "insolvver",
    "zvg",
    "zwangsvoll",
    "grundbuch",
    "nachlass",
    "betreu",
    "handelsreg",
    "arbeit",
    "sozial",
    "verwaltung",
];
static FIELDS: LazyLock<[(&str, Regex); 4]> = LazyLock::new(|| {
    [
        ("phone", Regex::new(r"Telefon:\s*([^\n]+)").unwrap()),
        ("fax", Regex::new(r"(?:Tele)?[Ff]ax:\s*([^\n]+)").unwrap()),
        (
            "xjustiz_id",
            Regex::new(r"XJustiz-ID:\s*([A-Z0-9]+)").unwrap(),
        ),
        (
            "erv_note",
            Regex::new(r"(Der elektronische Rechtsverkehr[^\n]*)").unwrap(),
        ),
    ]
});
pub(super) fn sel(selector: &str) -> Selector {
    Selector::parse(selector).expect("static selector")
}
pub(super) fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub(super) fn lines(e: ElementRef<'_>) -> String {
    e.text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
fn card(h: ElementRef<'_>) -> Option<Value> {
    let small = h.select(&sel("small")).next();
    let name = clean(
        &h.descendants()
            .filter(|n| !n.ancestors().any(|p| Some(p.id()) == small.map(|s| s.id())))
            .filter_map(|n| n.value().as_text())
            .map(|t| t.text.trim())
            .collect::<Vec<_>>()
            .join(" "),
    );
    if name.len() < 4 {
        return None;
    }
    let mut c = json!({"name":name,"role":if name.to_lowercase().contains("staatsanwaltschaft"){"prosecution"}else{"court"}});
    if let Some(s) = small {
        let note = clean(&lines(s));
        if !note.is_empty() {
            c["note"] = json!(note);
        }
    }
    let Some(block) = h
        .next_siblings()
        .filter_map(ElementRef::wrap)
        .find(|e| e.value().name() == "div")
    else {
        return Some(c);
    };
    for addr in block.select(&sel("address")) {
        let text = lines(addr);
        let key = addr
            .select(&sel("strong"))
            .next()
            .map(|e| clean(&lines(e)))
            .unwrap_or_default();
        let plain = clean(&text.replacen(&key, "", 1))
            .trim_matches([',', ' '])
            .to_owned();
        if key.starts_with("Liefer") {
            c["address"] = json!(plain);
        } else if key.starts_with("Post") {
            c["postal_address"] = json!(plain);
        } else if key.starts_with("Kontakt") {
            for (field, re) in &FIELDS[..2] {
                if let Some(m) = re.captures(&text) {
                    c[*field] = json!(m[1].trim());
                }
            }
            for a in addr.select(&sel("a[href]")) {
                let href = a.attr("href").unwrap_or_default();
                if let Some(mail) = href.strip_prefix("mailto:")
                    && !mail.is_empty()
                    && c.get("email").is_none()
                {
                    c["email"] = json!(mail);
                }
                if (href.starts_with("https://") || href.starts_with("http://"))
                    && c.get("web").is_none()
                {
                    c["web"] = json!(href);
                }
            }
        } else if let Some(m) = FIELDS[2].1.captures(&text) {
            c["xjustiz_id"] = json!(&m[1]);
        }
    }
    if let Some(m) = FIELDS[3].1.captures(&lines(block)) {
        c["erv_note"] = json!(clean(&m[1]));
    } else if let Some(p) = block
        .select(&sel("p"))
        .find(|e| lines(*e).contains("Elektronischer Rechtsverkehr"))
    {
        let items = p
            .next_siblings()
            .filter_map(ElementRef::wrap)
            .find(|e| e.value().name() == "ul")
            .map(|ul| {
                ul.select(&sel("li"))
                    .map(|e| e.text().map(str::trim).collect::<String>())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        c["erv_note"] = json!(format!(
            "Elektronischer Rechtsverkehr in: {}",
            items.join(", ")
        ));
    }
    Some(c)
}
fn parse_page(markup: &str) -> Result<(Vec<Value>, Vec<String>)> {
    if markup.contains("keinen Treffer") {
        return Ok((vec![], vec![]));
    }
    let doc = Html::parse_document(markup);
    let mut hints = Vec::new();
    for text in doc.tree.nodes().filter(|n| {
        n.value()
            .as_text()
            .is_some_and(|t| t.text.trim_start().starts_with("Hinweis"))
    }) {
        if let Some(block) = text
            .ancestors()
            .filter_map(ElementRef::wrap)
            .find(|p| matches!(p.value().name(), "p" | "div"))
        {
            let value = clean(&lines(block));
            let folded = value.to_lowercase();
            if value.len() > 12
                && !folded.contains("für die folgenden angelegenheiten")
                && !folded.contains("auswahlhilfe")
            {
                hints.push(value);
            }
        }
    }
    let cards: Vec<_> = doc.select(&sel("h6")).filter_map(card).collect();
    ensure!(
        !cards.is_empty(),
        "court response contained neither a recognized no-match message nor court cards"
    );
    Ok((cards, hints))
}
pub fn collect(
    http: &mut Http,
    out: &Path,
    postcodes: &[String],
    geography: Option<&Path>,
    matters: &[String],
) -> Result<Value> {
    let mut zips: BTreeSet<_> = postcodes.iter().cloned().collect();
    if let Some(dir) = geography {
        for row in read_rows(dir, "localities")? {
            zips.insert(
                row["postalCode"]
                    .as_str()
                    .context("missing postalCode")?
                    .to_owned(),
            );
        }
    }
    ensure!(
        !zips.is_empty()
            && zips
                .iter()
                .all(|z| z.len() == 5 && z.bytes().all(|b| b.is_ascii_digit())),
        "expected five-digit postal codes or an OpenPLZ snapshot"
    );
    let matters: Vec<&str> = if matters.is_empty() {
        MATTERS.to_vec()
    } else {
        matters.iter().map(String::as_str).collect()
    };
    ensure!(
        matters.iter().all(|m| MATTERS.contains(m)),
        "unknown court matter"
    );
    let mut places = Vec::new();
    let mut misses = Vec::new();
    let mut chains = super::Rows::new(out, "pchains")?;
    let mut hints = super::Rows::new(out, "hinweise")?;
    let mut seen = HashSet::new();
    for zip in &zips {
        let entries = http.json(
            &format!("{BASE}/orte"),
            &[("plzort", zip), ("filter", "gericht")],
        )?;
        let matching: Vec<_> = entries
            .as_array()
            .context("court place array expected")?
            .iter()
            .filter(|v| v["plz"] == *zip)
            .collect();
        if matching.is_empty() {
            misses.push(json!({"plz":zip,"error":"no-entry"}));
        }
        for e in matching {
            let ort = e["ort"].as_str().context("missing place name")?;
            let ortk = &e["ortk"];
            ensure!(!ortk.is_null(), "missing place identifier");
            if !seen.insert((zip.clone(), ortk.clone().to_string())) {
                continue;
            }
            let key = ["gsbl", "gsregbez", "gskreis", "gsort"]
                .map(|k| e[k].as_str().unwrap_or(""))
                .join("|");
            places.push(json!({"plz":zip,"ortk":ortk,"ort":ort,"plzm":e["plzm"],"gebm":e["gebm"],"gs_key":key}));
            for matter in &matters {
                let bytes = http.bytes(
                    &format!("{BASE}/gericht"),
                    &[("plz", zip), ("ort", ort), ("ang", matter)],
                )?;
                let (cards, notes) = parse_page(std::str::from_utf8(&bytes)?)?;
                chains.push(
                    &json!({"plz":zip,"ortk":ortk,"ort":ort,"matter":matter,"cards":cards}),
                )?;
                for text in notes {
                    hints.push(&json!({"plz":zip,"ortk":ortk,"matter":matter,"text":text}))?
                }
            }
        }
    }
    let n = write_rows(out, "places", places)?;
    let missing = write_rows(out, "places_misses", misses)?;
    Ok(
        json!({"postal_codes":zips.len(),"places":n,"pchains":chains.finish()?,"hinweise":hints.finish()?,"places_misses":missing,"matters":matters}),
    )
}
