//! A common project layout uses a literal directory constant in \input.
//! Resolving it when assembling the book (before macro normalization) also
//! lets a directly opened chapter find its enclosing document.
use super::super::normalize::path_definition;
use super::{command, BTreeMap};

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
