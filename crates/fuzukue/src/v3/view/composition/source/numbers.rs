//! The dialog edits literal values only. The absence of an argument is
//! distinct from an explicit value, even one equal to the class default.
use super::{parts, BTreeMap, Document, Edit, Kind};
use fuzukue_v3::layout::registers::{FLOAT_LENGTHS, REGISTERS};

mod paper;
pub(in super::super) use paper::Frame;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Group {
    Methods,
    Typography,
    Pages,
    Lines,
    Hyphens,
    Native,
    Floats,
    Paper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Problem {
    Integer,
    Points,
    Decimal,
    Leading,
    Width,
    Height,
    Indent,
    Margin,
    Size,
    Scale,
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
    pub unit: &'static str,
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
        if !self.decimal() {
            let unsigned = text.strip_prefix('-').unwrap_or(&text);
            let n = text
                .parse::<i32>()
                .ok()
                .filter(|n| {
                    (self.min..=self.max).contains(n)
                        && unsigned.bytes().all(|c| c.is_ascii_digit())
                })
                .ok_or(Problem::Integer)?;
            if self.key == "size"
                && self.max == 43
                && !matches!(n, 8..=12 | 14 | 17 | 20 | 21 | 25 | 30 | 36 | 43)
            {
                return Err(Problem::Size);
            }
            return Ok(n.to_string());
        }
        if self.group == Group::Paper
            && self.default == "-1"
            && matches!(text.as_str(), "-1" | "-1.0")
        {
            return Ok(String::new());
        }
        let problem = if self.key == "stretch" {
            Problem::Scale
        } else if self.group == Group::Floats {
            Problem::Points
        } else {
            Problem::Decimal
        };
        let valid = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        if !text.split_once('.').map_or_else(
            || valid(&text),
            |(a, b)| valid(a) && valid(b) && b.len() <= 3,
        ) {
            return Err(problem);
        }
        let value = text
            .parse::<f64>()
            .ok()
            .filter(|n| (f64::from(self.min)..=f64::from(self.max)).contains(n))
            .ok_or(problem)?;
        if self.key == "stretch" && value < 0.1 {
            return Err(Problem::Scale);
        }
        Ok(value.to_string())
    }

    fn decimal(&self) -> bool {
        self.group == Group::Floats
            || matches!(
                self.key,
                "margin" | "stretch" | "parindent" | "parskip" | "emergency_stretch"
            )
            || self.key == "leading" && self.unit == "pt"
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
                    unit: "",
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
                unit: "",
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
                    unit: "",
                };
                n.raw = costs
                    .as_ref()
                    .map(|map| map.get(key).copied().unwrap_or("").into());
                out.push(n);
            }
        }
        if self.kind == Kind::Ams {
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
                        unit: "pt",
                    }
                    .read(text),
                );
            }
        }
        self.paper_controls(&mut out);
        out
    }

    // Re-parse after each insertion so even adjacent removals use fresh
    // byte offsets. Commit the whole change through one editor undo step.
    pub fn advanced_edit<'n>(
        &self,
        methods: &[super::Method],
        fields: impl IntoIterator<Item = (&'n Number, String)>,
    ) -> Option<Edit> {
        let fields: Vec<_> = fields.into_iter().collect();
        if self
            .frame()
            .problem(fields.iter().map(|(n, s)| (*n, s.as_str())))
            .is_some()
        {
            return None;
        }
        let mut head = self.head.to_owned();
        for method in methods {
            if let Some(value) = method.replacement() {
                if method.key == "microtype" {
                    // The three arguments are one choice in the dialog.
                    // A changed choice needs at most one argument.
                    for key in ["microtype", "protrusion", "expansion"] {
                        let doc = Document::read(&head)?;
                        if key == value || doc.args.contains_key(key) {
                            let next = if key == value { "true" } else { "" };
                            let edit = doc.replace(key, next, false)?;
                            head.replace_range(edit.bytes, &edit.text);
                        }
                    }
                    continue;
                }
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
