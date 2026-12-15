use super::*;
const CONTACT_ROW: &str = "sntiq-row grid grid-cols-1 gap-x-4 sm:grid-cols-[7.5rem_minmax(0,1fr)]";
const CONTACT_TERM: &str = "pt-2.5 text-[13px] font-semibold text-muted sm:pb-2.5";
const CONTACT_VALUE: &str =
    "min-w-0 break-words pb-2.5 text-[0.9375rem] leading-snug text-main sm:pt-2.5";
const EU_RELATIONS: [&str; 8] = [
    "institutional_part",
    "political_accountability",
    "judicial_review",
    "co_legislation",
    "reporting_accountability",
    "financial_audit",
    "maladministration_review",
    "sectoral_oversight",
];

fn http(raw: &str) -> bool {
    raw.starts_with("https://") || raw.starts_with("http://")
}
fn external(url: &str, label: &str, classes: &str, size: &str) -> String {
    if !http(url) {
        return label.to_owned();
    }
    format!(
        r#"<a href="{}" target="_blank" rel="noopener noreferrer" class="{classes}">{label}{}</a>"#,
        esc(url),
        icon("ExternalLink", size)
    )
}
impl Ui {
    fn contacts(&self, a: &Value) -> String {
        let locality = joined(&[val(a, "plz"), val(a, "city")], " ");
        let fallback = joined(&[val(a, "street"), &locality], "\n");
        let address = a["postal_address"].as_str().unwrap_or(&fallback);
        let phone = val(a, "phone");
        let email = val(a, "email");
        let fax = val(a, "fax");
        let web = val(a, "web");
        let sources = list(a, "contact_sources");
        let verified = val(a, "kind").starts_with("eu_") && !sources.is_empty();
        if [address, phone, email, fax, web]
            .iter()
            .all(|s| s.is_empty())
        {
            return String::new();
        }
        let mut out = format!(
            r#"<section class="mt-6"><h4 class="pb-2 text-[0.9375rem] font-semibold text-main">{}</h4><dl class="sntiq-rule">"#,
            self.t("contact.title")
        );
        let mut row = |key: &str, body: String| {
            write!(out,r#"<div class="{CONTACT_ROW}"><dt class="{CONTACT_TERM}">{}</dt><dd class="{CONTACT_VALUE}">{body}</dd></div>"#,self.t(key)).unwrap()
        };
        if !address.is_empty() {
            row(
                "contact.address",
                format!(
                    r#"<address class="whitespace-pre-line not-italic">{}</address>"#,
                    esc(address)
                ),
            )
        }
        if !phone.is_empty() {
            row(
                "contact.phone",
                format!(
                    r#"<a class="sntiq-link" href="tel:{}">{}</a>"#,
                    phone
                        .chars()
                        .filter(|c| c.is_ascii_digit() || *c == '+')
                        .collect::<String>(),
                    esc(phone)
                ),
            )
        }
        if !email.is_empty() || verified {
            row(
                "contact.email",
                if email.is_empty() {
                    format!(
                        r#"<span class="text-muted">{}</span>"#,
                        self.t("contact.notPublished")
                    )
                } else {
                    format!(
                        r#"<a class="sntiq-link break-all" href="mailto:{0}">{0}</a>"#,
                        esc(email)
                    )
                },
            )
        }
        if !fax.is_empty() || verified {
            row(
                "contact.fax",
                if !a["fax"].is_null() {
                    esc(fax)
                } else {
                    format!(
                        r#"<span class="text-muted">{}</span>"#,
                        self.t(if a["fax_unavailable_reason"] == "not_used" {
                            "contact.faxNotUsed"
                        } else {
                            "contact.notPublished"
                        })
                    )
                },
            )
        }
        out.push_str("</dl>");
        if !web.is_empty() {
            out.push_str(&external(web,&self.t("contact.website"),"sntiq-link mt-1 inline-flex min-h-10 items-center gap-1.5 text-[0.9375rem] font-semibold","h-3.5 w-3.5"))
        }
        if !sources.is_empty() {
            write!(
                out,
                r#"<p class="mt-1 text-[13px] leading-relaxed text-muted"><span>{}</span>"#,
                self.fill(
                    "contact.verified",
                    &[("date", val(a, "contact_verified_at"))]
                )
            )
            .unwrap();
            for s in sources {
                out.push_str(r#"<span aria-hidden="true"> · </span>"#);
                out.push_str(&external(
                    val(s, "url"),
                    &field(s, "label"),
                    "sntiq-link inline-flex items-center gap-1",
                    "h-3 w-3",
                ))
            }
            out.push_str("</p>");
        }
        out.push_str("</section>");
        out
    }
    fn edges(&self, edges: &[Value], dir: &str) -> String {
        if edges.is_empty() {
            return String::new();
        }
        let mut out = format!(
            r#"<section><h5 class="sntiq-kicker pb-2">{}</h5><div class="sntiq-rule">"#,
            self.t(&format!("edges.{dir}"))
        );
        for e in edges {
            let rel = val(e, "relation");
            let matter = val(e, "matter");
            let source = val(e, "source");
            let url = val(e, "source_url");
            write!(out,r#"<div class="sntiq-row"><button type="button" data-taper-action="inspect" data-value="{}" class="{ROW}"><span class="min-w-0 flex-1"><span class="sntiq-kicker block" data-tone="accent">{}"#,id(e),self.label(&format!("rel.{rel}"),rel)).unwrap();
            if !matter.is_empty() {
                write!(out, " · {}", esc(matter)).unwrap()
            }
            write!(out,r#"</span><span class="mt-0.5 block break-words text-[0.9375rem] font-medium leading-snug text-main group-hover:text-[var(--c-link)]">{}</span>"#,field(e,"name")).unwrap();
            if !val(e, "note").is_empty() {
                write!(out,r#"<span class="mt-1.5 block text-[13px] leading-relaxed text-muted"><span class="block font-semibold">{}</span><span lang="de">{}</span></span>"#,self.t("relationNoteGerman"),field(e,"note")).unwrap()
            }
            write!(
                out,
                "</span>{}</button>",
                icon("ChevronRight", "mt-1 h-4 w-4 shrink-0 text-muted")
            )
            .unwrap();
            if !source.is_empty() || http(url) {
                out.push_str(r#"<div class="-mt-2 pb-1 text-[13px] text-muted">"#);
                if http(url) {
                    out.push_str(&external(
                        url,
                        &e["source"]
                            .as_str()
                            .map(esc)
                            .unwrap_or_else(|| self.t("relationSource")),
                        "sntiq-link inline-flex min-h-10 items-center gap-1",
                        "h-3.5 w-3.5",
                    ))
                } else {
                    write!(
                        out,
                        r#"<span class="inline-flex min-h-8 items-center">{}</span>"#,
                        esc(source)
                    )
                    .unwrap()
                }
                out.push_str("</div>");
            }
            out.push_str("</div>");
        }
        out.push_str("</div></section>");
        out
    }
    pub(super) fn drawer(&self, v: &Value) -> String {
        if v["drawerOpen"] != true {
            return String::new();
        }
        let stack = list(v, "stack");
        let latest = stack.last();
        let name = latest
            .map(|n| field(n, "name"))
            .unwrap_or_else(|| self.t("graph"));
        let button = "flex h-10 w-10 shrink-0 items-center justify-center rounded-lg text-muted hover:text-main";
        let mut out = format!(
            r#"<div data-taper-scrim="" class="fixed inset-0 z-[110] flex items-end justify-end bg-black/50 sm:items-stretch"><div role="dialog" aria-modal="true" aria-label="{name}" tabindex="-1" class="sntiq-float flex max-h-[88dvh] w-full flex-col overflow-y-auto bg-[var(--panel-bg)] overscroll-contain rounded-b-none px-5 pb-6 outline-none sm:max-h-none sm:w-[30rem] sm:max-w-[92vw] sm:rounded-none sm:border-y-0 sm:border-r-0 sm:px-6"><div class="sticky top-0 z-10 -mx-5 flex items-center gap-1 border-b border-[var(--panel-border)] bg-[var(--panel-bg)] px-3 py-2 sm:-mx-6 sm:px-4">"#
        );
        if stack.len() > 1 {
            write!(out,r#"<button type="button" data-taper-action="back" aria-label="{}" class="{button}">{}</button>"#,self.t("back"),icon("ArrowLeft","h-4 w-4")).unwrap()
        } else {
            out.push_str(r#"<span class="w-2 shrink-0"></span>"#)
        }
        let prev = stack
            .iter()
            .rev()
            .nth(1)
            .map(|n| field(n, "name"))
            .unwrap_or_else(|| self.t("graph"));
        write!(out,r#"<span class="sntiq-kicker min-w-0 flex-1 truncate">{prev}</span><button type="button" data-taper-action="close" aria-label="{}" class="{button}">{}</button></div>"#,self.t("close"),icon("X","h-4 w-4")).unwrap();
        if let Some(n) = latest.filter(|_| v["drawerLoading"] != true) {
            let incoming = list(n, "related_incoming");
            let outgoing = list(n, "related");
            let kind = val(n, "kind");
            write!(out,r#"<p class="sntiq-kicker pt-5" data-tone="accent">{}</p><h3 class="mt-1 break-words text-xl font-bold leading-tight tracking-tight text-main sm:text-2xl">{name}</h3>{}<h4 class="mt-7 pb-2 text-[0.9375rem] font-semibold text-main">{}</h4>"#,self.kind(kind),self.contacts(n),self.t("edges")).unwrap();
            if kind.starts_with("eu_")
                || outgoing
                    .iter()
                    .chain(incoming)
                    .any(|e| EU_RELATIONS.contains(&val(e, "relation")))
            {
                write!(
                    out,
                    r#"<p class="pb-4 text-[13px] leading-relaxed text-muted">{}</p>"#,
                    self.t("euRelationsCaveat")
                )
                .unwrap()
            }
            if outgoing.is_empty() && incoming.is_empty() {
                write!(
                    out,
                    r#"<p class="text-sm text-muted">{}</p>"#,
                    self.t("noEdges")
                )
                .unwrap()
            }
            let source = &n["provenance"];
            write!(out,r#"<div class="space-y-6">{}{}</div><button type="button" data-taper-action="show_in_graph" data-value="{}" class="sntiq-btn sntiq-btn-primary mt-7 w-full">{}</button><p class="mt-4 text-[13px] leading-relaxed text-muted">{}</p>"#,self.edges(outgoing,"outgoing"),self.edges(incoming,"incoming"),id(n),self.t("showInGraph"),self.fill("provenance",&[("source",val(source,"source")),("date",&val(source,"fetched_at").chars().take(10).collect::<String>())])).unwrap();
        } else {
            out.push_str(&self.loading("min-h-40"))
        }
        out.push_str("</div></div>");
        out
    }
}
