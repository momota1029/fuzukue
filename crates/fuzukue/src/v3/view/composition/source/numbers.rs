//! The dialog edits literal values only. The absence of an argument is
//! distinct from an explicit value, even one equal to the class default.
use super::{parts, BTreeMap, Document, Edit, Kind};
use fuzukue_v3::layout::registers::{FLOAT_LENGTHS, REGISTERS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Group {
    Methods,
    Pages,
    Lines,
    Hyphens,
    Native,
    Floats,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Problem {
    Integer,
    Points,
    Measure,
}

pub(in super::super) struct Number {
    pub group: Group,
    pub key: &'static str,
    pub name: &'static str,
    pub default: String,
    pub min: i32,
    pub max: i32,
    // None denotes a computed value. Some("") inherits the default.
    pub raw: Option<String>,
    measure: Option<f64>,
}

fn digits(s: &str) -> String {
    s.trim()
        .chars()
        .map(|ch| match ch {
            '０'..='９' => (b'0' + (ch as u32 - '０' as u32) as u8) as char,
            '．' => '.',
            '−' | '－' => '-',
            c => c,
        })
        .collect()
}

impl Number {
    fn read(mut self, text: &str) -> Self {
        self.raw = self.normalized(text).ok().map(|_| text.to_owned());
        self
    }

    pub fn normalized(&self, text: &str) -> Result<String, Problem> {
        let text = digits(text);
        if text.is_empty() {
            return Ok(text);
        }
        if self.group != Group::Floats {
            let unsigned = text.strip_prefix('-').unwrap_or(&text);
            return text
                .parse::<i32>()
                .ok()
                .filter(|n| {
                    (self.min..=self.max).contains(n)
                        && unsigned.bytes().all(|c| c.is_ascii_digit())
                })
                .map(|n| n.to_string())
                .ok_or(Problem::Integer);
        }
        let valid = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        if !text.split_once('.').map_or_else(
            || valid(&text),
            |(a, b)| valid(a) && valid(b) && b.len() <= 3,
        ) {
            return Err(Problem::Points);
        }
        let pt = text
            .parse::<f64>()
            .ok()
            .filter(|n| (0.0..=120.).contains(n))
            .ok_or(Problem::Points)?;
        if self.measure.is_some_and(|width| 2. * pt >= width) {
            return Err(Problem::Measure);
        }
        Ok(pt.to_string())
    }
}

const BALANCE: [(&str, i32); 3] = [("line", 100), ("hyphen", 100), ("consecutive", 650)];

// Do not rewrite the contents of an arbitrary function, a nested
// expression or a call whose options we do not understand.
fn balance(raw: &str) -> Option<BTreeMap<&str, &str>> {
    let mut values = BTreeMap::new();
    let call = raw.strip_prefix("line_balance")?.trim_start();
    if call
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .is_some_and(|s| s.trim().is_empty())
    {
        return Some(values);
    }
    for part in parts(call.strip_prefix('(')?.strip_suffix(')')?)? {
        let (key, val) = part.split_once('=')?;
        let (key, val) = (key.trim(), val.trim());
        if !BALANCE.iter().any(|&(k, _)| k == key)
            || !val.bytes().all(|c| c.is_ascii_digit())
            || val.parse::<u32>().ok()? > 100_000_000
            || values.insert(key, val).is_some()
        {
            return None;
        }
    }
    Some(values)
}

impl Document<'_> {
    pub fn numbers(&self) -> Vec<Number> {
        let mut out = Vec::new();
        for reg in REGISTERS {
            let key = reg.argument;
            let group = match key {
                "broken_penalty" | "club_penalty" | "widow_penalty" | "display_widow_penalty" => {
                    Group::Pages
                }
                "hyphen_penalty"
                | "explicit_hyphen_penalty"
                | "double_hyphen_demerits"
                | "final_hyphen_demerits" => Group::Hyphens,
                _ => Group::Lines,
            };
            let default = match key {
                "broken_penalty" => match self.literal("hyphen_pages", "false") {
                    "true" => "0".into(),
                    "false" => "10000".into(),
                    _ => "hyphen_pages".into(),
                },
                "display_widow_penalty" if self.kind == Kind::Grid => "10000".into(),
                _ => reg.initial(self.kind != Kind::Japanese).to_string(),
            };
            out.push(
                Number {
                    group,
                    key,
                    name: reg.name,
                    default,
                    min: reg.min,
                    max: reg.max,
                    raw: None,
                    measure: None,
                }
                .read(self.literal(key, "")),
            );
        }
        out.push(
            Number {
                group: Group::Hyphens,
                key: "hyphen_limit",
                name: "hyphen_limit",
                default: "-1".into(),
                min: -1,
                max: 10000,
                raw: None,
                measure: None,
            }
            .read(self.literal("hyphen_limit", "")),
        );
        if self.kind != Kind::Japanese {
            let costs = balance(self.literal("balance", "line_balance {}"));
            for (key, value) in BALANCE {
                let mut n = Number {
                    group: Group::Native,
                    key,
                    name: key,
                    default: value.to_string(),
                    min: 0,
                    max: 100_000_000,
                    raw: None,
                    measure: None,
                };
                n.raw = costs
                    .as_ref()
                    .map(|map| map.get(key).copied().unwrap_or("").into());
                out.push(n);
            }
        }
        if self.kind == Kind::Ams {
            // Use the narrowest supported measure for an expression.
            let margin = self
                .literal("margin", "0")
                .parse::<f64>()
                .ok()
                .filter(|n| (0.0..=80.).contains(n))
                .unwrap_or(80.);
            let width = if self.literal("paper", r#""letter""#) == r#""letter""# {
                215.9
            } else {
                210.
            };
            let column = if margin == 0. {
                360.
            } else {
                (width - 2. * margin) * 72.27 / 25.4
            };
            for length in FLOAT_LENGTHS {
                let key = length.argument;
                let stored = self.literal(key, "");
                // The class accepts -1 to inherit stretch and shrink.
                // Keep that original spelling until the field changes.
                let text = match stored {
                    "-1" | "-1.0" | "(-1)" | "(-1.0)" if length.elastic.is_some() => "",
                    other => other,
                };
                out.push(
                    Number {
                        group: Group::Floats,
                        key,
                        name: length.name,
                        default: length.points.to_string(),
                        min: 0,
                        max: 120,
                        raw: None,
                        measure: (key == "caption_indent").then_some(column),
                    }
                    .read(text),
                );
            }
        }
        out
    }

    // Re-parse after each insertion so even adjacent removals use fresh
    // byte offsets. Commit the whole change through one editor undo step.
    pub fn advanced_edit<'n>(
        &self,
        methods: &[super::Method],
        fields: impl IntoIterator<Item = (&'n Number, String)>,
    ) -> Option<Edit> {
        let mut head = self.head.to_owned();
        for method in methods {
            if let Some(value) = method.replacement() {
                let edit = Document::read(&head)?.replace(method.key, value, false)?;
                head.replace_range(edit.bytes, &edit.text);
            }
        }
        let mut native = BTreeMap::new();
        let mut native_dirty = false;
        for (number, text) in fields {
            let Some(original) = &number.raw else {
                continue;
            };
            let changed = original != &text;
            let value = if changed {
                number.normalized(&text).ok()?
            } else {
                text
            };
            if number.group == Group::Native {
                native_dirty |= changed;
                if !value.is_empty() {
                    native.insert(number.key, value);
                }
            } else if changed && &value != original {
                let edit = Document::read(&head)?.replace(number.key, &value, false)?;
                head.replace_range(edit.bytes, &edit.text);
            }
        }
        if native_dirty {
            let parts = BALANCE
                .iter()
                .filter_map(|&(key, _)| native.get(key).map(|v| format!("{key}={v}")))
                .collect::<Vec<_>>();
            let value = if parts.is_empty() {
                String::new()
            } else {
                format!("line_balance({})", parts.join(", "))
            };
            let edit = Document::read(&head)?.replace("balance", &value, false)?;
            head.replace_range(edit.bytes, &edit.text);
        }
        if head == self.head {
            return None;
        }
        let start = self
            .head
            .bytes()
            .zip(head.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let start = self.head.floor_char_boundary(start);
        let tail = self.head[start..]
            .chars()
            .rev()
            .zip(head[start..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        Some(Edit {
            bytes: start..self.head.len() - tail,
            text: head[start..head.len() - tail].to_owned(),
        })
    }
}

#[cfg(test)]
mod tests;
