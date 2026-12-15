//! Controls and source descriptions for the institutional map. Canvas strokes
//! are drawn by the browser at its current device pixel ratio.
use super::{Ui, copy, esc, field, icon, id, list, val};
use serde_json::{Value, json};
use std::fmt::Write;
const SHELL: &str = include_str!("../../assets/canvas-template.html");
const ROW: &str = "flex w-full min-h-11 items-center justify-between gap-3 px-3.5 py-2 text-left text-sm text-main hover:bg-[var(--c-text-main)]/[0.06]";
const ACTIVE: &str = "border-[var(--c-text-main)] forced-colors:outline forced-colors:outline-2 forced-colors:-outline-offset-2 forced-colors:outline-[Highlight] [.high-contrast_&]:underline [.high-contrast_&]:decoration-2 [.high-contrast_&]:underline-offset-4";

fn controls(ui: &Ui) -> String {
    let mut output = String::with_capacity(SHELL.len());
    let mut rest = SHELL.trim();
    while let Some((prefix, next)) = rest.split_once("{{") {
        let (key, tail) = next.split_once("}}").expect("closed template label");
        output.push_str(prefix);
        output.push_str(&ui.t(key));
        rest = tail;
    }
    output.push_str(rest);
    output
}
pub fn render(v: &Value) -> Value {
    let ui = Ui {
        copy: copy(val(v, "lang")),
        heading_class: String::new(),
        data_class: String::new(),
    };
    if v["shell"] == true {
        return json!(controls(&ui));
    }
    let places = list(v, "places");
    let authorities = list(v, "authorities");
    let mut matches = String::new();
    if !(places.is_empty() && authorities.is_empty()) {
        matches.push_str(r#"<div class="sntiq-float absolute z-20 mt-1 w-full overflow-hidden">"#);
        for (index, p) in places.iter().enumerate() {
            write!(matches,r#"<button type="button" data-map-place="{index}" class="{ROW}"><span class="min-w-0 break-words"><span class="font-semibold">{}</span><span class="text-muted"> (<!-- -->{}<!-- -->)</span></span><span class="sntiq-kicker shrink-0">{}</span></button>"#,field(p,"name"),field(p,"land"),ui.t("searchPlace")).unwrap();
        }
        for n in authorities {
            let title = val(n, "name");
            let text = if title.encode_utf16().count() > 56 {
                let mut truncated =
                    String::from_utf16_lossy(&title.encode_utf16().take(55).collect::<Vec<_>>());
                truncated.push('…');
                truncated
            } else {
                title.into()
            };
            write!(matches,r#"<button type="button" data-map-authority="{}" class="{ROW}"><span class="min-w-0 break-words">{}</span><span class="sntiq-kicker max-w-[42%] shrink-0 text-right">{}</span></button>"#,id(n),esc(&text),ui.label(&format!("kind.{}",val(n,"kind")),val(ui.copy,"searchAuthority"))).unwrap();
        }
        matches.push_str("</div>");
    }
    let hover = &v["hover"];
    let tip = if hover.is_object() {
        format!(
            r#"<div class="sntiq-float absolute left-3 bottom-3 max-w-[min(70%,30rem)] px-3 py-2 pointer-events-none"><p class="text-sm font-semibold text-main truncate">{}</p><p class="sntiq-kicker">{}</p></div>"#,
            field(hover, "name"),
            ui.label(&format!("kind.{}", val(hover, "kind")), val(hover, "kind"))
        )
    } else {
        String::new()
    };
    let message = match val(v, "status") {
        "loading" => format!(
            r#"<span class="inline-flex items-center gap-2">{}{}</span>"#,
            icon("Loader2", "w-4 h-4 animate-spin"),
            ui.t("germanyLoading")
        ),
        "error" => format!(
            r#"<span>{}</span><button type="button" class="sntiq-btn" data-map-action="retry">{}</button>"#,
            ui.t("graphError"),
            ui.t("retry")
        ),
        _ => String::new(),
    };
    let notice = if message.is_empty() {
        message
    } else {
        format!(
            r#"<div role="status" class="absolute inset-0 flex flex-col items-center justify-center gap-3 px-6 text-center text-sm text-main">{message}</div>"#
        )
    };
    let thread = if v["thread"] == true {
        format!(
            r#"<li data-map-thread="" class="inline-flex items-center gap-2">{}{}</li>"#,
            include_str!("../../assets/court-thread.svg").trim(),
            ui.t("legend.courtThread")
        )
    } else {
        String::new()
    };
    let all = v["allRelations"] == true;
    json!({"results":matches,"hover":tip,"notice":notice,"thread":thread,
        "relations": ui.copy[if all {"relations.all"} else {"relations.context"}],
        "relationsClass": format!("sntiq-btn text-sm {}",if all {ACTIVE} else {"text-muted hover:text-main"})})
}
