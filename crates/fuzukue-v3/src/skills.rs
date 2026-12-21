//! The client owns the text of skills. Only these application data files may
//! be presented for review. Neither a model nor a server chooses a local path.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Skill {
    Common,
    Writing,
    Reading,
    Book,
    Research,
}

pub type Skills = BTreeMap<Skill, String>;
pub const LIMIT: usize = 32 * 1024;
pub const ALL: [Skill; 5] = [
    Skill::Common,
    Skill::Writing,
    Skill::Reading,
    Skill::Book,
    Skill::Research,
];

impl Skill {
    pub fn path(self) -> &'static str {
        match self {
            Self::Common => "skills/v3-manuscript/SKILL.md",
            Self::Writing => "skills/v3-writing/SKILL.md",
            Self::Reading => "skills/v3-reading/SKILL.md",
            Self::Book => "skills/v3-book/SKILL.md",
            Self::Research => "skills/v3-research/SKILL.md",
        }
    }
    pub fn by_path(path: &str) -> Option<Self> {
        ALL.into_iter().find(|s| s.path() == path)
    }
    pub fn for_app(app: &str) -> Option<Self> {
        match app {
            "studio" => Some(Self::Writing),
            "reading" => Some(Self::Reading),
            "book" => Some(Self::Book),
            "research" => Some(Self::Research),
            _ => None,
        }
    }
    pub fn app(self) -> &'static str {
        match self {
            Self::Common | Self::Writing => "studio",
            Self::Reading => "reading",
            Self::Book => "book",
            Self::Research => "research",
        }
    }
    pub fn validate(self, text: &str) -> Result<()> {
        ensure!(
            text.len() <= LIMIT
                && !text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
            "SKILL.md must be UTF-8 with LF and at most 32 KiB"
        );
        let id = self.path().split('/').nth(1).unwrap();
        let parts = text
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"));
        ensure!(
            parts.is_some_and(|(header, body)| {
                !body.trim().is_empty()
                    && header
                        .lines()
                        .filter_map(|line| line.strip_prefix("name: "))
                        .eq([id])
                    && header.lines().any(|line| {
                        line.strip_prefix("description: ")
                            .is_some_and(|d| !d.trim().is_empty())
                    })
            }),
            "Invalid SKILL.md for {id}"
        );
        Ok(())
    }
}

/// A named target is explicit and works from a standalone conversation too.
/// An ordinary turn gets only its own app and the shared style guide.
pub fn command<'a>(app: &str, message: &'a str) -> Option<(Skill, &'a str)> {
    let message = message.trim();
    let rest = message.strip_prefix("/skill")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let (first, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let target = match first {
        "common" | "共通" => Skill::Common,
        "writing" | "studio" | "執筆" => Skill::Writing,
        "reading" | "読解" => Skill::Reading,
        "book" | "本" => Skill::Book,
        "research" | "研究" => Skill::Research,
        _ => return Skill::for_app(app).map(|s| (s, rest)),
    };
    Some((target, tail.trim_start()))
}

pub fn targets(app: &str, message: &str) -> Vec<Skill> {
    if app == "development" {
        return Vec::new();
    }
    if let Some((skill, _)) = command(app, message) {
        return vec![skill];
    }
    match Skill::for_app(app) {
        Some(skill) => vec![Skill::Common, skill],
        None => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skill_scope_is_exact_and_explicit() {
        assert_eq!(
            targets("studio", "通常の依頼"),
            [Skill::Common, Skill::Writing]
        );
        assert_eq!(
            targets("research", "/skill 追記 条件を明記"),
            [Skill::Research]
        );
        assert_eq!(targets("", "/skill 執筆 追記 常体"), [Skill::Writing]);
        assert_eq!(targets("book", "/skill common"), [Skill::Common]);
        for msg in ["/skills writing", "前の /skill research", "/skill ../book"] {
            assert!(targets("", msg).is_empty());
        }
        for s in ALL {
            assert_eq!(Skill::by_path(s.path()), Some(s));
            assert!(s.validate("abc").is_err());
        }
        assert!(Skill::by_path("skills/../SKILL.md").is_none());
    }
}
