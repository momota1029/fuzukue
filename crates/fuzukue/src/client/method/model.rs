use anyhow::{ensure, Context as _, Result};
use serde::Deserialize;

pub(super) const INDEX_SUFFIX: &str = ".fuzukue-literature.json";
pub(super) const DETAIL_LIMIT: usize = 512 * 1024;

pub(super) fn relative(path: &str) -> bool {
    path.len() <= 1024
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with([' ', '.'])
                && !part.contains(['\\', ':', '?', '#', '%', '<', '>', '"', '|', '*'])
                && !part.chars().any(char::is_control)
        })
}

pub(super) fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((drive, _)) if drive.as_bytes().get(1..) == Some(b":") => &path[..3],
        Some((parent, _)) => parent,
        None => "",
    }
}

pub(super) fn join(base: &str, path: &str) -> String {
    if base.is_empty() || base.ends_with('/') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

pub(super) fn slug(name: &str) -> bool {
    relative(name) && !name.contains('/')
}

pub(super) fn card_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source<'a> {
    Config(&'a str),
    Route(&'a str, &'a str),
    Method(&'a str),
    Writing(&'a str),
}

impl<'a> Source<'a> {
    pub(super) fn of(path: &'a str) -> Option<Self> {
        let (directory, name) = (parent(path), path.rsplit('/').next()?);
        if name == "harness.toml" {
            return Some(Self::Config(directory));
        }
        let parts: Vec<_> = path.split('/').collect();
        let root = |offset: usize| {
            let tail = parts[parts.len() - offset..].join("/");
            let prefix = &path[..path.len() - tail.len()];
            // Keep the leading slash or drive root for environment files.
            if prefix == "/" || prefix.as_bytes().get(1..) == Some(b":/") {
                prefix
            } else {
                prefix.trim_end_matches('/')
            }
        };
        match parts.as_slice() {
            [.., "route", route, "route.yaml"] if slug(route) => Some(Self::Route(root(3), route)),
            [.., "cards", _, _] if name.ends_with(".md") => Some(Self::Writing(root(3))),
            [.., "route", _, "card" | "map" | "finding", _] if name.ends_with(".md") => {
                Some(Self::Method(root(4)))
            }
            [.., "src", _] if name.ends_with(".md") => Some(Self::Method(root(2))),
            [dirs @ .., _] if name.ends_with(".md") => dirs
                .iter()
                .rposition(|part| *part == "pool")
                .map(|index| Self::Method(root(parts.len() - index))),
            _ => None,
        }
    }

    pub(super) fn root(self) -> &'a str {
        match self {
            Self::Config(root)
            | Self::Route(root, _)
            | Self::Method(root)
            | Self::Writing(root) => root,
        }
    }

    pub(super) fn evidence_bases(self, environment: bool) -> Vec<&'a str> {
        let root = self.root();
        let base = parent(root);
        let mut bases = vec![base];
        if matches!(self, Self::Writing(_)) && parent(base) != base {
            bases.push(parent(base));
        }
        bases.retain(|base| !base.is_empty() || !environment);
        bases
    }
}

#[derive(Deserialize)]
pub(super) struct Index {
    format: String,
    version: u32,
    pub generation: String,
    #[serde(default)]
    pub evidence: Vec<Node>,
}

#[derive(Deserialize)]
pub(super) struct Node {
    pub id: String,
    pub path: Option<String>,
    kind: String,
}

impl Index {
    pub(super) fn parse(text: &str) -> Result<Self> {
        let index: Self = serde_json::from_str(text)?;
        ensure!(
            index.format == "fuzukue-literature"
                && index.version == 1
                && index.generation.len() == 32
                && index.generation.bytes().all(|b| b.is_ascii_hexdigit())
                && index.evidence.len() <= 20_000
                && index
                    .evidence
                    .windows(2)
                    .all(|rows| rows[0].id < rows[1].id),
            "Invalid literature evidence index"
        );
        Ok(index)
    }

    pub(super) fn by_path(&self, base: &str, path: &str, id: &str) -> Option<usize> {
        self.evidence.iter().position(|node| {
            node.id.split_once(':').is_some_and(|(_, key)| key == id)
                && node.imported_path(base).as_deref() == Some(path)
        })
    }

    pub(super) fn by_id(&self, id: &str) -> Option<usize> {
        self.evidence
            .binary_search_by(|node| node.id.as_str().cmp(id))
            .ok()
    }

    pub(super) fn sidecar(&self, manifest: &str, ordinal: usize) -> Option<String> {
        let stem = manifest.strip_suffix(INDEX_SUFFIX)?;
        Some(format!(
            "{stem}.literature-{}/evidence-{ordinal}.json",
            self.generation
        ))
    }
}

impl Node {
    pub(super) fn imported_path(&self, base: &str) -> Option<String> {
        let path = self.path.as_deref().filter(|path| relative(path))?;
        let full = join(base, path);
        match (Source::of(&full)?, self.kind.as_str()) {
            (Source::Method(_), "method") | (Source::Writing(_), "writing") => Some(full),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Links {
    id: String,
    generation: String,
    pub links: Vec<Link>,
    pub incoming: Vec<Link>,
}

#[derive(Deserialize)]
pub(super) struct Link {
    pub id: String,
    pub status: Status,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Status {
    Current,
    Changed,
    Unanchored,
    Unknown,
    Unsupported,
    Missing,
    Ambiguous,
}

impl Status {
    pub(super) fn key(&self) -> &'static str {
        match self {
            Self::Current => "literature-evidence-current",
            Self::Changed => "literature-evidence-changed",
            Self::Unanchored => "literature-evidence-unanchored",
            Self::Unknown => "literature-evidence-unknown",
            Self::Unsupported => "literature-evidence-unsupported",
            Self::Missing => "literature-evidence-missing",
            Self::Ambiguous => "literature-evidence-ambiguous",
        }
    }
}

impl Links {
    pub(super) fn parse(text: &str, index: &Index, ordinal: usize) -> Result<Self> {
        let node = index
            .evidence
            .get(ordinal)
            .context("Missing evidence node")?;
        let links: Self = serde_json::from_str(text)?;
        ensure!(
            links.id == node.id && links.generation == index.generation,
            "Mismatched literature evidence generation or node"
        );
        Ok(links)
    }
}

#[derive(Deserialize)]
pub(super) struct RecordedRun {
    id: String,
    pub exit: i32,
    pub date: String,
}

impl RecordedRun {
    pub(super) fn parse(text: &str, id: &str) -> Result<Self> {
        let record: Self = serde_json::from_str(text)?;
        ensure!(record.id == id, "Mismatched run record ID");
        Ok(record)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edition {
    Full,
    RouteOnly,
}

impl Edition {
    pub(super) fn configured(text: &str) -> Result<Self> {
        let config: toml::Table = toml::from_str(text)?;
        match config.get("reader") {
            None => Ok(Self::RouteOnly),
            Some(reader) => {
                let reader = reader
                    .as_table()
                    .context("Invalid [reader] configuration")?;
                Ok(if reader.contains_key("translation") {
                    Self::Full
                } else {
                    Self::RouteOnly
                })
            }
        }
    }

    pub(super) fn directory(self, route: &str) -> String {
        let suffix = match self {
            Self::Full => "reader",
            Self::RouteOnly => "route-only",
        };
        format!("out/{route}-{suffix}")
    }
}
