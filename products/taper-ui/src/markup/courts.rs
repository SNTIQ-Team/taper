use super::*;
impl Ui {
    pub(super) fn courts(&self, v: &Value) -> String {
        let valid = v["plzValid"] == true;
        let mut out = format!(
            r#"<div class="max-w-3xl"><div class="grid grid-cols-1 gap-4 sm:grid-cols-[11rem_minmax(0,1fr)]"><div><label for="taper-plz" class="sntiq-kicker mb-1.5 block">{}</label><input id="taper-plz" type="text" inputmode="numeric" maxlength="5" {}class="sntiq-field tabular-nums" value="{}"></div>"#,
            self.t("postcode"),
            if valid {
                ""
            } else {
                r#"aria-describedby="taper-plz-hint" "#
            },
            field(v, "chainPlz")
        );
        if !valid {
            write!(out,r#"<p id="taper-plz-hint" class="-mt-2 text-sm leading-relaxed text-muted sm:order-last sm:col-span-2">{}</p>"#,self.t("enterPostcode")).unwrap()
        }
        write!(out,r#"<div class="min-w-0"><label for="taper-matter" class="sntiq-kicker mb-1.5 block">{}</label><div class="relative"><select id="taper-matter" lang="de" class="sntiq-field">"#,self.t("matter")).unwrap();
        for m in list(v, "matters") {
            write!(
                out,
                r#"<option value="{}"{}>{}</option>"#,
                field(m, "code"),
                if m["code"] == v["matter"] {
                    " selected"
                } else {
                    ""
                },
                field(m, "label_de")
            )
            .unwrap()
        }
        out.push_str(
            r#"</select></div></div></div><div class="mt-6 min-h-40" aria-live="polite">"#,
        );
        if v["loadingChain"] == true {
            out.push_str(&self.loading(""))
        }
        if let Some(opts) = v["chainOrtOptions"].as_array() {
            write!(out,r#"<div><p class="pb-2 text-[0.9375rem] font-semibold text-main">{}</p><div class="sntiq-rule">"#,self.t("pickOrt")).unwrap();
            for o in opts {
                write!(out,r#"<button type="button" data-taper-action="locality" data-value="{}" class="sntiq-row group flex min-h-11 w-full items-center gap-3 py-2 text-left [.high-contrast_&amp;]:px-2"><span class="min-w-0 flex-1 break-words text-base text-main group-hover:text-[var(--c-link)]">{}"#,field(o,"ortk"),field(o,"ort")).unwrap();
                if opts.iter().filter(|c| c["ort"] == o["ort"]).count() > 1 {
                    write!(
                        out,
                        r#"<span class="ml-2 tabular-nums text-xs text-muted">{}</span>"#,
                        field(o, "ortk")
                    )
                    .unwrap()
                }
                write!(
                    out,
                    "</span>{}</button>",
                    icon("ChevronRight", "h-4 w-4 shrink-0 text-muted")
                )
                .unwrap();
            }
            out.push_str("</div></div>");
        }
        let courts = list(v, "courts");
        let prosecutors = list(v, "prosecution");
        if v["chainError"] == true && v["loadingChain"] != true {
            out.push_str(&self.notice("warn", &self.t("chainError"), false))
        }
        if v["chainReady"] == true && courts.is_empty() && v["loadingChain"] != true {
            write!(
                out,
                r#"<p class="{STATUS}">{}</p>"#,
                self.t(if v["missingCourtPlace"] == true {
                    "noCourtPlace"
                } else {
                    "noChain"
                })
            )
            .unwrap();
        }
        if !courts.is_empty() {
            write!(
                out,
                r#"<p class="sntiq-kicker pb-2">{}</p><ol class="sntiq-rule">"#,
                self.t("chainTitle")
            )
            .unwrap();
            for c in courts {
                write!(out,r#"<li class="sntiq-row grid grid-cols-[1.75rem_minmax(0,1fr)]"><span class="pt-3.5 text-sm font-semibold tabular-nums text-muted">{}</span>{}</li>"#,c["position"].as_i64().map(|v|v.to_string()).unwrap_or_default(),self.card(c,Some(&self.kind(val(c,"kind"))))).unwrap();
            }
            out.push_str("</ol>");
        }
        if !prosecutors.is_empty() {
            write!(
                out,
                r#"<section><h3 class="sntiq-kicker mt-5 pb-2">{}</h3>"#,
                self.t("prosecutionTitle")
            )
            .unwrap();
            for c in prosecutors {
                out.push_str(&self.card(c, Some(&self.kind(val(c, "kind")))))
            }
            out.push_str("</section>");
        }
        for c in list(v, "chainCaveats") {
            out.push_str(&self.notice(val(c, "severity"), &field(c, "text_de"), true))
        }
        out.push_str("</div></div>");
        out
    }
}
