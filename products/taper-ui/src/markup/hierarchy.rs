//! A roving-tabindex outline of the same register used by the map. The browser
//! supplies its German collation ranks once; expanding a branch never reloads the graph.
use super::{Ui, copy, esc, icon};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::sync::LazyLock;

const ROOT: i64 = 0;
const GERMANY: i64 = -902;
#[cfg(test)]
const EU: i64 = -901;
const BUND: i64 = -900;

static MARKS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/node-marks.json")).expect("source node marks")
});

#[derive(Deserialize)]
struct Record(i64, String, String, bool, usize);

#[derive(Default)]
struct Outline {
    nodes: HashMap<i64, Record>,
    children: HashMap<i64, Vec<i64>>,
    parents: HashMap<i64, i64>,
}
#[derive(Deserialize)]
struct IndexInput {
    nodes: Vec<Record>,
    children: Vec<(i64, Vec<i64>)>,
}

thread_local! { static REGISTER: RefCell<Outline> = RefCell::new(Outline::default()); }

pub fn index(value: Value) -> Result<Value, String> {
    let input: IndexInput = serde_json::from_value(value).map_err(|e| e.to_string())?;
    let mut index = Outline::default();
    for row in input.nodes {
        if index.nodes.insert(row.0, row).is_some() {
            return Err("Duplicate Taper hierarchy node".into());
        }
    }
    for (parent, mut ids) in input.children {
        ids.retain(|id| index.nodes.contains_key(id));
        // Stable sorting retains edge order for names that compare equal in German.
        ids.sort_by_key(|id| (!matches!(*id, GERMANY | BUND), index.nodes[id].4));
        for id in &ids {
            index.parents.insert(*id, parent);
        }
        index.children.insert(parent, ids);
    }
    let count = index.nodes.len();
    REGISTER.with(|state| state.replace(index));
    Ok(json!(count))
}

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    open: BTreeSet<i64>,
    #[serde(default = "germany")]
    active: i64,
    #[serde(default)]
    event: String,
    id: Option<i64>,
    #[serde(default)]
    lang: String,
}
fn germany() -> i64 {
    GERMANY
}

fn mark(record: &Record) -> &'static str {
    let kind = record.1.as_str();
    let key = if record.3 {
        match kind {
            "eu_hub" => "eu-ring",
            "de_hub" => "de-ring",
            "justiz" => "court-ring",
            _ => "neutral-ring",
        }
    } else {
        let court = kind.contains("gericht") || kind.contains("staatsanwalt") || kind == "eu_court";
        match (kind.starts_with("eu_"), court) {
            (true, true) => "eu-diamond",
            (true, false) => "eu-dot",
            (false, true) => "court-diamond",
            (false, false) => "de-dot",
        }
    };
    MARKS[key].as_str().expect("known graph symbol")
}

