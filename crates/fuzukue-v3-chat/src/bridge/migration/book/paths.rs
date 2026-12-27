//! A common project layout uses a literal directory constant in \input.
//! Resolving it when assembling the book (before macro normalization) also
//! lets a directly opened chapter find its enclosing document.
use super::super::normalize::path_definition;
use super::{command, BTreeMap};

/// Editor directives can disambiguate two masters which share a section.
/// Never treat the comment as a command line, or forward ".." to the OS.
#[derive(PartialEq, Eq)]
pub(super) enum Root {
    Discover,
    Named(String),
    Invalid,
}

pub(super) fn root(entry: &str, source: &str) -> Root {
    let mut hint = Root::Discover;
    for line in source.trim_start_matches('\u{feff}').lines().take(32) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some(comment) = line.strip_prefix('%') else {
            break;
        };
        let Some((key, value)) = comment.split_once('=') else {
            continue;
        };
        let mut words = key.split_whitespace();
        if !words.next().is_some_and(|s| s.eq_ignore_ascii_case("!tex"))
            || !words.next().is_some_and(|s| s.eq_ignore_ascii_case("root"))
            || words.next().is_some()
        {
            continue;
        }
        let Some(name) = root_name(entry, value.trim()) else {
            return Root::Invalid;
        };
        if let Root::Named(old) = &hint {
            if old != &name {
                return Root::Invalid;
            }
        }
        hint = Root::Named(name);
    }
    hint
}

fn root_name(entry: &str, value: &str) -> Option<String> {
    let value = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    if value.len() > 4096 || value.contains(['"', '#', '%', '{', '}']) {
        return None;
    }
    let mut dirs: Vec<_> = entry.split('/').collect();
    dirs.pop();
    for part in value.split(['/', '\\']) {
        match part {
            "." => (),
            ".." => {
                dirs.pop()?;
            }
            p if super::project_component(p) && !p.eq_ignore_ascii_case("reference") => {
                dirs.push(p)
            }
            _ => return None,
        }
    }
    if !value.to_ascii_lowercase().ends_with(".tex") {
        return None;
    }
    let name = dirs.join("/");
    (name != entry && name.len() <= 4096).then_some(name)
}

#[derive(Default)]
pub(super) struct Names {
    values: BTreeMap<String, Option<String>>,
}

impl Names {
    pub fn observe(&mut self, source: &str, cmd: &str) {
        if !matches!(
            cmd,
            "newcommand"
                | "renewcommand"
                | "providecommand"
                | "DeclareRobustCommand"
                | "def"
                | "gdef"
        ) {
            return;
        }
        let Some((name, value, provided)) = path_definition(source) else {
            return;
        };
        if name.len() > 96 || !name.bytes().all(|c| c.is_ascii_alphabetic()) {
            return;
        }
        if provided && self.values.contains_key(name) {
            return;
        }
        let literal = value.filter(|v| {
            !v.is_empty()
                && v.len() <= 512
                && !v.starts_with('/')
                && v.chars().all(|c| c.is_alphanumeric() || "_-./".contains(c))
                && v.split('/').all(|part| part != "..")
        });
        if self.values.len() < 2048 || self.values.contains_key(name) {
            self.values
                .insert(name.to_owned(), literal.map(str::to_owned));
        }
    }
    pub fn expand(&self, name: &str) -> Option<String> {
        let (cmd, tail) = command(name.trim())?;
        let value = self.values.get(cmd)?.as_ref()?;
        let tail = tail.strip_prefix("{}").unwrap_or(tail);
        if tail.contains(['\\', '{', '}'])
            || tail.len() > 1024
            || !tail.is_empty() && !tail.starts_with('/') && !value.ends_with('/')
        {
            return None;
        }
        Some(format!("{value}{tail}"))
    }
}
