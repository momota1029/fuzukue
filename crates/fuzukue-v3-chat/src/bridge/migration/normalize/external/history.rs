//! Source locations for manual review of renamed xr labels. An annotation
//! such as "% v2: lem:old" may describe a whole argument or several results.
//! It never defines an alias, a destination or a number.
use super::super::PENDING_PAGE;
use super::{command, group, opaque, option, valid_key, BTreeMap, Catalog, PENDING_LABEL};

const MAX_HINTS: usize = 4096;

#[derive(Clone, Eq, PartialEq, serde::Serialize)]
struct Hint {
    path: String,
    line: usize,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    nearby_label: Option<String>,
}

#[derive(Clone, Default)]
pub(super) struct Hints {
    entries: BTreeMap<String, Vec<Hint>>,
    count: usize,
}

impl Hints {
    pub(super) fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    fn insert(&mut self, key: &str, hint: Hint) {
        if self.count >= MAX_HINTS || !valid_key(key) {
            return;
        }
        let list = self.entries.entry(key.into()).or_default();
        if list.len() < 8 && !list.contains(&hint) {
            list.push(hint);
            self.count += 1;
        }
    }
}

fn skip(mut s: &str) -> &str {
    s = s.trim_start();
    while s.starts_with('%') {
        s = s.split_once('\n').map_or("", |(_, rest)| rest.trim_start());
    }
    s
}

// Only look through comments and one immediately following heading or
// environment. Never search through prose or across an input boundary.
fn nearby(s: &str) -> Option<&str> {
    let mut end = s.len().min(4096);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let s = skip(&s[..end]);
    let (name, tail) = command(s)?;
    let s = match name {
        "begin" if opaque(s).is_none() => {
            let (_, t) = group(tail)?;
            option(t).map_or(t, |(_, after)| after)
        }
        "section" | "subsection" | "subsubsection" | "chapter" | "part" => {
            let t = tail.strip_prefix('*').unwrap_or(tail);
            group(option(t).map_or(t, |(_, after)| after))?.1
        }
        "label" => s,
        _ => return None,
    };
    let ("label", rest) = command(skip(s))? else {
        return None;
    };
    let (key, _) = group(rest)?;
    (!key.is_empty() && valid_key(key)).then_some(key)
}

impl Catalog {
    pub(in super::super::super) fn collect_hints(&mut self, path: &str, source: &str) {
        let mut s = source;
        let (mut last, mut line) = (0, 1);
        while let Some(i) = s.find(['%', '\\']) {
            if self.history.count >= MAX_HINTS {
                break;
            }
            s = &s[i..];
            if !s.starts_with('%') {
                s = opaque(s)
                    .or_else(|| command(s).map(|(_, t)| t))
                    .unwrap_or("");
                continue;
            }
            let pos = source.len() - s.len();
            let (comment, tail) = s.split_once('\n').unwrap_or((s, ""));
            s = tail;
            let Some((version, text)) = comment[1..].trim_start().split_once(':') else {
                continue;
            };
            let Some(n) = version.strip_prefix('v') else {
                continue;
            };
            if !(1..=5).contains(&n.len()) || !n.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            line += source[last..pos].matches('\n').count();
            last = pos;
            // An annotation at the end of a sentence belongs to that
            // sentence, never to the next theorem or section.
            let standalone = source[..pos]
                .rsplit('\n')
                .next()
                .unwrap_or("")
                .trim()
                .is_empty();
            let label = if standalone { nearby(s) } else { None };
            for field in text.split(';') {
                if self.history.count >= MAX_HINTS {
                    break;
                }
                let key = field
                    .trim_start()
                    .split([' ', '\t', '\r', '(', '（'])
                    .next()
                    .unwrap_or("");
                if key
                    .split_once(':')
                    .is_some_and(|(kind, id)| !kind.is_empty() && !id.is_empty())
                    && valid_key(key)
                {
                    self.history.insert(
                        key,
                        Hint {
                            path: path.into(),
                            line,
                            version: version.into(),
                            nearby_label: label.map(str::to_owned),
                        },
                    );
                }
            }
        }
    }

    pub(in super::super::super) fn merge_hints(&mut self, prefix: &str, other: Catalog) {
        if prefix.len() > 64 || !valid_key(prefix) {
            return;
        }
        for (key, list) in other.history.entries {
            let key = format!("{prefix}{key}");
            for hint in list {
                self.history.insert(&key, hint);
            }
        }
    }

    pub(in super::super) fn record_hints(
        &self,
        manifest: &mut serde_json::Value,
        pending: &[String],
    ) {
        let found: BTreeMap<_, _> = pending
            .iter()
            .filter_map(|item| {
                let key = item
                    .strip_prefix(PENDING_LABEL)
                    .or_else(|| item.strip_prefix(PENDING_PAGE))?;
                Some((key, self.history.entries.get(key)?))
            })
            .collect();
        if !found.is_empty() {
            manifest["external_reference_hints"] = serde_json::json!(found);
        }
    }
}
