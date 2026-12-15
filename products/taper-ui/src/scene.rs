//! Interaction and animation state of the institutional map. Coordinates cross
//! the browser boundary only for visible institutions and actual pointer events.
use crate::constellation::locations;
use indexmap::{IndexMap, IndexSet};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const ROOT: i64 = 0;
const MAX_ZOOM: f64 = 5.;
const MIN_ZOOM: f64 = 0.18;
#[derive(Deserialize)]
struct GraphInput {
    virtuals: Vec<i64>,
    branches: Vec<(i64, Vec<i64>, Vec<i64>)>,
}
#[derive(Default)]
struct SceneGraph {
    virtuals: HashSet<i64>,
    children: HashMap<i64, Vec<i64>>,
    ordered: HashMap<i64, Vec<i64>>,
    parents: HashMap<i64, i64>,
}
thread_local! {
    static REGISTER:RefCell<SceneGraph>=RefCell::default();
    static SCENE:RefCell<Scene>=RefCell::default();
}
pub fn index(data: Value) -> Result<Value, String> {
    let source: GraphInput = serde_json::from_value(data).map_err(|e| e.to_string())?;
    let mut graph = SceneGraph {
        virtuals: source.virtuals.into_iter().collect(),
        ..Default::default()
    };
    for (parent, kids, sorted) in source.branches {
        for child in &kids {
            graph.parents.insert(*child, parent);
        }
        graph.children.insert(parent, kids);
        graph.ordered.insert(parent, sorted);
    }
    let count = graph.parents.len();
    REGISTER.with(|r| r.replace(graph));
    Ok(json!(count))
}
#[derive(Clone, Copy, Default)]
struct Node {
    current: [f64; 2],
    target: [f64; 2],
}
#[derive(Default)]
struct Scene {
    nodes: HashMap<i64, Node>,
    open: IndexSet<i64>,
    focused: IndexSet<i64>,
    camera: [f64; 3],
    target: Option<[f64; 3]>,
    hover: Option<i64>,
    settling: u8,
    all_relations: bool,
    pointers: IndexMap<i64, [f64; 2]>,
    moved: f64,
    pinch: f64,
    width: f64,
    height: f64,
}
fn overview(width: f64) -> [f64; 3] {
    [0., 0., ((width.max(1.) - 104.) / 380.).clamp(0.38, 1.05)]
}
impl Scene {
    fn visible(&self, graph: &SceneGraph) -> IndexSet<i64> {
        let mut seen = IndexSet::from([ROOT]);
        let mut stack = vec![ROOT];
        while let Some(id) = stack.pop() {
            if self.open.contains(&id) {
                for child in graph.children.get(&id).into_iter().flatten() {
                    if seen.insert(*child) {
                        stack.push(*child);
                    }
                }
            }
        }
        seen
    }
    fn expand(&mut self, graph: &SceneGraph, id: i64) {
        self.open.insert(id);
        let Some(node) = self.nodes.get(&id).copied() else {
            return;
        };
        if let Some(kids) = graph.ordered.get(&id) {
            let parent = graph
                .parents
                .get(&id)
                .and_then(|id| self.nodes.get(id))
                .map(|n| n.target);
            for (child, x, y) in locations(id, node.target, parent, kids) {
                let record = self.nodes.entry(child).or_insert(Node {
                    current: node.target,
                    target: node.target,
                });
                record.target = [x, y];
            }
        }
        self.settling = 34;
    }
    fn collapse(&mut self, graph: &SceneGraph, id: i64) {
        let mut stack = vec![id];
        let mut visited = HashSet::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            self.open.shift_remove(&id);
            stack.extend(graph.children.get(&id).into_iter().flatten().copied());
        }
        self.open.insert(ROOT);
        self.settling = 24;
    }
    fn path(&mut self, graph: &SceneGraph, id: i64) {
        let mut path = IndexSet::new();
        let mut at = graph.parents.get(&id);
        while let Some(parent) = at {
            if !path.insert(*parent) || *parent == ROOT {
                break;
            }
            at = graph.parents.get(parent);
        }
        for id in path.into_iter().rev() {
            self.expand(graph, id);
        }
    }
    fn target_node(&mut self, id: i64, zoom: f64) {
        if let Some(n) = self.nodes.get(&id) {
            self.target = Some([n.target[0], n.target[1], zoom]);
        }
    }
    fn focus(&mut self, graph: &SceneGraph, ids: Vec<i64>) {
        if let Some(&first) = ids.first() {
            for &id in ids.iter().take(8) {
                self.path(graph, id);
            }
            self.target_node(first, 1.2);
        }
        self.focused = ids.into_iter().collect();
    }
    fn at(&self, graph: &SceneGraph, point: [f64; 2]) -> Option<i64> {
        let [cx, cy, z] = self.camera;
        let x = (point[0] - self.width / 2.) / z + cx;
        let y = (point[1] - self.height / 2.) / z + cy;
        let mut nearest = None;
        let mut distance = (14. / z + 8.).powi(2);
        for id in self.visible(graph) {
            if id == ROOT {
                continue;
            }
            if let Some(node) = self.nodes.get(&id) {
                let d = (node.current[0] - x).powi(2) + (node.current[1] - y).powi(2);
                if d < distance {
                    nearest = Some(id);
                    distance = d;
                }
            }
        }
        nearest
    }
    fn toggle(&mut self, graph: &SceneGraph, id: i64) -> Option<i64> {
        if id != ROOT && self.open.contains(&id) {
            self.collapse(graph, id);
        } else if graph.children.get(&id).is_some_and(|v| !v.is_empty()) {
            self.expand(graph, id);
            self.target_node(id, self.camera[2].max(0.9));
        } else if !graph.virtuals.contains(&id) {
            return Some(id);
        }
        None
    }
    fn zoom(&mut self, factor: f64) {
        self.camera[2] = (self.camera[2] * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.target = None;
    }
    fn touch_distance(&self) -> f64 {
        let mut v = self.pointers.values();
        if let (Some(a), Some(b)) = (v.next(), v.next()) {
            (a[0] - b[0]).hypot(a[1] - b[1])
        } else {
            0.
        }
    }
    fn frame(&mut self, graph: &SceneGraph) -> Value {
        if let Some(target) = self.target {
            for (current, next) in self.camera.iter_mut().zip(target) {
                *current += (next - *current) * 0.12;
            }
            if (target[0] - self.camera[0]).abs() < 0.5
                && (target[1] - self.camera[1]).abs() < 0.5
                && (target[2] - self.camera[2]).abs() < 0.01
            {
                self.camera = target;
                self.target = None;
            }
        }
        let easing = self.settling > 0;
        self.settling = self.settling.saturating_sub(1);
        let mut rows = Vec::new();
        for id in self.visible(graph) {
            let Some(node) = self.nodes.get_mut(&id) else {
                continue;
            };
            if easing {
                if self.settling == 0 {
                    node.current = node.target;
                } else {
                    for i in 0..2 {
                        node.current[i] += (node.target[i] - node.current[i]) * 0.24;
                    }
                }
            }
            rows.push((id, node.current[0], node.current[1]));
        }
        json!({"camera":self.camera,"nodes":rows,"open":self.open.iter().collect::<Vec<_>>(),
            "focus":self.focused.iter().collect::<Vec<_>>(),"hover":self.hover,
            "allRelations":self.all_relations,"pending":self.target.is_some()||self.settling>0})
    }
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    Start {
        width: f64,
        height: f64,
        #[serde(default)]
        focus: Vec<i64>,
    },
    Resize {
        width: f64,
        height: f64,
    },
    Focus {
        ids: Vec<i64>,
    },
    PickAuthority {
        id: i64,
    },
    PickPlace {
        ags: String,
    },
    Zoom {
        factor: f64,
    },
    Reset,
    Collapse,
    Relations,
    Down {
        id: i64,
        point: [f64; 2],
    },
    Move {
        id: i64,
        point: [f64; 2],
    },
    Leave,
    Up {
        id: i64,
        point: [f64; 2],
    },
    Cancel {
        id: i64,
    },
    Double {
        point: [f64; 2],
    },
    Frame,
}
pub fn event(data: Value) -> Result<Value, String> {
    let kind: Event = serde_json::from_value(data).map_err(|e| e.to_string())?;
    REGISTER.with(|reg| {
        SCENE.with(|state| {
            let graph = reg.borrow();
            let mut s = state.borrow_mut();
            let mut inspect = None;
            match kind {
                Event::Start {
                    width,
                    height,
                    focus,
                } => {
                    *s = Scene {
                        width,
                        height,
                        camera: overview(width),
                        ..Default::default()
                    };
                    s.nodes.insert(ROOT, Node::default());
                    s.expand(&graph, ROOT);
                    s.focus(&graph, focus);
                }
                Event::Resize { width, height } => {
                    if s.open.len() == 1 && (s.width - width).abs() > 1. {
                        s.camera = overview(width);
                        s.target = None;
                    }
                    s.width = width;
                    s.height = height;
                }
                Event::Focus { ids } => s.focus(&graph, ids),
                Event::PickAuthority { id } => {
                    s.path(&graph, id);
                    s.target_node(id, 1.6);
                    s.focused.insert(id);
                }
                Event::PickPlace { ags } => {
                    let mut last = None;
                    for (length, offset) in [(2, 0), (3, 1000), (5, 100000)] {
                        if let Some(code) = ags.get(..length).and_then(|s| s.parse::<i64>().ok()) {
                            let id = -(offset + code);
                            if graph.parents.contains_key(&id) {
                                s.path(&graph, id);
                                s.expand(&graph, id);
                                last = Some(id);
                            }
                        }
                    }
                    if let Some(id) = last {
                        s.target_node(id, 1.3);
                    }
                }
                Event::Zoom { factor } => s.zoom(factor),
                Event::Relations => s.all_relations = !s.all_relations,
                Event::Reset => s.target = Some(overview(s.width)),
                Event::Collapse => {
                    s.open = IndexSet::from([ROOT]);
                    s.settling = 24;
                    s.target = Some(overview(s.width));
                }
                Event::Down { id, point } => {
                    s.target = None;
                    s.pointers.insert(id, point);
                    if s.pointers.len() == 1 {
                        s.moved = 0.;
                    } else if s.pointers.len() == 2 {
                        s.moved = 10.;
                        s.pinch = s.touch_distance();
                    }
                }
                Event::Move { id, point } => {
                    if let Some(old) = s.pointers.get_mut(&id) {
                        let dx = point[0] - old[0];
                        let dy = point[1] - old[1];
                        *old = point;
                        if s.pointers.len() == 1 {
                            s.moved += dx.abs() + dy.abs();
                            s.camera[0] -= dx / s.camera[2];
                            s.camera[1] -= dy / s.camera[2];
                            s.target = None;
                        } else if s.pointers.len() == 2 {
                            let dist = s.touch_distance();
                            let former = s.pinch;
                            if former > 0. {
                                s.zoom(dist / former);
                            }
                            s.pinch = dist;
                        }
                    } else if s.pointers.is_empty() {
                        s.hover = s.at(&graph, point);
                    }
                }
                Event::Leave => {
                    if s.pointers.is_empty() {
                        s.hover = None;
                    }
                }
                Event::Up { id, point } => {
                    s.pointers.shift_remove(&id);
                    if s.pointers.is_empty()
                        && s.moved < 6.
                        && let Some(id) = s.at(&graph, point)
                    {
                        inspect = s.toggle(&graph, id);
                    }
                }
                Event::Cancel { id } => {
                    s.pointers.shift_remove(&id);
                    s.moved = 10.;
                }
                Event::Double { point } => {
                    inspect = s
                        .at(&graph, point)
                        .filter(|id| !graph.virtuals.contains(id))
                }
                Event::Frame => return Ok(s.frame(&graph)),
            }
            Ok(json!({"hover":s.hover,"inspect":inspect,"allRelations":s.all_relations}))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_coordinates_oscillation_zoom_and_cancelled_pointer() {
        index(json!({"virtuals":[0,-902,-901],"branches":[[0,[-902,-901],[-902,-901]],[-902,[9],[9]]]})).unwrap();
        event(json!({"type":"start","width":800,"height":560})).unwrap();
        let mut frame = Value::Null;
        for _ in 0..34 {
            frame = event(json!({"type":"frame"})).unwrap();
        }
        assert_eq!(frame["camera"], json!([0., 0., 1.05]));
        assert_eq!(frame["pending"], false);
        assert_eq!(
            frame["nodes"],
            json!([[0, 0., 0.], [-902, 190., 0.], [-901, -190., 0.]])
        );
        event(json!({"type":"down","id":1,"point":[599.5,280]})).unwrap();
        event(json!({"type":"cancel","id":1})).unwrap();
        assert_eq!(event(json!({"type":"frame"})).unwrap()["open"], json!([0]));
        event(json!({"type":"pick_authority","id":9})).unwrap();
        assert_eq!(event(json!({"type":"frame"})).unwrap()["focus"], json!([9]));
        event(json!({"type":"zoom","factor":100})).unwrap();
        assert_eq!(event(json!({"type":"frame"})).unwrap()["camera"][2], 5.);
    }
}
