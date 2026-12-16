//! Pure study v1 validation and private HTML rendering. Media stays local.

use anyhow::{ensure, Context, Result};
use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

mod print;
pub(crate) mod slides;
pub use print::render_print;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Study {
    version: u8,
    id: String,
    title: String,
    #[serde(default)]
    terms: Vec<Term>,
    sections: Vec<Section>,
    #[serde(default)]
    related: Vec<Related>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Term {
    term: String,
    definition: String,
    #[serde(default)]
    aliases: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Related {
    title: String,
    path: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Section {
    id: String,
    chapter: String,
    title: String,
    source: Source,
    lecture: String,
    #[serde(default)]
    translation: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    figure: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Source {
    title: String,
    location: String,
    rights: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    pdf: String,
    #[serde(
        default,
        deserialize_with = "page",
        skip_serializing_if = "Option::is_none"
    )]
    page: Option<u32>,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    original: String,
}

fn page<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(d).map(Some)
}

fn required(strings: &[&str]) -> Result<()> {
    ensure!(
        strings.iter().all(|s| !s.trim().is_empty()),
        "empty required study field"
    );
    Ok(())
}

fn local(name: &str, suffix: &str) -> Result<()> {
    ensure!(
        name.to_ascii_lowercase().ends_with(suffix)
            && !name.contains(['\\', ':', '%', '?', '#', '<', '>', '"', '|', '*'])
            && !name.contains(char::is_control),
        "unsafe study path"
    );

    for part in name.split('/') {
        ensure!(
            !part.trim().is_empty() && !part.ends_with(['.', ' ']),
            "unsafe study path component"
        );
    }
    Ok(())
}

// Derive also accepts positional arrays for structs. The interchange only
// allows arrays for these named lists, and HTML checks need decoded strings.
fn check_fields(value: &serde_json::Value, key: &str, html: &Regex) -> Result<()> {
    match value {
        serde_json::Value::Object(fields) => {
            for (name, field) in fields {
                check_fields(field, name, html)?;
            }
        }
        serde_json::Value::Array(items) => {
            ensure!(
                matches!(key, "sections" | "related" | "terms" | "aliases"),
                "unexpected positional array"
            );
            for item in items {
                check_fields(item, "", html)?;
            }
        }
        serde_json::Value::String(text) => {
            ensure!(!html.is_match(text), "study fields must be plain text")
        }
        _ => {}
    }
    Ok(())
}

fn parse(input: &str) -> Result<Study> {
    let text = input.replace("\r\n", "\n");
    let json = text
        .strip_suffix('\n')
        .unwrap_or(&text)
        .strip_prefix("```fuzukue-study\n")
        .and_then(|s| s.strip_suffix("\n```"))
        .context("expected only one fuzukue-study fenced block")?;
    let study: Study = serde_json::from_str(json).context("invalid study JSON")?;
    ensure!(
        study.version == 1 && !study.sections.is_empty(),
        "expected study v1 with sections"
    );
    required(&[&study.id, &study.title])?;
    let html = Regex::new(r"(?i)<(?:/?[a-z][a-z0-9:-]*(?:\s[^>]*)?/?|![^>]*)>")?;
    check_fields(&serde_json::from_str(json)?, "", &html)?;
    for term in &study.terms {
        required(&[&term.term, &term.definition])?;
        for alias in &term.aliases {
            required(&[alias])?;
        }
    }

    let mut ids = HashSet::new();
    let url = Regex::new(r"^(?i:https?)://[\p{L}\p{N}_.-]+(:[0-9]+)?([/?#][^\s\\]*)?$")?;
    for section in &study.sections {
        let s = &section.source;
        required(&[
            &section.id,
            &section.title,
            &section.chapter,
            &section.lecture,
            &s.title,
            &s.location,
            &s.rights,
        ])?;
        ensure!(ids.insert(&section.id), "duplicate section id");
        ensure!(s.page != Some(0), "page must start at 1");
        ensure!(
            s.url.is_empty() || (url.is_match(&s.url) && !s.url.contains(char::is_control)),
            "expected HTTP(S) site URL"
        );
        if !s.pdf.is_empty() {
            local(&s.pdf, ".pdf")?;
        }
    }
    for link in &study.related {
        required(&[&link.title])?;
        ensure!(
            !link.path.contains('/') && link.path.ends_with(".study.md"),
            "expected a sibling study file"
        );
        local(&link.path, ".study.md")?;
    }
    Ok(study)
}

/// Validate a fenced v1 study and render a private, standalone reader.
/// Does not open any paths or URLs. Sibling links assume a colocated file.
pub fn render(input: &str) -> Result<String> {
    let study = parse(input)?;
    let data = serde_json::to_string(&study)?.replace('<', "\\u003c");
    let hash = format!("{:x}", Sha256::digest(data.as_bytes()));
    let script = [
        include_str!("assets/study-pptx.js"),
        include_str!("assets/study.js"),
    ]
    .join("\n")
    .replace("\r\n", "\n");
    let csp = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script.as_bytes()));
    let html = include_str!("assets/study.html")
        .replace("@@HASH@@", &csp)
        .replace("@@CSS@@", include_str!("assets/study.css"))
        .replace("@@JS@@", &script)
        .replace("@@ID@@", &hash)
        .replace("@@DATA@@", &data);
    Ok(html)
}
