pub(crate) mod canvas;
mod courts;
mod drawer;
pub(crate) mod hierarchy;
mod places;
use serde_json::{Value, json};
use std::{fmt::Write, sync::LazyLock};

static COPY: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../assets/i18n.json")).unwrap());
static ICONS: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../assets/icons.json")).unwrap());
pub fn copy(lang: &str) -> &'static Value {
    &COPY
        .get(if lang == "uk" { "ua" } else { lang })
        .unwrap_or(&COPY["en"])["taper"]
}
const ROW: &str = "group flex w-full items-start gap-3 py-3 text-left [.high-contrast_&]:px-2";
const STATUS: &str = "flex items-center gap-2 py-3 text-sm text-main";
const TITLE: &str =
    "text-[clamp(2rem,3.6vw,3rem)] font-light leading-[1.05] tracking-[-0.024em] text-main";
const TAB: &str = "relative -mb-px forced-colors:mb-0 inline-flex min-h-11 items-center border-b-2 text-[0.9375rem] leading-tight transition-colors [.high-contrast_&]:px-2";
const TAB_ON: &str = "border-[var(--c-text-main)] font-semibold text-main forced-colors:border-[Highlight] forced-colors:outline forced-colors:outline-2 forced-colors:-outline-offset-2 forced-colors:outline-[Highlight] [.high-contrast_&]:underline [.high-contrast_&]:decoration-2 [.high-contrast_&]:underline-offset-4";
const TAB_OFF: &str = "border-transparent font-medium text-muted hover:text-[var(--c-link)] forced-colors:border-[Canvas]";
const SEG: &str = "inline-flex min-h-10 items-center rounded-lg border px-3 text-sm font-semibold transition-colors";
const SEG_ON: &str = "border-[var(--c-text-main)] text-main forced-colors:outline forced-colors:outline-2 forced-colors:-outline-offset-2 forced-colors:outline-[Highlight] [.high-contrast_&]:underline [.high-contrast_&]:decoration-2 [.high-contrast_&]:underline-offset-4";
const SEG_OFF: &str = "border-[var(--panel-border)] text-muted hover:text-main";
fn val<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn field(v: &Value, k: &str) -> String {
    esc(val(v, k))
}
fn icon(name: &str, classes: &str) -> String {
    ICONS[name]
        .as_str()
        .expect("known Lucide icon")
        .replace("ICON_STYLE", classes)
}
fn joined(parts: &[&str], sep: &str) -> String {
    parts
        .iter()
        .copied()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(sep)
}
fn german(s: &str) -> &str {
    match s {
        "auslaenderbehoerde" => "Ausländerbehörde",
        "sozialamt" => "Sozialamt",
        "asylblg_behoerde" => "AsylbLG",
        "jobcenter" => "Jobcenter",
        "jugendamt" => "Jugendamt",
        "wohngeldstelle" => "Wohngeldstelle",
        "standesamt" => "Standesamt",
        _ => s,
    }
}
fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap_or(0)
}
struct Ui {
    copy: &'static Value,
    heading_class: String,
    data_class: String,
}
impl Ui {
    fn label(&self, key: &str, fallback: &str) -> String {
        esc(self.copy[key].as_str().unwrap_or(fallback))
    }
    fn t(&self, key: &str) -> String {
        self.label(key, key)
    }
    fn kind(&self, k: &str) -> String {
        self.label(&format!("kind.{k}"), german(k))
    }
    fn fill(&self, key: &str, args: &[(&str, &str)]) -> String {
        let template = self.copy[key].as_str().unwrap_or(key);
        let mut remainder = template;
        let mut out = String::with_capacity(template.len());
        while let Some((prefix, after_open)) = remainder.split_once("{{") {
            let Some((key, tail)) = after_open.split_once("}}") else {
                break;
            };
            out.push_str(prefix);
            if let Some((_, value)) = args.iter().find(|(name, _)| *name == key) {
                out.push_str(value);
            } else {
                out.push_str("{{");
                out.push_str(key);
                out.push_str("}}");
            }
            remainder = tail;
        }
        out.push_str(remainder);
        esc(&out)
    }
    fn notice(&self, severity: &str, text: &str, german: bool) -> String {
        let (name, tone) = match severity {
            "block" => ("OctagonAlert", "text-[var(--c-bad)]"),
            "warn" => ("AlertTriangle", "text-[var(--c-warn)]"),
            _ => ("Info", "text-muted"),
        };
        format!(
            r#"<p class="flex items-start gap-2 py-2 text-sm leading-relaxed text-main">{}<span {}class="min-w-0 break-words">{text}</span></p>"#,
            icon(name, &format!("mt-0.5 h-4 w-4 shrink-0 {tone}")),
            if german { r#"lang="de" "# } else { "" }
        )
    }
    fn loading(&self, extra: &str) -> String {
        format!(
            r#"<div role="status" class="{STATUS} {extra}">{}{}</div>"#,
            icon("Loader2", "h-4 w-4 animate-spin"),
            self.t("loading")
        )
    }
    fn buttons(
        &self,
        action: &str,
        ns: &str,
        options: &[&str],
        current: &str,
        classes: &str,
    ) -> String {
        let seg = action == "local";
        let mut out = format!(
            r#"<div role="group" aria-label="{}" class="{classes}">"#,
            self.t("viewSwitch")
        );
        for k in options {
            let sel = *k == current;
            let cls = match (seg, sel) {
                (true, true) => SEG_ON,
                (true, false) => SEG_OFF,
                (false, true) => TAB_ON,
                _ => TAB_OFF,
            };
            write!(out,r#"<button type="button" data-taper-action="{action}" data-value="{k}" aria-pressed="{sel}" class="{} {cls}">{}</button>"#,if seg{SEG}else{TAB},self.t(&format!("{ns}.{k}"))).unwrap();
        }
        out.push_str("</div>");
        out
    }
    fn card(&self, v: &Value, badge: Option<&str>) -> String {
        let address = joined(
            &[
                val(v, "street"),
                &joined(&[val(v, "plz"), val(v, "city")], " "),
            ],
            " · ",
        );
        let mut out = format!(
            r#"<button type="button" class="{ROW}" data-taper-action="inspect" data-value="{}"><span class="min-w-0 flex-1">"#,
            id(v)
        );
        if let Some(b) = badge {
            write!(out, r#"<span class="sntiq-kicker mb-0.5 block">{b}</span>"#).unwrap()
        }
        write!(out,r#"<span class="block break-words text-base font-semibold leading-snug text-main group-hover:text-[var(--c-link)]">{}</span><span class="mt-1 block text-sm leading-snug text-muted">{}</span>"#,field(v,"name"),esc(&address)).unwrap();
        if !val(v, "fax").is_empty() || !val(v, "email").is_empty() {
            let fax = if val(v, "fax").is_empty() {
                String::new()
            } else {
                format!("{} {}", self.t("contact.fax"), field(v, "fax"))
            };
            write!(out,r#"<span class="mt-0.5 block break-words text-sm leading-snug text-muted">{}</span>"#,joined(&[&fax,&field(v,"email")]," · ")).unwrap();
        }
        write!(
            out,
            "</span>{}</button>",
            icon("ChevronRight", "mt-1 h-4 w-4 shrink-0 text-muted")
        )
        .unwrap();
        out
    }
}
pub fn render(input: &Value) -> Result<Value, String> {
    let view = input
        .get("view")
        .filter(|v| v.is_object())
        .ok_or("Expected workspace view")?;
    let classes = &input["classes"];
    let ui = Ui {
        copy: copy(val(input, "lang")),
        heading_class: field(classes, "heading"),
        data_class: field(classes, "data"),
    };
    let content = ui.content(view);
    Ok(json!({"content":content,"drawer":ui.drawer(view)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_text_keeps_template_delimiters_and_escapes_html() {
        let ui = Ui {
            copy: copy("en"),
            heading_class: String::new(),
            data_class: String::new(),
        };
        assert_eq!(
            ui.fill(
                "provenance",
                &[("source", "{{date}} & <Registry>"), ("date", "2026-11-26")]
            ),
            "Source: {{date}} &amp; &lt;Registry&gt; · as of 2026-11-26 · Taper"
        );
        let result = render(&json!({
            "lang": "en",
            "view": {"start": true, "matches": [{"name":"TAPER_DATA <City>", "plz":"12345"}]},
            "classes": {"data":"tabular-nums"}
        }))
        .unwrap();
        let html = result["content"].as_str().unwrap();
        assert!(html.contains("TAPER_DATA &lt;City&gt;"));
        assert!(html.contains(r#"class="tabular-nums">12345"#));
    }
}
