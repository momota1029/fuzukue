//! Parser for the version 1 study interchange format.
//!
//! Path checks here are lexical only. A caller opening a referenced file must
//! also enforce the workspace boundary after resolving symbolic links.

use std::collections::HashSet;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Study {
    pub version: u32,
    pub id: String,
    pub title: String,
    #[serde(default)] pub terms: Vec<Term>,
    pub sections: Vec<Section>,
    #[serde(default)] pub related: Vec<Related>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Term {
    pub term: String,
    pub definition: String,
    #[serde(default)] pub aliases: Vec<String>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Section {
    pub id: String,
    pub chapter: String,
    pub title: String,
    pub source: Source,
    pub lecture: String,
    pub translation: Option<String>,
    pub notes: Option<String>,
    pub figure: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub title: String,
    pub location: String,
    pub rights: String,
    pub url: Option<String>,
    pub pdf: Option<String>,
    pub page: Option<u32>,
    pub quote: Option<String>,
    pub original: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Related { pub title: String, pub path: String }

// Use a platform-independent rule: a Windows path must not become safe just
// because the client happens to run on Unix, or vice versa.
fn relative_path(path: &str) -> bool {
    !path.contains(['\\', ':', '%', '?', '#', '<', '>', '"', '|', '*'])
        && !path.contains(char::is_control)
        && path.split('/').all(|part| !part.trim().is_empty() && !part.ends_with(['.', ' ']))
}

pub(crate) fn parse(input: &str) -> Result<Study, String> {
    let input = input.replace("\r\n", "\n");
    let body = input.strip_prefix("```fuzukue-study\n")
        .and_then(|s| s.strip_suffix("\n```\n").or_else(|| s.strip_suffix("\n```")))
        .ok_or("expected a single fuzukue-study fenced block")?;
    let mut study: Study = serde_json::from_str(body).map_err(|e| e.to_string())?;
    if study.version != 1 { return Err("unsupported study version".into()); }
    if study.id.trim().is_empty() || study.title.trim().is_empty() || study.sections.is_empty() {
        return Err("study id, title and sections are required".into());
    }
    let mut ids = HashSet::new();
    for section in &mut study.sections {
        // The HTML editor serializes omitted strings as "". Keep every
        // non-empty reference intact for the safety checks below.
        let source = &mut section.source;
        for field in [
            &mut source.pdf, &mut source.url, &mut source.quote, &mut source.original,
            &mut section.notes, &mut section.translation, &mut section.figure,
        ] {
            if field.as_deref() == Some("") {
                *field = None;
            }
        }
        if [&section.id, &section.chapter, &section.title, &section.lecture, &section.source.title,
            &section.source.location, &section.source.rights].iter().any(|s| s.trim().is_empty()) ||
            !ids.insert(&section.id) {
            return Err("empty required field or duplicate section id".into());
        }
        if section.source.page == Some(0) { return Err("page must be 1-based".into()); }
        if section.source.pdf.as_deref().is_some_and(|p| !relative_path(p) || !p.to_ascii_lowercase().ends_with(".pdf")) {
            return Err("unsafe PDF path".into());
        }
        if let Some(url) = &section.source.url {
            let parsed = url::Url::parse(url).map_err(|_| "invalid source URL")?;
            if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() ||
                !parsed.username().is_empty() || parsed.password().is_some() {
                return Err("unsafe source URL".into());
            }
        }
    }
    if study.terms.iter().any(|t| t.term.trim().is_empty() || t.definition.trim().is_empty() || t.aliases.iter().any(|a| a.trim().is_empty())) {
        return Err("empty term or definition".into());
    }
    if study.related.iter().any(|r| r.title.trim().is_empty() || !relative_path(&r.path) || !r.path.ends_with(".study.md")) {
        return Err("unsafe related study path".into());
    }
    Ok(study)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wrap(json: &str) -> String { format!("```fuzukue-study\n{json}\n```\n") }
    const VALID: &str = r#"{"version":1,"id":"lesson","title":"Title","sections":[{"id":"s1","chapter":"第1講","title":"Question","source":{"title":"Author","location":"Fig. 1","rights":"Attribution","pdf":"source.pdf","page":1,"url":"https://example.org/"},"lecture":"講義"}]}"#;
    #[test] fn study_reader_accepts_v1() { assert_eq!(parse(&wrap(VALID)).unwrap().sections[0].id, "s1"); }
    #[test] fn study_reader_rejects_unsafe_references() {
        for path in ["../source.pdf", "/source.pdf", "C:\\source.pdf", "a/../source.pdf"] {
            assert!(parse(&wrap(&VALID.replace("source.pdf", path))).is_err());
        }
        for url in ["file:///tmp/a", "javascript:alert(1)", "https://user@example.org/"] {
            assert!(parse(&wrap(&VALID.replace("https://example.org/", url))).is_err());
        }
    }
    #[test] fn study_reader_rejects_invalid_envelope_and_page() {
        assert!(parse(VALID).is_err());
        assert!(parse(&wrap(&VALID.replace("\"page\":1", "\"page\":0"))).is_err());
        assert!(parse(&(wrap(VALID) + "extra")).is_err());
    }
}
