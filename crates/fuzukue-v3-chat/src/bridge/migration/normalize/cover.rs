//! A Beamer cover and section page remain editable after importing the deck.
use super::{group, metadata_lines, metadata_row, option, skip_option, verbatim::quoted, Document};
use anyhow::Result;

// Frame options contain plain labels. Leave commands and math to the
// inline reader instead of turning their spelling into a section name.
fn label(s: &str) -> Option<String> {
    let value = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.is_empty() || value.contains(['\\', '{', '}', '$']) {
        return None;
    }
    Some(
        value
            .replace("---", "—")
            .replace("--", "–")
            .replace('~', "\u{a0}"),
    )
}

fn line_gap(s: &str, em: f64) -> Option<f64> {
    let s = s.trim();
    let gap = if let Some(n) = s.strip_suffix("ex") {
        n.trim().parse::<f64>().ok()?
    } else if let Some(n) = s.strip_suffix("em") {
        n.trim().parse::<f64>().ok()? * 2.25
    } else {
        super::layout::points(s)? * 72.27 / 72. * 2.25 / em
    };
    (-8.0..=8.0).contains(&gap).then_some(gap)
}

// A single centered line exported inside a left-aligned frame ends
// with an explicit alignment reset. Never consume the following block.
pub(super) fn centered_line(tail: &str) -> Option<(&str, &str)> {
    let tail = tail.trim_start();
    let end = tail[..tail.floor_char_boundary(8192)].find(r"\par")?;
    let line = &tail[..end];
    let rest = &tail[end + r"\par".len()..];
    let ("raggedright", after) = super::command(rest.trim_start())? else {
        return None;
    };
    let line = line.trim();
    if line.is_empty()
        || line.contains("\n\n")
        || line.contains(r"\begin{")
        || line.contains(r"\end{")
    {
        return None;
    }
    Some((line, after))
}

impl Document {
    pub(super) fn stock_deck(&self) -> bool {
        self.slides && self.layout.screen.classic && self.layout.theme.is_none()
    }

    pub(super) fn section_label<'a>(&mut self, tail: &'a str) -> Option<&'a str> {
        let (value, rest) = group(skip_option(tail))?;
        let title = label(value)?;
        let short = option(tail).and_then(|(s, _)| label(s)).unwrap_or_default();
        self.layout
            .frame_sections
            .insert(self.frame_number + 1, (title, short));
        Some(rest)
    }

    pub(super) fn cover(&mut self, depth: usize) -> Result<()> {
        self.paragraph();
        self.emit(r"\titlepage{");
        self.paragraph();
        for field in ["title", "subtitle", "author", "institute", "date"] {
            let Some(value) = self.metadata.get(field).cloned() else {
                continue;
            };
            let value = metadata_lines(&value);
            let mut rows = value.as_str();
            let mut short = self
                .metadata
                .get(&format!("short-{field}"))
                .and_then(|s| label(s));
            let mut gap = 0.;
            loop {
                let (row, rest) = metadata_row(rows);
                if !row.trim().is_empty() {
                    let mut opts = String::new();
                    if let Some(short) = short.take() {
                        opts = format!("(short = \"{}\")", quoted(&short, false));
                    } else if gap != 0. {
                        opts = format!("(gap = {})", super::theme::native::number(gap));
                    }
                    self.emit(format!("\\{field}{opts}["));
                    self.render_title(row.trim(), depth + 1)?;
                    self.emit("]");
                    self.paragraph();
                }
                let Some(tail) = rest else { break };
                rows = skip_option(tail);
                gap = option(tail)
                    .and_then(|(len, _)| line_gap(len, self.slide_spacing.em()))
                    .unwrap_or(0.);
            }
        }
        self.emit("}");
        self.paragraph();
        Ok(())
    }
}
