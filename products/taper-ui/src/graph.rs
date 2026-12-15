use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

const WORKSPACE: i64 = 0;
const DE: i64 = -902;
const EU: i64 = -901;
const FED: i64 = -900;
static NAMES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("regions.json")).unwrap());

#[derive(Deserialize)]
struct Raw {
    nodes: Vec<Value>,
    edges: Vec<Value>,
    #[serde(default)]
    kreise: HashMap<String, String>,
}
#[derive(Clone, Serialize)]
struct Node {
    id: i64,
    kind: String,
    name: String,
    x: f64,
    y: f64,
    depth: usize,
    #[serde(rename = "searchText")]
    search: String,
    #[serde(rename = "virtual", skip_serializing_if = "std::ops::Not::not")]
    synthetic: bool,
}
#[derive(Clone, Serialize)]
struct Link {
    a: i64,
    b: i64,
    rel: String,
    tree: bool,
}
struct Tree {
    nodes: IndexMap<i64, Node>,
    links: Vec<Link>,
    children: HashMap<i64, Vec<i64>>,
    where_: HashMap<i64, (String, String)>,
    districts: HashMap<String, String>,
}
fn judicial(kind: &str) -> bool {
    kind.contains("gericht") || kind.contains("staatsanwalt") || kind == "eu_court"
}
fn region_name(name: &str) -> bool {
    [
        "Regierung von ",
        "Regierung der ",
        "Bezirksregierung ",
        "Regierungspräsidium ",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}
fn priority(rel: &str) -> u8 {
    match rel {
        "parent" => 0,
        "institutional_part" => 1,
        "appeal" => 2,
        _ => 9,
    }
}
impl Tree {
    fn connect(&mut self, a: i64, b: i64, rel: &str, tree: bool) {
        self.links.push(Link {
            a,
            b,
            rel: rel.into(),
            tree,
        });
        if tree {
            self.children.entry(b).or_default().push(a)
        }
    }
    fn hub(&mut self, id: i64, name: String, parent: i64, kind: &str) -> i64 {
        if !self.nodes.contains_key(&id) {
            let search = if kind == "land" && (-16..=-1).contains(&id) {
                name.to_lowercase()
            } else {
                format!("{name} {kind}").to_lowercase()
            };
            self.nodes.insert(
                id,
                Node {
                    id,
                    kind: kind.into(),
                    name,
                    x: 0.,
                    y: 0.,
                    depth: 0,
                    search,
                    synthetic: true,
                },
            );
            self.connect(id, parent, "virtual", true);
        }
        id
    }
    fn land(&mut self, key: &str) -> i64 {
        self.hub(DE, "Deutschland".into(), WORKSPACE, "de_hub");
        let name = NAMES["LAND_NAMES"][key]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Land {key}"));
        self.hub(-key.parse::<i64>().unwrap_or(99), name, DE, "land")
    }
    fn region(&mut self, code: &str, land: &str) -> i64 {
        let parent = self.land(land);
        self.hub(
            -(1000 + code.parse::<i64>().unwrap_or(0)),
            NAMES["RB_NAMES"][code].as_str().unwrap_or(code).into(),
            parent,
            "land",
        )
    }
    fn anchor(&mut self, id: i64) -> i64 {
        let n = &self.nodes[&id];
        let (lc, kc) = self.where_[&id].clone();
        if n.kind.starts_with("eu_") {
            return self.hub(EU, "Europäische Union".into(), WORKSPACE, "eu_hub");
        }
        let is_federal = n.kind == "bundesgericht"
            || [
                "Bundesverwaltungsgericht",
                "Bundesgerichtshof",
                "Bundessozialgericht",
                "Bundesarbeitsgericht",
                "Bundesfinanzhof",
                "Bundesverfassungsgericht",
                "Bundespatentgericht",
            ]
            .iter()
            .any(|x| n.name.starts_with(x));
        if lc.is_empty() || is_federal {
            self.hub(DE, "Deutschland".into(), WORKSPACE, "de_hub");
            return self.hub(FED, "Bund".into(), DE, "land");
        }
        if judicial(&n.kind) {
            let parent = self.land(&lc);
            return self.hub(
                -(lc.parse::<i64>().unwrap_or(0) * 1000 + 500),
                "Justiz".into(),
                parent,
                "justiz",
            );
        }
        if region_name(&n.name) {
            // JavaScript enumerates official numeric region keys first in integer order.
            let found = NAMES["RB_NAMES"]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, v)| n.name.contains(v.as_str().unwrap()))
                .min_by_key(|(k, _)| {
                    if k.starts_with('0') {
                        9999
                    } else {
                        k.parse::<u32>().unwrap_or(9999)
                    }
                })
                .map(|(k, _)| k.clone());
            if let Some(k) = found {
                return self.region(&k, &lc);
            }
        }
        if kc.is_empty() {
            return self.land(&lc);
        }
        let rb = kc.get(..3).unwrap_or("");
        let parent = if NAMES["RB_NAMES"][rb].is_string() {
            self.region(rb, &lc)
        } else {
            self.land(&lc)
        };
        let name = self
            .districts
            .get(&kc)
            .cloned()
            .unwrap_or_else(|| format!("Kreis {kc}"));
        self.hub(
            -(100000 + kc.parse::<i64>().unwrap_or(0)),
            name,
            parent,
            "kreis",
        )
    }
    fn collapse_districts(&mut self) {
        let singles: Vec<_> = self
            .nodes
            .values()
            .filter(|n| {
                n.synthetic
                    && n.id <= -100000
                    && self.children.get(&n.id).is_some_and(|c| c.len() == 1)
            })
            .map(|n| n.id)
            .collect();
        let parents: HashMap<_, _> = self
            .links
            .iter()
            .enumerate()
            .filter(|(_, l)| l.tree)
            .map(|(i, l)| (l.a, i))
            .collect();
        let mut removed = HashSet::new();
        for id in singles {
            let child = self.children[&id][0];
            let (Some(&edge), Some(&below)) = (parents.get(&id), parents.get(&child)) else {
                continue;
            };
            let parent = self.links[edge].b;
            self.links[below].b = parent;
            if let Some(slot) = self
                .children
                .get_mut(&parent)
                .and_then(|rows| rows.iter_mut().find(|v| **v == id))
            {
                *slot = child
            }
            self.children.remove(&id);
            removed.insert(id);
        }
        self.links.retain(|l| !(l.tree && removed.contains(&l.a)));
        self.nodes.retain(|id, _| !removed.contains(id));
    }
    fn group_offices(&mut self) {
        let containers: Vec<_> = self
            .nodes
            .values()
            .filter(|n| n.synthetic && n.id <= -1000)
            .map(|n| n.id)
            .collect();
        let mut next = -2000000;
        let mut parents: HashMap<_, _> = self
            .links
            .iter()
            .enumerate()
            .filter(|(_, l)| l.tree)
            .map(|(i, l)| (l.a, i))
            .collect();
        for group in containers {
            let mut names: IndexMap<String, Vec<i64>> = IndexMap::new();
            for id in self.children.get(&group).into_iter().flatten() {
                let n = &self.nodes[id];
                let name = n.name.split(" - ").next().unwrap_or("").trim();
                if !n.synthetic && !name.is_empty() && name != self.nodes[&group].name {
                    names.entry(name.into()).or_default().push(*id)
                }
            }
            let mut reparented = HashSet::new();
            for (name, ids) in names {
                let existing = ids
                    .iter()
                    .find(|id| self.nodes[*id].name.trim() == name)
                    .copied();
                if ids.len() == 1
                    && (existing.is_some() || !self.nodes[&ids[0]].name.contains(" - "))
                {
                    continue;
                }
                let anchor = existing.unwrap_or_else(|| {
                    let id = next;
                    next -= 1;
                    self.hub(id, name.clone(), group, "gemeinde");
                    self.nodes[&id].search = name.to_lowercase();
                    parents.insert(id, self.links.len() - 1);
                    id
                });
                for child in ids.into_iter().filter(|id| *id != anchor) {
                    reparented.insert(child);
                    self.children.entry(anchor).or_default().push(child);
                    if let Some(index) = parents.get(&child) {
                        self.links[*index].b = anchor
                    }
                }
            }
            if let Some(kids) = self.children.get_mut(&group) {
                kids.retain(|id| !reparented.contains(id));
            }
        }
        for id in self
            .nodes
            .iter()
            .filter(|(_, n)| n.synthetic && n.id <= -1000 && n.id > -100000)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>()
        {
            if let Some(name) = self
                .children
                .get(&id)
                .into_iter()
                .flatten()
                .map(|c| &self.nodes[c].name)
                .find(|s| region_name(s))
                .map(|s| s.split(" - ").next().unwrap().to_owned())
            {
                self.nodes[&id].name = name;
            }
        }
    }
    fn layout(&mut self) {
        let roots = self.children.get(&WORKSPACE).cloned().unwrap_or_default();
        let mut weights = HashMap::<i64, f64>::new();
        let mut work: Vec<_> = roots.iter().map(|id| (*id, false)).collect();
        while let Some((id, visited)) = work.pop() {
            let kids = self.children.get(&id).map(Vec::as_slice).unwrap_or(&[]);
            if visited {
                let sum: f64 = kids.iter().map(|k| weights[k]).sum();
                weights.insert(id, sum.max(1.));
            } else {
                work.push((id, true));
                work.extend(kids.iter().map(|k| (*k, false)));
            }
        }
        let start = -std::f64::consts::FRAC_PI_2;
        let mut work = vec![(WORKSPACE, start, start + std::f64::consts::TAU, 0)];
        while let Some((id, a0, a1, depth)) = work.pop() {
            if depth > 0 {
                let node = self.nodes.get_mut(&id).unwrap();
                let radians = (a0 + a1) / 2.;
                let radius = 90. + (depth - 1) as f64 * 130.;
                node.x = radians.cos() * radius;
                node.y = radians.sin() * radius;
                node.depth = depth;
            }
            let Some(kids) = self.children.get(&id) else {
                continue;
            };
            let total: f64 = kids.iter().map(|id| weights[id].powf(0.62)).sum();
            let mut angle = a0;
            for child in kids {
                let span = (a1 - a0) * weights[child].powf(0.62) / total;
                work.push((*child, angle, angle + span, depth + 1));
                angle += span;
            }
        }
    }
}

