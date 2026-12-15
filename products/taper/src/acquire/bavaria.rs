use super::{
    Http, Rows,
    justice::{clean, lines, sel},
    write_rows,
};
use anyhow::{Result, ensure};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::LazyLock,
};
const BASE: &str = "https://www.bayernportal.de/dokumente";
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/dokumente/behoerde/(\d+)").unwrap());
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(Hausanschrift|Postanschrift)\n((?:[^\n]+\n)?[^\n]*\d{5}[^\n]*)").unwrap()
});
static CONTACTS: LazyLock<[(&str, Regex); 3]> = LazyLock::new(|| {
    [
        ("phone", Regex::new(r"Telefon\n([+\d][^\n]*)").unwrap()),
        (
            "fax",
            Regex::new(r"(?:Tele)?[Ff]ax\n([+\d][^\n]*)").unwrap(),
        ),
        ("email", Regex::new(r"E-Mail\n([^\s@]+@[^\s]+)").unwrap()),
    ]
});
fn id(e: ElementRef<'_>) -> Option<&str> {
    ID.captures(e.attr("href")?)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
}
fn get(http: &mut Http, part: &str) -> Result<Option<Html>> {
    let result = http.get(&format!("{BASE}/{part}"), &[])?;
    if result.status == 404 {
        return Ok(None);
    }
    Ok(Some(Html::parse_document(std::str::from_utf8(
        &result.data,
    )?)))
}
fn walk(
    list: ElementRef<'_>,
    root: &str,
    parent: Option<&str>,
    depth: usize,
    rows: &mut Vec<Value>,
) {
    for li in list.child_elements().filter(|e| e.value().name() == "li") {
        let sub = li.child_elements().find(|e| e.value().name() == "ul");
        let link = li.select(&sel("a[href]")).find(|a| {
            id(*a).is_some() && !a.ancestors().any(|n| Some(n.id()) == sub.map(|s| s.id()))
        });
        let oid = link.and_then(id);
        let name = if let Some(a) = link {
            a.attr("aria-label")
                .map(clean)
                .unwrap_or_else(|| clean(&lines(a)))
        } else {
            li.select(&sel("span.collapsible-list-title"))
                .next()
                .map(|t| clean(&lines(t)))
                .unwrap_or_default()
        };
        let mut key = parent.map(str::to_owned);
        let mut next_depth = depth;
        if !name.is_empty() && oid != Some(root) {
            let next = oid
                .map(str::to_owned)
                .unwrap_or_else(|| format!("synth:{root}:{}", rows.len() + 1));
            rows.push(
                json!({"key":next,"oe_id":oid,"parent_key":parent,"depth":depth,"name":name}),
            );
            key = Some(next);
            next_depth += 1;
        }
        if let Some(child) = sub {
            walk(child, root, key.as_deref(), next_depth, rows)
        }
    }
}
fn tree(doc: &Html, root: &str) -> Vec<Value> {
    let candidates: Vec<_> = doc
        .select(&sel("ul"))
        .filter(|u| {
            u.child_elements().any(|e| {
                e.value().name() == "li"
                    && e.attr("class")
                        .is_some_and(|c| c.contains("collapsible-list"))
            })
        })
        .collect();
    let ids: HashSet<_> = candidates.iter().map(|e| e.id()).collect();
    let mut rows = Vec::new();
    for node in candidates
        .iter()
        .filter(|n| !n.ancestors().any(|p| ids.contains(&p.id())))
    {
        walk(*node, root, None, 0, &mut rows)
    }
    rows
}
fn detail(doc: &Html, row: &mut Value) {
    let text = doc
        .tree
        .nodes()
        .filter(|n| {
            !n.ancestors()
                .filter_map(ElementRef::wrap)
                .any(|p| matches!(p.value().name(), "script" | "style" | "template"))
        })
        .filter_map(|n| n.value().as_text())
        .map(|t| t.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    for c in ADDRESS.captures_iter(&text) {
        let field = if &c[1] == "Hausanschrift" {
            "address"
        } else {
            "postal_address"
        };
        if row.get(field).is_none() {
            row[field] = json!(c[2].replace('\n', " ").trim())
        }
    }
    for (field, regex) in CONTACTS.iter() {
        if let Some(c) = regex.captures(&text) {
            row[*field] = json!(c[1].trim())
        }
    }
}
pub fn collect(
    http: &mut Http,
    out: &Path,
    roots_filter: &[String],
    limit: Option<usize>,
) -> Result<Value> {
    let doc = get(http, "behoerdeordner/8111031172")?
        .ok_or_else(|| anyhow::anyhow!("BayernPortal root directory not found"))?;
    let mut known = BTreeMap::new();
    for a in doc.select(&sel("a[href]")) {
        if let Some(key) = id(a) {
            let name = clean(&lines(a));
            if name.chars().count() > 3 {
                known.entry(key.to_owned()).or_insert(name);
            }
        }
    }
    ensure!(
        !known.is_empty(),
        "BayernPortal returned an empty root directory"
    );
    ensure!(
        roots_filter.iter().all(|k| known.contains_key(k)),
        "unknown BayernPortal root"
    );
    write_rows(
        out,
        "roots",
        known
            .iter()
            .map(|(id, name)| json!({"root_id":id,"name":name})),
    )?;
    let mut units = Rows::new(out, "units")?;
    let mut misses = Rows::new(out, "misses")?;
    let mut n = 0;
    for (root, name) in known
        .iter()
        .filter(|(id, _)| roots_filter.is_empty() || roots_filter.contains(id))
        .take(limit.unwrap_or(usize::MAX))
    {
        n += 1;
        let Some(doc) = get(http, &format!("behoerde/{root}/organigramm"))? else {
            misses.push(&json!({"root":{"root_id":root,"name":name},"error":"no-organigramm"}))?;
            continue;
        };
        for mut row in tree(&doc, root) {
            row["root_id"] = json!(root);
            row["root_name"] = json!(name);
            if let Some(oid) = row["oe_id"].as_str()
                && let Some(doc) = get(http, &format!("behoerde/{oid}"))?
            {
                detail(&doc, &mut row)
            }
            units.push(&row)?;
        }
    }
    Ok(
        json!({"directory":known.len(),"roots_requested":n,"units":units.finish()?,"misses":misses.finish()?}),
    )
}
