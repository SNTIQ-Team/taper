//! Layout targets are recomputed when a branch opens. The search index is
//! built once per loaded register in the browser; each keypress sends a query.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{cell::RefCell, f64::consts::PI};

const GERMANY: i64 = -902;
const EU: i64 = -901;
const DOMAIN_X: f64 = 190.0;
fn stable(id: i64) -> f64 {
    let hash = ((id as u32) ^ 0x9e3779b9).wrapping_mul(0x85ebca6b);
    f64::from((hash ^ (hash >> 13)) % 10000) / 10000.0
}
fn geo(id: i64) -> (f64, f64) {
    match id {
        -1 => (0.02, -0.95),
        -2 => (0.10, -0.70),
        -13 => (0.55, -0.82),
        -4 => (-0.18, -0.60),
        -3 => (-0.18, -0.38),
        -12 => (0.62, -0.40),
        -11 => (0.70, -0.28),
        -15 => (0.32, -0.26),
        -5 => (-0.65, -0.12),
        -6 => (-0.30, 0.12),
        -16 => (0.12, 0.08),
        -14 => (0.58, 0.05),
        -7 => (-0.64, 0.38),
        -10 => (-0.70, 0.64),
        -8 => (-0.26, 0.80),
        -9 => (0.30, 0.74),
        -900 => (-0.72, -0.92),
        _ => (stable(id) - 0.5, stable(id.wrapping_mul(31)) - 0.5),
    }
}

#[derive(Deserialize)]
struct Branch {
    id: i64,
    origin: [f64; 2],
    parent: Option<[f64; 2]>,
    children: Vec<i64>,
}
pub fn branch(input: Value) -> Result<Value, String> {
    let branch: Branch = serde_json::from_value(input).map_err(|e| e.to_string())?;
    Ok(json!(locations(
        branch.id,
        branch.origin,
        branch.parent,
        &branch.children
    )))
}

pub(crate) fn locations(
    id: i64,
    origin: [f64; 2],
    parent: Option<[f64; 2]>,
    children: &[i64],
) -> Vec<(i64, f64, f64)> {
    let [x, y] = origin;
    let mut out = Vec::with_capacity(children.len());
    if id == 0 || id == GERMANY {
        for &child in children {
            let (tx, ty) = if id == 0 {
                (
                    match child {
                        EU => -DOMAIN_X,
                        GERMANY => DOMAIN_X,
                        _ => (stable(child) - 0.5) * DOMAIN_X * 2.,
                    },
                    0.,
                )
            } else {
                let (dx, dy) = geo(child);
                (x + dx * 260., y + dy * 260.)
            };
            out.push((child, tx, ty));
        }
    } else {
        let [px, py] = parent.unwrap_or([0., 0.]);
        let base = (y - py).atan2(x - px);
        let mut remaining = children;
        let mut ring = 0;
        while !remaining.is_empty() {
            let radius = 112. + f64::from(ring) * 76.;
            let capacity = ((PI * 1.55 * radius / 48.).floor() as usize).max(10);
            let count = capacity.min(remaining.len());
            let spread = (PI * 1.55).min(0.24 * (count - 1) as f64 + 0.65);
            let phase = if ring % 2 == 1 {
                0.5 / count as f64
            } else {
                0.
            };
            for (i, id) in remaining[..count].iter().enumerate() {
                let unit = if count == 1 {
                    0.5
                } else {
                    (i as f64 / (count - 1) as f64 + phase).min(1.)
                };
                let angle = base + (unit - 0.5) * spread;
                out.push((*id, x + angle.cos() * radius, y + angle.sin() * radius));
            }
            remaining = &remaining[count..];
            ring += 1;
        }
    }
    out
}

