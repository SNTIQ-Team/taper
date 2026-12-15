mod document;
mod fallback;
mod pdf;
pub mod service;
use anyhow::{Result, bail};
use serde::Deserialize;
use std::{borrow::Cow, fs};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Template {
    Letter,
    Lawsuit,
}
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Pdf,
    Docx,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Letter {
    pub template: Template,
    #[serde(default)]
    pub format: Format,
    pub sender: Vec<String>,
    pub recipient: Vec<String>,
    pub date: String,
    pub ort: Option<String>,
    pub fax_vorab: Option<String>,
    #[serde(default)]
    pub info_lines: Vec<String>,
    pub subject: String,
    pub body: String,
    pub signature_name: Option<String>,
    pub attachments: Option<String>,
}
impl Letter {
    pub fn validate(&self) -> Result<()> {
        for (name, lines, min, max) in [
            ("sender", &self.sender, 1, 6),
            ("recipient", &self.recipient, 1, 8),
            ("info_lines", &self.info_lines, 0, 4),
        ] {
            if lines.len() < min
                || lines.len() > max
                || lines.iter().any(|s| s.chars().count() > 120)
            {
                bail!("invalid {name}")
            }
        }
        for (name, text, min, max) in [
            ("date", Some(&self.date), 1, 40),
            ("ort", self.ort.as_ref(), 0, 60),
            ("fax_vorab", self.fax_vorab.as_ref(), 0, 40),
            ("subject", Some(&self.subject), 1, 300),
            ("body", Some(&self.body), 1, 20_000),
            ("signature_name", self.signature_name.as_ref(), 0, 400),
            ("attachments", self.attachments.as_ref(), 0, 1000),
        ] {
            if let Some(s) = text
                && !(min..=max).contains(&s.chars().count())
            {
                bail!("invalid {name}")
            }
        }
        Ok(())
    }
    pub fn filename(&self) -> String {
        format!(
            "chamfer-{}.{}",
            match self.template {
                Template::Letter => "letter",
                Template::Lawsuit => "lawsuit",
            },
            match self.format {
                Format::Pdf => "pdf",
                Format::Docx => "docx",
            }
        )
    }
    pub fn content_type(&self) -> &'static str {
        match self.format {
            Format::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            Format::Pdf => "application/pdf",
        }
    }
    pub fn export(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let filled = (|| -> Result<Vec<u8>> {
            let template = match std::env::var_os("SNTIQ_DOCX_TEMPLATE") {
                Some(path) => Cow::Owned(fs::read(path)?),
                None => Cow::Borrowed(include_bytes!("../assets/letter_base.docx").as_slice()),
            };
            document::fill(self, &template)
        })();
        match self.format {
            Format::Docx => filled,
            Format::Pdf => filled
                .and_then(|bytes| pdf::convert(&bytes))
                .or_else(|_| fallback::render(self)),
        }
    }
}
