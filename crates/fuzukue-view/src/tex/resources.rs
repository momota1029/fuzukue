use std::{collections::HashMap, ops::Range};

use fuzukue_proto::{SourceCardReference, SourceCardResources};

use super::{Flow, Input, Item, Reader, Run, remap_runs, text};

/// Localized labels and resolved references available to a card.
#[derive(Clone, Copy)]
pub struct ManuscriptText<'a> {
    pub resources: &'a SourceCardResources,
    pub labels: &'a HashMap<String, String>,
    pub references_heading: &'a str,
    pub references_empty: &'a str,
}

/// Metadata declarations in one TeX source. Names are resolved by the caller.
#[derive(Default)]
pub struct ManuscriptResources<'a> {
    pub title: Option<&'a str>,
    pub author: Option<&'a str>,
    pub maketitle: bool,
    pub bibliography: Vec<&'a str>,
}

pub fn manuscript_resources(source: &str) -> ManuscriptResources<'_> {
    let mut input = Input::literal(source);
    let mut out = ManuscriptResources::default();
    while !input.rest().is_empty() {
        if input.take("%") {
            input.comment();
        } else if let Some(command) = input.control() {
            match command {
                "maketitle" => out.maketitle = true,
                "title" | "author" => {
                    input.arg('[');
                    if let Some(value) = input.arg('{') {
                        if command == "title" {
                            out.title = Some(value.rest().trim());
                        } else {
                            out.author = Some(value.rest().trim());
                        }
                    }
                }
                "addbibresource" | "bibliography" => {
                    input.arg('[');
                    if let Some(files) = input.arg('{') {
                        out.bibliography.extend(files.rest().split(',').map(str::trim)
                            .filter(|name| !name.is_empty()));
                    }
                }
                _ => {}
            }
        } else if !input.rest().starts_with('{') || input.arg('{').is_none() {
            input.char();
        }
    }
    out
}

/// Read the ordered entries of a BibTeX .bbl or a manuscript bibliography.
pub fn manuscript_bibitems(source: &str) -> Vec<SourceCardReference> {
    let mut input = Input::literal(source);
    let mut entries = Vec::new();
    let mut bibliography = false;
    let mut current = None::<(String, String, usize)>;
    let mut biblatex_fields = Vec::new();
    while !input.rest().is_empty() {
        let at = input.pos;
        if input.take("%") {
            input.comment();
        } else if let Some(command) = input.control() {
            match command {
                "begin" if input.arg('{').is_some_and(|name| name.rest() == "thebibliography") => {
                    bibliography = true;
                    input.arg('{');
                }
                "end" if input.arg('{').is_some_and(|name| name.rest() == "thebibliography") => {
                    bibliography = false;
                    push_bibitem(&mut entries, current.take(), &source[..at]);
                }
                "bibitem" if bibliography => {
                    push_bibitem(&mut entries, current.take(), &source[..at]);
                    let label = input.arg('[').map(Input::rest);
                    if let Some(key) = input.arg('{') {
                        let label = label.map_or_else(|| (entries.len() + 1).to_string(), str::to_owned);
                        current = Some((key.rest().trim().to_owned(), label, input.pos));
                    }
                }
                "entry" if !bibliography => {
                    if let Some(key) = input.arg('{') {
                        input.arg('{');
                        input.arg('{');
                        current = Some((key.rest().trim().to_owned(), (entries.len() + 1).to_string(), input.pos));
                        biblatex_fields.clear();
                    }
                }
                "field" if !bibliography && current.is_some() => {
                    if let Some(field) = input.arg('{') {
                        if let Some(value) = input.arg('{') {
                            match field.rest() {
                                "title" | "journaltitle" | "year" => biblatex_fields.push(value.rest().trim()),
                                "labelnumber" | "labelalpha" => current.as_mut().unwrap().1 = value.rest().trim().to_owned(),
                                _ => {}
                            }
                        }
                    }
                }
                "endentry" if !bibliography => {
                    if let Some((key, label, _)) = current.take() {
                        let value = biblatex_fields.join(". ");
                        if !value.is_empty() { entries.push(SourceCardReference { key, label, text: value }); }
                    }
                }
                _ => {}
            }
        } else if !input.rest().starts_with('{') || input.arg('{').is_none() {
            input.char();
        }
    }
    if bibliography {
        push_bibitem(&mut entries, current, source);
    }
    entries
}

fn push_bibitem(entries: &mut Vec<SourceCardReference>, item: Option<(String, String, usize)>, input: &str) {
    if let Some((key, label, start)) = item {
        let value = input[start..].trim();
        if !key.is_empty() && !value.is_empty() {
            entries.push(SourceCardReference { key, label, text: value.to_owned() });
        }
    }
}

impl Reader<'_> {
    pub(super) fn resource_runs(&self, value: &str, source: &Range<usize>) -> Vec<Run> {
        let mut runs = self.runs(Input::literal(value));
        remap_runs(&mut runs, source);
        runs
    }

    pub(super) fn manuscript_bibliography(&self, source: Range<usize>) -> Flow {
        let items = self.manuscript_text.into_iter().flat_map(|text| &text.resources.bibliography)
            .map(|entry| {
                let label = self.resource_runs(&entry.label, &source);
                let body = self.resource_runs(&entry.text, &source);
                let mut heading = vec![text("[", source.clone())];
                heading.extend(label);
                heading.push(text("]", source.clone()));
                Item { label: Some(heading), body: vec![super::Spanned {
                    source: source.clone(),
                    value: Flow::Paragraph(body),
                }] }
            }).collect();
        Flow::Bibliography(items)
    }
}
