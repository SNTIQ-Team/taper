//! Product navigation is a pure transition. Requests carry a monotonically
//! increasing ID so a previous postcode, place or inspector can never replace
//! the latest selection, even when transport cancellation arrives too late.
use crate::view;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

const KINDS: [&str; 7] = [
    "auslaenderbehoerde",
    "sozialamt",
    "asylblg_behoerde",
    "jobcenter",
    "jugendamt",
    "wohngeldstelle",
    "standesamt",
];
static CONTACTS: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../assets/contacts.json")).unwrap());
fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}
fn rows(value: &Value, key: &str) -> Vec<Value> {
    value[key].as_array().cloned().unwrap_or_default()
}
fn postcode(code: &str) -> bool {
    code.len() == 5 && code.bytes().all(|b| b.is_ascii_digit())
}
fn encode(part: &str) -> String {
    percent_encoding::utf8_percent_encode(part, percent_encoding::NON_ALPHANUMERIC).to_string()
}

#[derive(Serialize, Deserialize, Clone)]
struct Pending {
    id: u64,
    #[serde(default)]
    fallback: bool,
    #[serde(default)]
    with_name: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original: Option<Value>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    seq: u64,
    pending: BTreeMap<String, Pending>,
    query: String,
    search_state: String,
    matches: Vec<Value>,
    pick: Option<usize>,
    place: Option<Value>,
    germany: bool,
    germany_mode: String,
    tab: String,
    local_view: bool,
    chain_plz: String,
    chain_ort_key: Option<String>,
    matters: Vec<Value>,
    matter: String,
    resolutions: Map<String, Value>,
    chain: Vec<Value>,
    chain_ready: bool,
    chain_caveats: Vec<Value>,
    missing_court_place: bool,
    chain_error: bool,
    chain_ort_options: Option<Vec<Value>>,
    extra_focus: Vec<i64>,
    court_ids: Vec<i64>,
    stack: Vec<Value>,
    drawer_open: bool,
}
impl State {
    fn initial() -> Self {
        Self {
            search_state: "idle".into(),
            germany_mode: "graph".into(),
            tab: "authorities".into(),
            matter: "verwaltung".into(),
            local_view: true,
            ..Default::default()
        }
    }
}
#[derive(Deserialize)]
pub struct Reply {
    slot: String,
    id: u64,
    status: u16,
    body: Value,
}
#[derive(Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
enum Event {
    Query(String),
    Submit,
    Choose(Value),
    Germany(bool),
    GermanyMode(String),
    Tab(String),
    Local(bool),
    Postcode(String),
    Matter(String),
    Locality(String),
    Inspect(i64),
    Back,
    Close,
    ShowInGraph(i64),
    Reply(Reply),
}
struct App {
    state: State,
    effects: Vec<Value>,
}
impl App {
    fn cancel(&mut self, slot: &str) {
        if self.state.pending.remove(slot).is_some() {
            self.effects.push(json!({"cancel":slot}));
        }
    }
    fn request(&mut self, slot: String, url: String, delay: u32, fallback: bool, with_name: bool) {
        self.cancel(&slot);
        self.state.seq += 1;
        let id = self.state.seq;
        self.state.pending.insert(
            slot.clone(),
            Pending {
                id,
                fallback,
                with_name,
                original: None,
            },
        );
        self.effects
            .push(json!({"request":slot,"id":id,"url":url,"delay":delay}));
    }
    fn query(&mut self, query: String) {
        self.cancel("places");
        self.state.matches.clear();
        self.state.pick = None;
        self.state.query = query;
        let q = self.state.query.trim();
        if q.chars().count() < 2 {
            self.state.search_state = "idle".into();
            return;
        }
        self.state.search_state = "pending".into();
        self.request(
            "places".into(),
            format!("/places?q={}&limit=10", encode(q)),
            250,
            false,
            false,
        );
    }
    fn choose(&mut self, place: Value) {
        // Only a location in the current, postcode-normalised result is selectable.
        if !self.state.matches.contains(&place) {
            return;
        }
        let ags = encode(text(&place, "ags"));
        self.state.chain_plz = text(&place, "plz").to_owned();
        self.state.chain_ort_key = None;
        self.state.place = Some(place);
        self.state.germany = false;
        self.query(String::new());
        self.state.resolutions.clear();
        self.state.matters.clear();
        for kind in KINDS {
            self.request(
                format!("office/{kind}"),
                format!("/resolve/authority?ags={ags}&kind={kind}"),
                0,
                false,
                false,
            );
        }
        self.request("matters".into(), "/matters".into(), 0, false, false);
        self.update_courts(true);
        self.effects.push(json!({"focus":"place"}));
    }
    fn court_url(&self, slot: &str, by_postcode: bool) -> (String, bool) {
        let matter = if slot == "focusCourt" {
            "verwaltung"
        } else {
            &self.state.matter
        };
        let mut url = format!(
            "/resolve/court?plz={}&matter={}",
            self.state.chain_plz,
            encode(matter)
        );
        if by_postcode {
            return (url, false);
        }
        if let Some(key) = &self.state.chain_ort_key {
            url.push_str("&ortk=");
            url.push_str(&encode(key));
            return (url, false);
        }
        if let Some(place) = &self.state.place {
            let name = text(place, "name");
            if !name.is_empty() {
                url.push_str("&ort=");
                url.push_str(&encode(name));
                return (url, true);
            }
        }
        (url, false)
    }
    fn request_court(&mut self, slot: &str, by_postcode: bool) {
        let (url, with_name) = self.court_url(slot, by_postcode);
        self.request(slot.into(), url, 0, by_postcode, with_name);
    }
    fn update_courts(&mut self, focus: bool) {
        self.cancel("court");
        self.state.chain.clear();
        self.state.chain_ready = false;
        self.state.chain_error = false;
        self.state.chain_caveats.clear();
        self.state.missing_court_place = false;
        self.state.chain_ort_options = None;
        if focus {
            self.cancel("focusCourt");
            self.state.court_ids.clear();
        }
        if self.state.place.is_some() && postcode(&self.state.chain_plz) {
            if focus {
                self.request_court("focusCourt", false)
            }
            if self.state.tab == "courts" {
                self.request_court("court", false)
            }
        }
    }
    fn close(&mut self) {
        self.cancel("drawer");
        self.state.drawer_open = false;
        self.state.stack.clear()
    }
    fn event(&mut self, event: Event) {
        match event {
            Event::Query(q) => {
                if self.state.query != q {
                    self.query(q)
                }
            }
            Event::Submit => {
                if let Some(m) = self
                    .state
                    .pick
                    .and_then(|i| self.state.matches.get(i))
                    .cloned()
                {
                    self.choose(m)
                } else if !self.state.matches.is_empty() {
                    self.effects.push(json!({"focus":"matches"}))
                }
            }
            Event::Choose(m) => self.choose(m),
            Event::Germany(value) => {
                self.state.germany = value;
                if !value {
                    self.effects.push(json!({"focus":"search"}))
                }
            }
            Event::GermanyMode(mode) => {
                if matches!(mode.as_str(), "graph" | "tree") {
                    self.state.germany_mode = mode
                }
            }
            Event::Tab(tab) => {
                if matches!(tab.as_str(), "graph" | "courts" | "authorities")
                    && self.state.tab != tab
                {
                    self.state.tab = tab;
                    self.update_courts(false);
                }
            }
            Event::Local(v) => self.state.local_view = v,
            Event::Postcode(raw) => {
                let code = raw
                    .chars()
                    .filter(char::is_ascii_digit)
                    .take(5)
                    .collect::<String>();
                if self.state.chain_plz != code {
                    self.state.chain_plz = code;
                    self.state.chain_ort_key = None;
                    self.update_courts(true);
                }
            }
            Event::Matter(m) => {
                if self.state.matter != m {
                    self.state.matter = m;
                    self.update_courts(false)
                }
            }
            Event::Locality(key) => {
                if self
                    .state
                    .chain_ort_options
                    .as_ref()
                    .is_some_and(|items| items.iter().any(|row| row["ortk"] == key))
                {
                    self.state.chain_ort_key = Some(key);
                    self.update_courts(true);
                }
            }
            Event::Inspect(id) => {
                if id > 0 {
                    self.state.drawer_open = true;
                    self.request(
                        "drawer".into(),
                        format!("/authorities/{id}"),
                        0,
                        false,
                        false,
                    );
                }
            }
            Event::Back => {
                self.cancel("drawer");
                self.state.stack.pop();
            }
            Event::Close => self.close(),
            Event::ShowInGraph(id) => {
                if !self.state.extra_focus.contains(&id) {
                    self.state.extra_focus.push(id);
                }
                self.close();
                if self.state.place.is_some() {
                    self.state.tab = "graph".into();
                    self.update_courts(false)
                } else {
                    self.state.germany = true
                }
            }
            Event::Reply(reply) => self.reply(reply),
        }
    }
    fn reply(&mut self, r: Reply) {
        let Some(pending) = self.state.pending.get(&r.slot) else {
            return;
        };
        if pending.id != r.id {
            return;
        }
        let pending = self.state.pending.remove(&r.slot).unwrap();
        let ok = (200..300).contains(&r.status);
        if let Some(kind) = r.slot.strip_prefix("office/") {
            self.state
                .resolutions
                .insert(kind.into(), if ok { r.body } else { Value::Null });
            return;
        }
        match r.slot.as_str() {
            "places" => {
                let q = self.state.query.trim();
                let result = view::places(&json!({"query":q,"matches":r.body["matches"]}));
                if let Ok(places) = result
                    && ok
                {
                    let ordered =
                        view::search(&json!({"query":q,"responseQuery":q,"matches":places}))
                            .unwrap();
                    self.state.matches = ordered["order"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|i| places.get(i.as_u64()? as usize).cloned())
                        .collect();
                    self.state.pick = ordered["pick"].as_u64().map(|_| 0);
                    self.state.search_state = "done".into();
                } else {
                    self.state.search_state = "error".into()
                }
            }
            "matters" if ok => {
                self.state.matters = r
                    .body
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|row| {
                        row["core"].as_i64().is_some_and(|v| v != 0) || row["core"] == true
                    })
                    .cloned()
                    .collect()
            }
            "drawer" => {
                if ok && r.body["id"].is_i64() && r.body["related"].is_array() {
                    self.state.stack.push(detail(r.body));
                } else if self.state.stack.is_empty() {
                    self.state.drawer_open = false
                }
            }
            "court" | "focusCourt" => self.court_reply(&r.slot, pending, r.status, r.body),
            _ => {}
        }
    }
    fn court_reply(&mut self, slot: &str, p: Pending, status: u16, mut body: Value) {
        let missing = body["status"] == "not_found_in_searched_scope";
        if !((200..300).contains(&status) || status == 404 && missing) {
            if slot == "court" {
                self.state.chain_error = true
            }
            return;
        }
        if !p.fallback && p.with_name && missing && body["place"].is_null() {
            self.request_court(slot, true);
            self.state.pending.get_mut(slot).unwrap().original = Some(body);
            return;
        }
        if p.fallback {
            let options = if body["place"].is_object() {
                vec![body["place"].clone()]
            } else {
                rows(&body, "options")
            };
            body = if options.is_empty() {
                let mut result = p.original.unwrap_or_else(|| json!({}));
                result["missingPlace"] = json!(true);
                result
            } else {
                json!({"needs_ort":true,"options":options})
            };
        }
        let chain = rows(&body, "chain");
        if slot == "focusCourt" {
            let roles = view::courts(&json!({"chain":chain})).unwrap();
            self.state.court_ids = roles["first"].as_i64().into_iter().collect();
            return;
        }
        self.state.chain_caveats = rows(&body, "caveats");
        self.state.missing_court_place = body["missingPlace"] == true;
        if body["needs_ort"] == true && body["options"].is_array() {
            self.state.chain_ort_options = Some(rows(&body, "options"))
        } else {
            self.state.chain = chain;
            self.state.chain_ready = true
        }
    }
    fn output(self) -> Result<Value, String> {
        let s = &self.state;
        let mut view = serde_json::to_value(s).map_err(|e| e.to_string())?;
        let roles = view::courts(&json!({"chain":s.chain}))?;
        for key in ["courts", "prosecution"] {
            let records: Vec<_> = roles[key]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|i| s.chain.get(i.as_u64()? as usize))
                .collect();
            view[key] = json!(records);
        }
        view["summary"] = view::authorities(&json!({"kinds":KINDS,"resolutions":s.resolutions}))?;
        view["loadingChain"] = json!(s.pending.contains_key("court"));
        view["drawerLoading"] = json!(s.pending.contains_key("drawer"));
        view["loadingAuth"] = json!(s.pending.keys().any(|key| key.starts_with("office/")));
        view["start"] = json!(s.place.is_none() && !s.germany);
        view["plzValid"] = json!(postcode(&s.chain_plz));
        let mut focus = rows(&view["summary"], "focus");
        let mut threads = Vec::new();
        if let Some(court) = s.court_ids.first() {
            for office in focus.iter().take(3) {
                threads.push(json!([office, court]))
            }
        }
        focus.extend(s.extra_focus.iter().chain(&s.court_ids).map(|id| json!(id)));
        view["graphFocus"] = json!(focus);
        view["graphLinks"] = json!(threads);
        Ok(json!({"view":view,"effects":self.effects}))
    }
}
pub fn initial() -> Result<Value, String> {
    App {
        state: State::initial(),
        effects: vec![],
    }
    .output()
}
pub fn event(mut value: Value) -> Result<Value, String> {
    let state = serde_json::from_value(value["view"].take()).map_err(|e| e.to_string())?;
    let event = serde_json::from_value(value["event"].take()).map_err(|e| e.to_string())?;
    let mut app = App {
        state,
        effects: vec![],
    };
    app.event(event);
    app.output()
}
fn detail(mut a: Value) -> Value {
    let id = a["id"].as_i64().unwrap_or_default();
    if let Some(patch) = CONTACTS.get(id.to_string()) {
        let has_contact = ["street", "postal_address", "phone", "fax", "email"]
            .iter()
            .any(|k| !text(&a, k).is_empty());
        for field in [
            "street",
            "plz",
            "city",
            "postal_address",
            "phone",
            "fax",
            "email",
            "web",
        ] {
            if !patch[field].is_null() && (!has_contact || a[field].is_null()) {
                a[field] = patch[field].clone()
            }
        }
        for field in [
            "contact_sources",
            "contact_verified_at",
            "fax_unavailable_reason",
        ] {
            if !patch[field].is_null() {
                a[field] = patch[field].clone()
            }
        }
    }
    let parent = rows(&a, "related")
        .iter()
        .any(|edge| edge["relation"] == "parent" && edge["id"] != id);
    let name = text(&a, "name");
    let lower = name.to_lowercase();
    if a["kind"] == "sonstige"
        && !parent
        && lower
            .strip_prefix("landratsamt")
            .is_some_and(|s| s.starts_with(char::is_whitespace) && !s.trim().is_empty())
        && !name.contains(" - ")
    {
        a["kind"] = json!("landratsamt")
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app() -> App {
        App {
            state: State::initial(),
            effects: vec![],
        }
    }
    fn reply(app: &mut App, key: &str, status: u16, body: Value) {
        let id = app.state.pending[key].id;
        app.reply(Reply {
            slot: key.into(),
            id,
            status,
            body,
        })
    }
    #[test]
    fn a_fallback_without_a_confirmed_court_keeps_the_first_sources_caveat() {
        let mut a = app();
        a.state.place = Some(json!({"ags":"001","name":"Gemeinde"}));
        a.state.chain_plz = "12345".into();
        a.state.tab = "courts".into();
        a.update_courts(true);
        reply(
            &mut a,
            "court",
            404,
            json!({"status":"not_found_in_searched_scope","caveats":[{"text_de":"No verified court in this release."}]}),
        );
        assert!(a.state.pending["court"].fallback);
        reply(
            &mut a,
            "court",
            404,
            json!({"status":"not_found_in_searched_scope"}),
        );
        assert!(a.state.missing_court_place);
        assert_eq!(a.state.chain_caveats.len(), 1);
    }
    #[test]
    fn renewed_places_and_drawers_drop_stale_http_even_if_abort_fails() {
        let mut a = app();
        a.query("Berl".into());
        let old = a.state.pending["places"].id;
        a.query("Berlin".into());
        a.reply(Reply {
            slot: "places".into(),
            id: old,
            status: 200,
            body: json!({"matches":[{"ags":"old"}]}),
        });
        assert!(a.state.matches.is_empty());
        assert_eq!(a.state.search_state, "pending");
        a.event(Event::Inspect(10));
        let old = a.state.pending["drawer"].id;
        a.close();
        a.event(Event::Inspect(15));
        a.reply(Reply {
            slot: "drawer".into(),
            id: old,
            status: 200,
            body: json!({"id":10,"related":[]}),
        });
        assert!(a.state.stack.is_empty());
        assert!(a.state.drawer_open);
    }
    #[test]
    fn ambiguous_locality_uses_register_key_across_matter_changes() {
        let mut a = app();
        a.state.place = Some(json!({"name":"Mehrfach"}));
        a.state.chain_plz = "12345".into();
        a.state.tab = "courts".into();
        a.update_courts(true);
        reply(
            &mut a,
            "court",
            200,
            json!({"needs_ort":true,"options":[{"ort":"A","ortk":"k1"},{"ort":"A","ortk":"k2"}]}),
        );
        a.event(Event::Locality("unknown".into()));
        assert!(a.state.chain_ort_key.is_none());
        a.event(Event::Locality("k2".into()));
        a.event(Event::Matter("zivil".into()));
        assert!(
            a.effects.last().unwrap()["url"]
                .as_str()
                .unwrap()
                .contains("ortk=k2")
        );
        a.event(Event::Postcode("12x3".into()));
        assert!(a.state.chain_ort_key.is_none());
        assert!(!a.state.pending.contains_key("court"));
    }
}
