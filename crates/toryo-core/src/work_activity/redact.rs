use regex::{Regex, RegexSet};
use serde_json::Value;
use std::sync::LazyLock;

pub(super) const MASK: &str = "[REDACTED]";

const LABEL: &str = r"(?:[a-z0-9]+[_-])*(?:password|passwd|passphrase|pwd|(?:access[_-]?|refresh[_-]?|auth[_-]?|session[_-]?)?token|secret|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret|authorization)(?:[_-][a-z0-9]+)*";

static SECRET_FIELDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i)^(?:--)?{LABEL}$")).unwrap());
static TEXT_PATTERNS: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSet::new(
        PATTERNS
            .iter()
            .map(|(pattern, _)| *pattern)
            .chain([assignment().as_str()]),
    )
    .unwrap()
});
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(&assignment()).unwrap());
static RULES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    PATTERNS
        .iter()
        .map(|(pattern, _)| Regex::new(pattern).unwrap())
        .collect()
});

fn assignment() -> String {
    format!(
        r#"(?ix) (\b{LABEL}['"]?[ \t]*[:=][ \t]*|--{LABEL}[ \t]+)
        (?:\[REDACTED\]|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\\"(?:\\[^"]|[^"\\])*\\"|[^\s,;|&<>\x60\]{{}}]+)"#
    )
}

const PATTERNS: &[(&str, &str)] = &[
    (
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
        MASK,
    ),
    (
        r"(?i)(\b(?:bearer|basic)[ \t]+)[a-z0-9._~+/\-]+=*",
        "$1[REDACTED]",
    ),
    (
        r"(?i)(\b(?:https?|postgres(?:ql)?|mysql|redis|amqps?)://[^:\s/@]+:)[^@\s/]+(@)",
        "$1[REDACTED]$2",
    ),
    (
        r"\b(?:(?:sk-(?:proj-|ant-|live-|test-)?|sk_(?:live|test)_|rk_(?:live|test)_|gh[pousr]_|github_pat_|xox[baprs]-|glpat-|npm_|pypi-)[A-Za-z0-9_-]{8,}|AIza[0-9A-Za-z_-]{30,}|(?:AKIA|ASIA)[A-Z0-9]{16}|eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)\b",
        MASK,
    ),
];

fn secret_field(name: &str) -> bool {
    SECRET_FIELDS.is_match(name.trim_start_matches('-'))
}

pub(super) fn text(input: &str) -> String {
    let matches = TEXT_PATTERNS.matches(input);
    let mut output = input.to_owned();
    for (index, (rule, (_, replacement))) in RULES.iter().zip(PATTERNS).enumerate() {
        if matches.matched(index) {
            output = rule.replace_all(&output, *replacement).into_owned();
        }
    }
    if matches.matched(PATTERNS.len()) {
        output = ASSIGNMENT.replace_all(&output, "$1[REDACTED]").into_owned();
    }
    output
}

pub(super) fn value(input: &mut Value) {
    match input {
        Value::String(string) => *string = text(string),
        Value::Array(values) => {
            let mut secret_argument = false;
            for item in values {
                if secret_argument {
                    *item = Value::String(MASK.to_owned());
                    secret_argument = false;
                } else {
                    secret_argument = item
                        .as_str()
                        .is_some_and(|arg| arg.starts_with('-') && secret_field(arg));
                    value(item);
                }
            }
        }
        Value::Object(fields) => {
            for (key, mut item) in std::mem::take(fields) {
                if secret_field(&key) && !item.is_null() {
                    item = Value::String(MASK.to_owned());
                } else {
                    value(&mut item);
                }
                fields.insert(text(&key), item);
            }
        }
        _ => {}
    }
}

// Process only complete lines so a credential split across output notifications
// is filtered as a unit. For oversized lines keep only the omission marker.
#[derive(Default)]
pub(super) struct Stream {
    pub(super) private_key: bool,
    pub(super) discarding: bool,
    line: String,
}

impl Stream {
    pub(super) fn push(&mut self, input: &str, end: bool) -> String {
        let mut output = String::new();
        for part in input.split_inclusive('\n') {
            if !self.discarding {
                if self.line.len() + part.len() > super::RECORD_BYTES {
                    // A begin marker in the buffered prefix can cover subsequent lines.
                    self.observe_pem(&format!("{}{}", self.line, part));
                    self.line.clear();
                    self.discarding = true;
                    output.push_str("[REDACTED: oversized output line]\n");
                } else {
                    self.line.push_str(part);
                }
            }
            if part.ends_with('\n') {
                output.push_str(&self.finish_line());
            }
        }
        if end && !self.line.is_empty() {
            output.push_str(&self.finish_line());
        }
        output
    }

    pub(super) fn discard_partial(&mut self) {
        let line = std::mem::take(&mut self.line);
        self.observe_pem(&line);
        self.discarding = true;
    }

    fn observe_pem(&mut self, line: &str) {
        if begins_private_key(line) {
            self.private_key = !ends_private_key(line);
        } else if ends_private_key(line) {
            self.private_key = false;
        }
    }

    fn finish_line(&mut self) -> String {
        let line = std::mem::take(&mut self.line);
        let inside = self.private_key;
        self.observe_pem(&line);
        if std::mem::take(&mut self.discarding) || inside {
            String::new()
        } else if self.private_key {
            let prefix = line
                .split_once("-----BEGIN ")
                .map_or("", |(prefix, _)| prefix);
            format!("{}[REDACTED]\n", text(prefix))
        } else {
            text(&line)
        }
    }
}

fn begins_private_key(line: &str) -> bool {
    line.split_once("-----BEGIN ")
        .is_some_and(|(_, end)| end.contains("PRIVATE KEY"))
}

fn ends_private_key(line: &str) -> bool {
    line.split_once("-----END ")
        .is_some_and(|(_, end)| end.contains("PRIVATE KEY"))
}