impl Outline {
    fn children(&self, id: i64) -> &[i64] {
        self.children
            .get(&id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn visible(&self, open: &BTreeSet<i64>) -> Vec<(i64, usize)> {
        let mut order = Vec::new();
        let mut stack: Vec<_> = self
            .children(ROOT)
            .iter()
            .rev()
            .map(|id| (*id, 0))
            .collect();
        let mut seen = HashSet::new();
        while let Some((id, depth)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            order.push((id, depth));
            if open.contains(&id) {
                stack.extend(self.children(id).iter().rev().map(|id| (*id, depth + 1)));
            }
        }
        order
    }

    fn markup(&self, req: &Request, order: &[(i64, usize)]) -> String {
        let ui = Ui {
            copy: copy(&req.lang),
            heading_class: String::new(),
            data_class: String::new(),
        };
        let mut out = format!(
            r#"<div class="-mt-3" role="tree" aria-label="{}">"#,
            ui.t("mode.tree")
        );
        let mut previous: Option<usize> = None;
        for &(id, depth) in order {
            if let Some(last) = previous {
                if last >= depth {
                    for _ in depth..=last {
                        out.push_str("</div>");
                    }
                }
                if depth == 0 {
                    out.push_str("</div>");
                }
            }
            if depth == 0 {
                out.push_str(r#"<div class="border-b border-[var(--panel-border)] py-2">"#);
            }
            let node = &self.nodes[&id];
            let kids = self.children(id);
            let expanded = req.open.contains(&id);
            let active = req.active == id;
            let name = esc(&node.2);
            write!(out,r#"<div><div class="flex items-stretch gap-1 select-none" style="padding-left:min({}px, {}vw)"><button type="button" class="flex min-h-10 flex-1 min-w-0 items-center gap-2 rounded-lg py-1.5 text-left [.high-contrast_&amp;]:px-2 hover:bg-[var(--c-text-main)]/[0.05] focus-visible:outline focus-visible:outline-2 focus-visible:outline-[var(--c-link)]" role="treeitem" data-tree-id="{id}" aria-level="{}" aria-label="{name}" aria-selected="{active}" tabindex="{}""#,depth*16,depth as f64*3.2,depth+1,if active {0} else {-1}).unwrap();
            if !kids.is_empty() {
                write!(
                    out,
                    r#" aria-expanded="{expanded}">{}"#,
                    icon(
                        "ChevronRight",
                        &format!(
                            "w-4 h-4 text-muted shrink-0 transition-transform duration-150 {}",
                            if expanded { "rotate-90" } else { "" }
                        )
                    )
                )
                .unwrap();
            } else {
                out.push_str(r#"><span class="w-4 shrink-0"></span>"#);
            }
            write!(out,r#"{}<span lang="de" class="min-w-0 break-words hyphens-auto text-[0.9375rem] leading-snug text-main {}">{name}</span>"#,mark(node),if node.3{"font-semibold"}else{""}).unwrap();
            if !kids.is_empty() {
                write!(
                    out,
                    r#"<span class="shrink-0 text-xs tabular-nums text-muted">{}</span>"#,
                    kids.len()
                )
                .unwrap();
            }
            out.push_str("</button>");
            if !node.3 {
                let label = ui.fill("openAuthorityCard", &[("name", &node.2)]);
                write!(out,r#"<button type="button" tabindex="-1" data-tree-inspect="{id}" aria-label="{label}" title="{label}" class="flex min-h-10 w-10 shrink-0 items-center justify-center rounded-lg text-[var(--c-link)] hover:bg-[var(--c-text-main)]/[0.05] focus-visible:outline focus-visible:outline-2 focus-visible:outline-[var(--c-link)]">{}</button>"#,icon("PanelRightOpen","w-4 h-4")).unwrap();
            }
            out.push_str("</div>");
            previous = Some(depth);
        }
        if let Some(depth) = previous {
            for _ in 0..=depth {
                out.push_str("</div>");
            }
            out.push_str("</div>");
        }
        out.push_str("</div>");
        out
    }

    fn transition(&self, mut req: Request) -> Result<Value, String> {
        let mut repaint = req.event == "render";
        let mut focus = None;
        let mut inspect = None;
        let id = req.id.unwrap_or(req.active);
        if let Some(node) = self.nodes.get(&id) {
            match req.event.as_str() {
                "focus" => req.active = id,
                "inspect" if !node.3 => inspect = Some(id),
                "Enter" if !node.3 => inspect = Some(id),
                "activate" | "Enter" if !self.children(id).is_empty() => {
                    if !req.open.insert(id) {
                        req.open.remove(&id);
                    }
                    repaint = true;
                }
                "activate" if !node.3 => inspect = Some(id),
                "ArrowUp" | "ArrowDown" | "Home" | "End" | "ArrowLeft" | "ArrowRight" => {
                    let visible = self.visible(&req.open);
                    let nav = crate::view::tree_key(
                        &json!({"id":id,"key":req.event,"visible":visible.iter().map(|r|r.0).collect::<Vec<_>>(),"parent":self.parents.get(&id),"firstChild":self.children(id).first(),"expanded":req.open.contains(&id)}),
                    )?;
                    focus = nav["focus"].as_i64();
                    if let Some(next) = focus {
                        req.active = next;
                    }
                    match nav["action"].as_str() {
                        Some("open") => {
                            req.open.insert(id);
                            repaint = true;
                        }
                        Some("close") => {
                            req.open.remove(&id);
                            repaint = true;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let html = repaint.then(|| self.markup(&req, &self.visible(&req.open)));
        Ok(json!({"open":req.open,"active":req.active,"focus":focus,"inspect":inspect,"html":html}))
    }
}
pub fn status(value: &Value) -> Value {
    let ui = Ui {
        copy: copy(super::val(value, "lang")),
        heading_class: String::new(),
        data_class: String::new(),
    };
    let contents = if value["error"] == true {
        format!(
            r#"<span>{}</span><button type="button" data-tree-retry="" class="sntiq-btn">{}</button>"#,
            ui.t("graphError"),
            ui.t("retry")
        )
    } else {
        format!(
            "{}{}",
            icon("Loader2", "w-4 h-4 animate-spin"),
            ui.t("germanyLoading")
        )
    };
    json!(format!(
        r#"<div role="status" class="flex min-h-40 flex-wrap items-center gap-3 py-4 text-sm text-main">{contents}</div>"#
    ))
}
pub fn event(value: Value) -> Result<Value, String> {
    let req: Request = serde_json::from_value(value).map_err(|e| e.to_string())?;
    REGISTER.with(|state| state.borrow().transition(req))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outline_keeps_domain_collation_and_real_branches_can_open_as_cards() {
        index(json!({"nodes":[[GERMANY,"de_hub","Deutschland",true,2],[EU,"eu_hub","EU",true,3],[BUND,"bund","Bund",true,1],[12,"amt","<Amt>",false,0]],"children":[[0,[EU,GERMANY]],[GERMANY,[12,BUND]],[BUND,[12]]]})).unwrap();
        let result = event(json!({"event":"ArrowRight","id":GERMANY,"lang":"de"})).unwrap();
        assert_eq!(result["open"], json!([GERMANY]));
        assert!(result["html"].as_str().unwrap().contains("&lt;Amt&gt;"));
        assert_eq!(
            event(json!({"event":"ArrowRight","id":GERMANY,"open":[GERMANY]})).unwrap()["focus"],
            BUND
        );
        assert_eq!(
            event(json!({"event":"Enter","id":12,"open":[GERMANY]})).unwrap()["inspect"],
            12
        );
    }
}
