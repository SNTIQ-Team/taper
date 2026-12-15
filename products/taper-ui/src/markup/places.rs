use super::*;
impl Ui {
    pub(super) fn content(&self, v: &Value) -> String {
        let start = v["start"] == true;
        let mut html = String::new();
        if !start && val(v, "query").trim().chars().count() >= 2 {
            write!(html, r#"<div class="max-w-3xl">{}</div>"#, self.hits(v)).unwrap();
        }
        if start {
            write!(html,r#"<div class="max-w-3xl">{}<button type="button" data-taper-action="germany" data-value="true" class="group flex w-full items-baseline justify-between gap-4 border-t border-b border-t-[var(--c-text-main)] border-b-[var(--panel-border)] pt-3.5 pb-4 text-left text-main [.high-contrast_&amp;]:px-2"><span class="min-w-0"><span class="block text-[1.1875rem] font-medium leading-tight tracking-[-0.016em] group-hover:text-[var(--c-link)]">{}</span><span class="mt-1 block text-[0.9375rem] leading-snug text-muted">{}</span></span>{}</button></div>"#,self.hits(v),self.t("germanyBtn"),self.t("germanyDoor"),icon("ArrowRight","h-5 w-5 shrink-0 translate-y-0.5 group-hover:text-[var(--c-link)]")).unwrap();
        } else if v["place"].is_object() {
            let m = &v["place"];
            let plz = field(m, "plz");
            write!(html,r#"<div><div class="min-w-0"><h2 lang="de" translate="no" tabindex="-1" data-taper-place-heading="" class="break-words {} {TITLE}">"#,self.heading_class).unwrap();
            if !plz.is_empty() {
                write!(
                    html,
                    r#"<span class="tabular-nums text-muted">{plz} </span>"#
                )
                .unwrap()
            }
            write!(html,r#"{}</h2><p lang="de" translate="no" class="mt-2 text-[0.9375rem] text-muted">{}</p></div>{}"#,field(m,"name"),region(m),self.buttons("tab","tab",&["authorities","courts","graph"],val(v,"tab"),"mt-4 mb-6 flex gap-6 border-b border-[var(--panel-border)]")).unwrap();
            match val(v, "tab") {
                "courts" => html.push_str(&self.courts(v)),
                "graph" => {
                    write!(
                        html,
                        r#"<div>{}<div data-taper-graph="local"></div></div>"#,
                        self.buttons(
                            "local",
                            "view",
                            &["local", "full"],
                            if v["localView"] == true {
                                "local"
                            } else {
                                "full"
                            },
                            "mb-3 flex flex-wrap gap-2"
                        )
                    )
                    .unwrap();
                }
                _ => html.push_str(&self.offices(v)),
            }
            html.push_str("</div>");
        } else {
            let mode = val(v, "germanyMode");
            write!(html,r#"<div><div class="flex flex-wrap items-end justify-between gap-x-6 gap-y-3"><h2 class="min-w-0 {TITLE}">{}</h2><button type="button" data-taper-action="germany" data-value="false" class="sntiq-btn">{} {}</button></div>{}<div data-taper-graph="{}"></div></div>"#,self.t("germanyTitle"),icon("ArrowLeft","h-4 w-4"),self.t("back"),self.buttons("germany_mode","mode",&["graph","tree"],mode,"mt-4 mb-5 flex gap-6 border-b border-[var(--panel-border)]"),esc(mode)).unwrap();
        }
        html
    }
    fn hits(&self, v: &Value) -> String {
        let start = v["start"] == true;
        let mut out = if start {
            r#"<div class="min-h-11" aria-live="polite">"#
        } else {
            r#"<div aria-live="polite">"#
        }
        .to_owned();
        let matches = list(v, "matches");
        if matches.is_empty() {
            match val(v, "searchState") {
                "pending" => write!(
                    out,
                    r#"<p class="{STATUS}">{}{}</p>"#,
                    icon("Loader2", "h-4 w-4 animate-spin"),
                    self.t("searching")
                )
                .unwrap(),
                "done" => write!(
                    out,
                    r#"<p class="{STATUS}">{}</p>"#,
                    self.fill("noPlaces", &[("q", val(v, "query").trim())])
                )
                .unwrap(),
                "error" => out.push_str(&self.notice("warn", &self.t("searchError"), false)),
                _ => {}
            }
        } else {
            write!(
                out,
                r#"<div class="{}"><p class="sntiq-kicker pb-2">{}</p><ul class="sntiq-rule">"#,
                if start { "pb-8" } else { "pb-6" },
                self.t("matchesTitle")
            )
            .unwrap();
            for (i, m) in matches.iter().enumerate() {
                write!(out,r#"<li class="sntiq-row"><button type="button" data-taper-match="" data-taper-action="choose" data-value="{i}" class="{ROW} !items-center"><span class="min-w-0 flex-1"><span lang="de" translate="no" class="block break-words text-lg font-medium leading-snug text-main group-hover:text-[var(--c-link)]">"#).unwrap();
                if !val(m, "plz").is_empty() {
                    write!(
                        out,
                        r#"<span class="{}">{} </span>"#,
                        self.data_class,
                        field(m, "plz")
                    )
                    .unwrap()
                }
                write!(out,r#"{}</span><span lang="de" translate="no" class="mt-0.5 block text-sm text-muted">{}</span></span>{}</button></li>"#,field(m,"name"),region(m),icon("ChevronRight","h-4 w-4 shrink-0 text-muted")).unwrap();
            }
            out.push_str("</ul></div>");
        }
        out.push_str("</div>");
        out
    }
    fn offices(&self, v: &Value) -> String {
        let mut out = r#"<div class="-mt-3 min-h-40">"#.to_owned();
        let summary = &v["summary"];
        let sections = list(summary, "sections");
        if v["loadingAuth"] == true && v["resolutions"].as_object().is_some_and(|m| m.is_empty()) {
            out.push_str(&self.loading(""));
        };
        for section in sections {
            out.push_str(r#"<section class="sntiq-row grid grid-cols-1 gap-x-8 py-4 md:grid-cols-[minmax(0,4fr)_minmax(0,8fr)]"><h3 class="text-[0.9375rem] font-semibold leading-snug text-main md:pt-3">"#);
            let kinds = list(section, "kinds");
            for k in kinds.iter().filter_map(Value::as_str) {
                write!(out, r#"<span class="block">{}</span>"#, self.kind(k)).unwrap()
            }
            out.push_str(r#"</h3><div class="min-w-0">"#);
            let offices = list(section, "offices");
            if offices.len() > 1 {
                out.push_str(&self.notice(
                    "warn",
                    &self.fill(
                        "multipleCandidates",
                        &[
                            ("n", &offices.len().to_string()),
                            ("kind", german(val(section, "key"))),
                        ],
                    ),
                    false,
                ))
            }
            out.push_str(r#"<div class="divide-y divide-[var(--panel-border)]">"#);
            for a in offices {
                out.push_str(&self.card(a, None))
            }
            out.push_str("</div>");
            for k in kinds.iter().filter_map(Value::as_str) {
                let r = &v["resolutions"][k];
                let sup = list(r, "supervisory");
                let caveats = list(r, "caveats");
                if sup.is_empty() && caveats.is_empty() {
                    continue;
                }
                out.push_str("<div>");
                if kinds.len() > 1 {
                    write!(out, r#"<p class="mt-3 font-semibold">{}</p>"#, self.kind(k)).unwrap()
                }
                if !sup.is_empty() {
                    write!(
                        out,
                        r#"<div class="pt-1"><p class="sntiq-kicker">{}</p>"#,
                        self.t("supervisedBy")
                    )
                    .unwrap();
                    for a in sup {
                        write!(out,r#"<button type="button" data-taper-action="inspect" data-value="{}" class="sntiq-link flex min-h-10 items-center text-left text-[0.9375rem] [.high-contrast_&amp;]:px-2"><span class="min-w-0 break-words">{}</span></button>"#,id(a),field(a,"name")).unwrap()
                    }
                    out.push_str("</div>");
                }
                for c in caveats {
                    out.push_str(&self.notice(val(c, "severity"), &field(c, "text_de"), true))
                }
                out.push_str("</div>")
            }
            out.push_str("</div></section>");
        }
        if sections.is_empty() && v["loadingAuth"] != true {
            if summary["allFailed"] == true {
                out.push_str(&self.notice("warn", &self.t("authError"), false))
            } else {
                write!(
                    out,
                    r#"<p class="{STATUS}">{}</p>"#,
                    self.t("noAuthorities")
                )
                .unwrap()
            }
        }
        out.push_str("</div>");
        out
    }
}
fn region(v: &Value) -> String {
    let k = val(v, "kreis");
    esc(&joined(
        &[if k == val(v, "name") { "" } else { k }, val(v, "land")],
        ", ",
    ))
}