// A malformed parent cycle must leave every authority navigable in the tree.
fn cut_cycles(up: &HashMap<i64, (i64, String)>) -> HashSet<i64> {
    let mut done = HashSet::new();
    let mut cut = HashSet::new();
    for id in up.keys() {
        if done.contains(id) {
            continue;
        }
        let mut path = Vec::new();
        let mut at = HashMap::new();
        let mut current = *id;
        while !done.contains(&current) {
            if let Some(&start) = at.get(&current) {
                if let Some(anchor) = path[start..].iter().min() {
                    cut.insert(*anchor);
                }
                break;
            }
            let Some((next, _)) = up.get(&current) else {
                break;
            };
            at.insert(current, path.len());
            path.push(current);
            current = *next;
        }
        done.extend(path);
    }
    cut
}
pub fn build(input: Value) -> Result<Value, String> {
    let input: Raw = serde_json::from_value(input).map_err(|e| e.to_string())?;
    let mut t = Tree {
        nodes: IndexMap::new(),
        links: Vec::new(),
        children: HashMap::new(),
        where_: HashMap::new(),
        districts: input.kreise,
    };
    let parental: HashSet<i64> = input
        .edges
        .iter()
        .filter(|r| r[2] == "parent" && r[0] != r[1])
        .filter_map(|r| r[0].as_i64())
        .collect();
    for r in input.nodes {
        let id = r[0].as_i64().ok_or("Invalid authority ID")?;
        if id <= 0 || t.nodes.contains_key(&id) {
            return Err("Invalid or duplicate authority ID".into());
        }
        let mut kind = r[1].as_str().ok_or("Missing authority kind")?.to_owned();
        let name = r[2].as_str().ok_or("Missing authority name")?.to_owned();
        let lower = name.to_lowercase();
        if kind == "sonstige"
            && !parental.contains(&id)
            && lower.strip_prefix("landratsamt").is_some_and(|rest| {
                rest.starts_with(char::is_whitespace) && !rest.trim().is_empty()
            })
            && !name.contains(" - ")
        {
            kind = "landratsamt".into();
        }
        t.where_.insert(
            id,
            (
                r[3].as_str().unwrap_or("").into(),
                r[4].as_str().unwrap_or("").into(),
            ),
        );
        let search = format!("{} {}", name, kind.replace('_', " ")).to_lowercase();
        t.nodes.insert(
            id,
            Node {
                id,
                kind,
                name,
                search,
                x: 0.,
                y: 0.,
                depth: 0,
                synthetic: false,
            },
        );
    }
    let mut known = HashSet::new();
    let mut up = HashMap::<i64, (i64, String)>::new();
    for r in input.edges {
        let (Some(a), Some(b), Some(rel)) = (r[0].as_i64(), r[1].as_i64(), r[2].as_str()) else {
            return Err("Invalid agency relation".into());
        };
        if a == b
            || !t.nodes.contains_key(&a)
            || !t.nodes.contains_key(&b)
            || !known.insert((a, b, rel.to_owned()))
        {
            continue;
        }
        let structural = matches!(rel, "parent" | "institutional_part")
            || rel == "appeal" && judicial(&t.nodes[&a].kind) && judicial(&t.nodes[&b].kind);
        if structural
            && up
                .get(&a)
                .is_none_or(|(_, last)| priority(rel) < priority(last))
        {
            if let Some((previous, edge)) = up.insert(a, (b, rel.to_owned())) {
                t.connect(a, previous, &edge, false)
            }
        } else {
            t.connect(a, b, rel, false)
        }
    }
    let ids: Vec<_> = t.nodes.keys().copied().collect();
    let cut = cut_cycles(&up);
    t.nodes.insert(
        WORKSPACE,
        Node {
            id: 0,
            kind: "workspace".into(),
            name: "Ansichtsbereiche".into(),
            search: "ansicht workspace institutionenräume".into(),
            x: 0.,
            y: 0.,
            depth: 0,
            synthetic: true,
        },
    );
    for id in ids {
        if let Some((parent, rel)) = up.get(&id)
            && !cut.contains(&id)
        {
            t.connect(id, *parent, rel, true)
        } else {
            let parent = t.anchor(id);
            t.connect(id, parent, "virtual", true)
        }
    }
    t.collapse_districts();
    t.group_offices();
    t.layout();
    Ok(json!({"nodes":t.nodes.into_values().collect::<Vec<_>>(),"links":t.links}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn district_office_root_keeps_departments_and_existing_kinds_separate() {
        let graph = build(json!({
            "nodes": [
                [1,"sonstige","Landratsamt Erding","09","09177"],
                [2,"sonstige","Landratsamt IT","09","09177"],
                [3,"auslaenderbehoerde","Landratsamt Erding","09","09177"],
                [4,"sonstige","Landratsamt Erding - Poststelle","09","09177"]
            ],
            "edges": [[2,1,"parent"]]
        }))
        .unwrap();
        let nodes = graph["nodes"].as_array().unwrap();
        for (id, expected) in [
            (1, "landratsamt"),
            (2, "sonstige"),
            (3, "auslaenderbehoerde"),
            (4, "sonstige"),
        ] {
            assert_eq!(
                nodes.iter().find(|n| n["id"] == id).unwrap()["kind"],
                expected
            );
        }
    }
    #[test]
    fn cycles_in_stale_graphs_remain_navigable() {
        let nodes: Vec<_> = (1..=3)
            .map(|id| json!([id, "gericht", "Gericht", null, null]))
            .collect();
        let graph =
            build(json!({"nodes":nodes,"edges":[[1,2,"parent"],[2,3,"parent"],[3,1,"parent"]]}))
                .unwrap();
        for node in graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["id"].as_i64().unwrap() > 0)
        {
            assert!(node["depth"].as_u64().unwrap() > 0);
        }
    }
}