struct SearchEntry {
    id: i64,
    name: String,
    eu: bool,
    haystack: String,
}
thread_local! { static SEARCH:RefCell<Vec<SearchEntry>>=const {RefCell::new(Vec::new())}; }
const EU_NAMES: &[(&str, &str)] = &[
    (
        "gerichtshof der europäischen union",
        "cjeu eugh eu court judicial суд суд єс",
    ),
    (
        "gericht der europäischen union",
        "general court eu tribunal общий суд загальний суд",
    ),
    (
        "europäische zentralbank",
        "ecb ezb central bank центральный банк центральний банк",
    ),
    (
        "datenschutzbeauftrag",
        "edps eudsb data protection privacy datenschutz защита данных захист даних",
    ),
    (
        "rechnungshof",
        "eca european court auditors audit аудит rechnung",
    ),
    ("kommission", "ec commission комиссия комісія kommission"),
    ("parlament", "ep parliament парламент parlament"),
    (
        "europäischer rat",
        "euco european council европейский совет європейська рада",
    ),
    (
        "rat der europäischen union",
        "consil council of the eu совет ес рада єс",
    ),
    (
        "bürgerbeauftrag",
        "eo ombudsman омбудсмен уповноважена complaints",
    ),
];

pub fn index(input: Value) -> Result<Value, String> {
    // Entries arrive sorted by the reader's browser collator. Stable buckets
    // retain that collation among names with identical match relevance.
    let rows: Vec<(i64, String, String)> =
        serde_json::from_value(input).map_err(|e| e.to_string())?;
    let mut entries = Vec::with_capacity(rows.len());
    for (id, kind, name) in rows {
        let name = name.to_lowercase();
        let eu = kind.starts_with("eu_");
        let mut haystack = format!("{} {}", name, kind.replace('_', " ").to_lowercase());
        if eu {
            haystack.push_str(" eu european europa europäische union ес єс institution organ body институт орган інституція");
            let aliases = if name == "gerichtshof" {
                "ecj eugh court of justice суд"
            } else {
                EU_NAMES
                    .iter()
                    .find(|(pattern, _)| name.contains(pattern))
                    .map_or("", |(_, terms)| terms)
            };
            haystack.push(' ');
            haystack.push_str(aliases);
        }
        entries.push(SearchEntry {
            id,
            name,
            eu,
            haystack,
        });
    }
    let len = entries.len();
    SEARCH.with(|state| state.replace(entries));
    Ok(json!(len))
}
pub fn search(input: &Value) -> Result<Value, String> {
    let query = input
        .as_str()
        .ok_or("Invalid authority search query")?
        .trim()
        .to_lowercase();
    if query.chars().count() < 2 {
        return Ok(json!([]));
    }
    Ok(SEARCH.with_borrow(|entries| {
        let mut buckets: [Vec<i64>; 4] = Default::default();
        for e in entries.iter().filter(|e| e.haystack.contains(&query)) {
            let rank = if e.name == query {
                0
            } else if e.name.starts_with(&query) {
                1
            } else if e.eu {
                2
            } else {
                3
            };
            if buckets[rank].len() < 8 {
                buckets[rank].push(e.id)
            }
        }
        json!(buckets.into_iter().flatten().take(8).collect::<Vec<_>>())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_domains_and_municipal_branches_have_stable_positions() {
        assert_eq!(
            branch(json!({"id":0,"origin":[0,0],"children":[EU,GERMANY]})).unwrap(),
            json!([[EU, -190., 0.], [GERMANY, 190., 0.]])
        );
        let nodes =
            branch(json!({"id":31,"origin":[20,10],"parent":[0,10],"children":[1]})).unwrap();
        assert_eq!(nodes, json!([[1, 132., 10.]]));
    }
    #[test]
    fn names_and_languages_preserve_rank_and_replace_the_previous_snapshot() {
        index(json!([
            [1, "sonstige", "Gerichtshof"],
            [2, "eu_court", "Gerichtshof"],
            [3, "eu_body", "Europäische Bürgerbeauftragte"],
            [4, "eu_court", "Gerichtshof der Europäischen Union"]
        ]))
        .unwrap();
        assert_eq!(search(&json!("Gerichtshof")).unwrap(), json!([1, 2, 4]));
        assert_eq!(search(&json!("cjeu")).unwrap(), json!([4]));
        assert_eq!(search(&json!("омбудсмен")).unwrap(), json!([3]));
        index(json!([])).unwrap();
        assert_eq!(search(&json!("cjeu")).unwrap(), json!([]));
    }
}
