mod constellation;
mod graph;
pub mod markup;
mod scene;
mod view;
mod workspace;
use serde_json::Value;

pub fn dispatch(operation: &str, input: Value) -> Result<Value, String> {
    match operation {
        "canvas_markup" => Ok(markup::canvas::render(&input)),
        "scene_index" => scene::index(input),
        "scene" => scene::event(input),
        "branch_layout" => constellation::branch(input),
        "authority_index" => constellation::index(input),
        "authority_search" => constellation::search(&input),
        "markup" => markup::render(&input),
        "workspace_init" => workspace::initial(),
        "workspace_event" => workspace::event(input),
        "graph" => graph::build(input),
        "places" => view::places(&input),
        "search" => view::search(&input),
        "authorities" => view::authorities(&input),
        "courts" => view::courts(&input),
        "tree_index" => markup::hierarchy::index(input),
        "tree_status" => Ok(markup::hierarchy::status(&input)),
        "tree_event" => markup::hierarchy::event(input),
        "tree_key" => view::tree_key(&input),
        _ => Err(format!("Unknown Taper operation {operation}")),
    }
}
