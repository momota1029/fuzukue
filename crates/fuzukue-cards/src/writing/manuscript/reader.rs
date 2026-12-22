//! Print proof references and labelled displays in the reader's order.
//! Only the selected card passages participate, including deferred proofs.
//! All edits address the original UTF-8 bytes in an individual passage.
use super::*;
use crate::term_lint::tex::prose_and_displays;
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

static STEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:([a-z][a-z0-9-]*)([ \t]*(?:の証明|proof)[ \t]*))?\(([0-9]{1,9})\)").unwrap()
});
static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z][A-Za-z0-9_:-]*").unwrap());

struct Passage {
    id: String,
    range: Range<usize>,
    proof: bool,
    link: bool,
    section: String,
}

#[derive(Default)]
pub(super) struct Reader {
    parts: Vec<Passage>,
    section: String,
    appendix: usize,
}

impl Reader {
    pub fn start(&mut self, section: Option<usize>) {
        self.section = if let Some(i) = section {
            (i + 1).to_string()
        } else {
            let i = self.appendix;
            self.appendix += 1;
            if i < 26 {
                ((b'A' + i as u8) as char).to_string()
            } else {
                (i + 1).to_string()
            }
        };
    }

    pub fn include(&mut self, id: &str, part: &str, range: Range<usize>) {
        self.parts.push(Passage {
            id: id.into(),
            range,
            proof: part == "Proof",
            link: matches!(part, "Proof" | "Statement" | "abstract"),
            section: self.section.clone(),
        });
    }

    // An unreferenced working number opens a paragraph. Citing even one
    // existing step makes all numbers in that proof visible to the reader.
    fn steps<'a>(&'a self, source: &'a str) -> Map<&'a str, Set<&'a str>> {
        let mut steps: Map<&str, Set<&str>> = Map::new();
        let mut citations: Map<&str, Set<&str>> = Map::new();
        for part in &self.parts {
            let text = &source[part.range.clone()];
            if !text.contains('(') {
                continue;
            }
            let mask = crate::tex_prose_mask(text, true);
            for hit in STEP.captures_iter(&mask) {
                let number = &text[hit.get(3).unwrap().range()];
                if let Some(other) = hit.get(1) {
                    if text[hit.get(0).unwrap().range()] == hit[0] {
                        citations
                            .entry(&text[other.range()])
                            .or_default()
                            .insert(number);
                    }
                } else if part.proof {
                    let at = hit.get(0).unwrap().start();
                    let groups = if at == 0 || text[..at].ends_with('\n') {
                        &mut steps
                    } else {
                        &mut citations
                    };
                    groups.entry(&part.id).or_default().insert(number);
                }
            }
        }
        steps.retain(|id, numbers| {
            citations
                .get(id)
                .is_some_and(|refs| !refs.is_disjoint(numbers))
        });
        steps
    }

    pub fn render(
        &self,
        source: &str,
        boundaries: &mut [usize],
        cards: &Map<String, Card>,
        labels: &Map<String, String>,
        command: &str,
    ) -> Result<String> {
        let steps = self.steps(source);
        let mut out = String::with_capacity(source.len());
        let mut from = 0;
        let mut last = "";
        let mut next = 0;
        for (part, bounds) in self.parts.iter().zip(boundaries.chunks_exact_mut(2)) {
            let text = &source[part.range.clone()];
            out.push_str(&source[from..part.range.start]);
            bounds[0] = out.len() - (part.range.start - bounds[0]);
            from = part.range.end;
            let id = part.id.as_str();
            let mut edits = vec![];
            if part.section != last {
                last = &part.section;
                next = 0;
            }
            let mask = prose_and_displays(text, true, |at| {
                if !last.is_empty() {
                    next += 1;
                    edits.push((at..at, format!(r"\tag{{{last}.{next}}}")));
                }
            });
            let mut cited = Set::new();
            for hit in STEP.captures_iter(&mask) {
                let matched = hit.get(0).unwrap();
                if text[matched.range()] != hit[0] {
                    continue;
                }
                let number = &hit[3];
                let mut at = matched.range();
                let value = if let Some(other) = hit.get(1) {
                    if !steps
                        .get(other.as_str())
                        .is_some_and(|s| s.contains(number))
                    {
                        continue;
                    }
                    cited.insert(other.start());
                    let mid = &hit[2];
                    at.start = other.end();
                    let join = if mid.contains("の証明") {
                        "の"
                    } else {
                        " "
                    };
                    format!("{}{join}Step {number}", mid.trim_end())
                } else if !part.proof {
                    continue;
                } else if at.start == 0 || text[..at.start].ends_with('\n') {
                    let mut value = String::new();
                    if at.start > 0 && !text[..at.start].trim_end_matches('\r').ends_with("\n\n") {
                        value.push('\n');
                    }
                    at.end = text.len() - text[at.end..].trim_start_matches([' ', '\t']).len();
                    if steps.contains_key(id) {
                        value.push_str(&format!(r"\emph{{Step {number}.}} "));
                    }
                    value
                } else if steps.get(id).is_some_and(|s| s.contains(number)) {
                    format!("Step {number}")
                } else {
                    continue;
                };
                edits.push((at, value));
            }
            let word = |ch: char| ch.is_ascii_alphanumeric() || "-_:".contains(ch);
            let requires = &cards[id].meta.requires;
            for hit in KEY.find_iter(&mask) {
                let key = hit.as_str();
                let Some(label) = labels.get(key) else {
                    continue;
                };
                if !cited.contains(&hit.start())
                    && (!part.link
                        || !(key.contains(['-', ':']) || requires.iter().any(|r| r == key)))
                    || text[..hit.start()].ends_with(|c: char| word(c) || "\\{".contains(c))
                    || text[hit.end()..].starts_with(|c: char| word(c) || c == '}')
                {
                    continue;
                }
                edits.push((hit.range(), format!("\\{command}{{{label}}}")));
            }
            edits.sort_by_key(|(r, _)| r.start);
            let mut position = 0;
            for (r, value) in edits {
                if r.start >= position {
                    out.push_str(&text[position..r.start]);
                    out.push_str(&value);
                    position = r.end;
                    ensure!(out.len() <= LIMIT, "カード本文が長すぎます");
                }
            }
            out.push_str(&text[position..]);
            bounds[1] = out.len() + (bounds[1] - from);
        }
        out.push_str(&source[from..]);
        ensure!(out.len() <= LIMIT, "カード本文が長すぎます");
        Ok(out)
    }
}
