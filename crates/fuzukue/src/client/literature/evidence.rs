use super::*;
use fuzukue_server_protocol::LiteratureReviewTodo;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
pub(super) struct Node {
    pub id: String,
    title: Option<String>,
    pub kind: KindLabel,
    pub entry: Option<usize>,
    pub path: Option<String>,
    pub route: Option<String>,
    pub review: Option<Reason>,
    #[serde(default)]
    pub impacted: bool,
}

impl Node {
    pub fn title(&self) -> &str {
        self.title.as_deref().expect("validated evidence title")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum KindLabel {
    Writing,
    Method,
    Section,
    Point,
    Claim,
    Record,
    Search,
    Source,
    Ambiguous,
    Fingerprint,
}

impl KindLabel {
    pub fn key(self) -> &'static str {
        match self {
            Self::Writing => "literature-evidence-writing",
            Self::Method => "literature-evidence-method",
            Self::Section => "literature-evidence-section",
            Self::Point => "literature-evidence-point",
            Self::Claim => "literature-claims",
            Self::Record => "literature-records",
            Self::Search => "literature-evidence-search",
            Self::Source => "literature-sources",
            Self::Ambiguous => "literature-evidence-ambiguous",
            Self::Fingerprint => "literature-evidence-fingerprint",
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Reason {
    Unread,
    Stale,
    Findings,
    Pass,
}

impl Reason {
    pub fn key(self) -> &'static str {
        match self {
            Self::Unread => review_key(None),
            Self::Stale => review_key(Some(Review::Stale)),
            Self::Findings => review_key(Some(Review::Findings)),
            Self::Pass => review_key(Some(Review::Pass)),
        }
    }

    pub fn candidate(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Unread => Some(("unread", self.key())),
            Self::Stale => Some(("stale", "literature-evidence-research")),
            Self::Findings => Some(("findings", self.key())),
            Self::Pass => None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Links {
    pub links: Vec<Link>,
    pub incoming: Vec<Link>,
}

#[derive(Deserialize)]
pub(super) struct Link {
    pub id: String,
    pub status: Status,
}

#[derive(Deserialize)]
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
    pub fn key(&self) -> &'static str {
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

pub(super) fn resolve_titles(index: &mut Manifest) -> Result<()> {
    ensure!(
        index.evidence.len() <= ENTRY_LIMIT,
        "Too many evidence nodes"
    );
    ensure!(
        index
            .evidence
            .windows(2)
            .all(|pair| pair[0].id < pair[1].id),
        "Unordered evidence index"
    );
    let mut entries = HashSet::new();
    for node in &mut index.evidence {
        let (namespace, id) = node
            .id
            .split_once(':')
            .filter(|_| valid_id(&node.id))
            .ok_or_else(|| anyhow::anyhow!("Invalid evidence node"))?;
        if let Some(ordinal) = node.entry {
            let kind = match node.kind {
                KindLabel::Claim => Kind::Claim,
                KindLabel::Record => Kind::Record,
                KindLabel::Source => Kind::Source,
                _ => anyhow::bail!("Invalid evidence entry kind"),
            };
            let entry = index
                .entries
                .get(ordinal)
                .filter(|entry| entry.kind == kind && id == entry.id)
                .ok_or_else(|| anyhow::anyhow!("Invalid evidence entry"))?;
            ensure!(entries.insert(ordinal), "Duplicate evidence entry");
            if node.title.is_none() {
                ensure!(
                    namespace.len() <= 48
                        && namespace
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphabetic)
                        && namespace
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                        && id.len() <= 200
                        && !id
                            .chars()
                            .any(|c| c.is_whitespace() || matches!(c, ':' | '/' | '\\'))
                        && node.path.is_none()
                        && node.route.is_none()
                        && !entry.title.is_empty()
                        && entry.title.len() <= 512
                        && !entry.title.chars().any(|c| c < ' ')
                        && (entry.title == entry.id
                            || !entry.title.split_whitespace().any(|part| {
                                part.starts_with(['/', '~', '\\'])
                                    || part.contains(":\\")
                                    || part.contains(":/")
                            })),
                    "Invalid compact evidence entry"
                );
                node.title = Some(entry.title.clone());
            }
        }
        ensure!(
            node.title.as_ref().is_some_and(|title| title.len() <= 512),
            "Invalid evidence title"
        );
    }
    Ok(())
}

impl Location {
    pub(super) fn evidence(&self, generation: &str, index: usize) -> DocumentLocator {
        self.at(&format!(
            "{}.literature-{generation}/evidence-{index}.json",
            self.project
        ))
    }

    pub(super) fn imported(&self, path: &str, kind: KindLabel) -> Option<DocumentLocator> {
        if !relative(path) || !path.ends_with(".md") {
            return None;
        }
        let (first, path_after_first) = path.split_once('/')?;
        if first.eq_ignore_ascii_case(&self.project) {
            return None;
        }
        let parts: Vec<_> = path_after_first.split('/').collect();
        let supported = match (kind, parts.as_slice()) {
            (KindLabel::Writing, [.., "cards", _, _]) => true,
            (
                KindLabel::Method,
                [.., "src", _] | [.., "route", _, "card" | "map" | "finding", _],
            ) => true,
            (KindLabel::Method, [dirs @ .., _]) => dirs.contains(&"pool"),
            _ => false,
        };
        supported.then(|| self.at(path))
    }
}

pub(super) fn candidate(
    file: &DocumentFile,
    node: &Node,
    reason: &str,
    text: String,
) -> LiteratureReviewTodo {
    let mut digest = Sha256::new();
    for part in [
        file.locator.toryo_id.as_str(),
        file.locator.root_id.as_str(),
        file.locator.relative_path.as_str(),
        node.id.as_str(),
        reason,
    ] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    LiteratureReviewTodo {
        key: format!("{:x}", digest.finalize()),
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn literature_compact_titles_match_v1_and_require_matching_entries() {
        let title = "巡回図書館の利用";
        let mut data = json!({
            "format": "fuzukue-literature", "version": 1,
            "generation": "a".repeat(32), "title": "Lantern",
            "entries": [
                {"id": "reader", "kind": "claim", "title": title, "class": "gap"},
                {"id": "reader", "kind": "record", "title": "記録"},
                {"id": "other", "kind": "claim", "title": "別の主張", "class": "gap"},
            ],
            "evidence": [{"id": "lit:reader", "kind": "claim", "entry": 0, "review": "unread"}]
        });
        let compact = Manifest::parse(&data.to_string()).unwrap();
        data["evidence"][0]["title"] = json!(title);
        let full = Manifest::parse(&data.to_string()).unwrap();
        let file = DocumentFile {
            id: "index".into(),
            locator: DocumentLocator {
                toryo_id: "local".into(),
                root_id: "root".into(),
                relative_path: "Lantern.fuzukue-literature.json".into(),
            },
        };
        let todo = |node: &Node| candidate(&file, node, "unread", node.title().to_owned());
        let compact = todo(&compact.evidence[0]);
        let full = todo(&full.evidence[0]);
        assert_eq!((compact.key, compact.text), (full.key, full.text));

        data["evidence"][0]["title"] = json!("Authored legacy title");
        let old = Manifest::parse(&data.to_string()).unwrap();
        assert_eq!(old.evidence[0].title(), "Authored legacy title");

        let parse_node = |node| {
            let mut data = data.clone();
            data["evidence"][0] = node;
            Manifest::parse(&data.to_string())
        };
        for node in [
            json!({"id": "lit:reader", "kind": "claim"}),
            json!({"id": ":reader", "kind": "claim", "entry": 0}),
            json!({"id": "lit:reader", "kind": "claim", "entry": 9}),
            json!({"id": "lit:reader", "kind": "claim", "entry": 1}),
            json!({"id": "lit:reader", "kind": "claim", "entry": 2}),
            json!({"id": "lit:reader", "kind": "search", "entry": 0}),
            json!({"id": "lit:reader", "kind": "claim", "entry": 0, "route": "main"}),
        ] {
            assert!(parse_node(node.clone()).is_err(), "{node}");
        }
        assert!(parse_node(json!({"id": "lit:query", "kind": "search", "title": "query"})).is_ok());
    }

    #[test]
    fn literature_imported_locations_stay_in_the_workspace_and_card_layout() {
        let location = Location::new(&DocumentLocator {
            toryo_id: "local".into(),
            root_id: "workspace".into(),
            relative_path: "research/Lantern.fuzukue-literature.json".into(),
        })
        .unwrap();
        let card = location
            .imported(
                "Books/Demo/Manuscript/cards/book/chapter.md",
                KindLabel::Writing,
            )
            .unwrap();
        assert_eq!(card.root_id, "workspace");
        assert_eq!(
            card.relative_path,
            "research/Books/Demo/Manuscript/cards/book/chapter.md"
        );
        for path in [
            "../Manuscript/cards/book/chapter.md",
            "Manuscript/cards/../chapter.md",
            "/Manuscript/cards/book/chapter.md",
            "Manuscript/cards/book/chapter.html",
            "Lantern/cards/book/chapter.md",
            "Lantern/Books/Manuscript/cards/book/chapter.md",
            "Books/.hidden/Manuscript/cards/book/chapter.md",
            "Books/Manuscript/cards/book/deep/chapter.md",
            "cards/book/chapter.md",
            "Manuscript/src/chapter.md",
        ] {
            assert!(
                location.imported(path, KindLabel::Writing).is_none(),
                "{path}"
            );
        }
        assert!(location
            .imported("Method/route/test/finding/f.md", KindLabel::Method)
            .is_some());
        assert!(location
            .imported(
                "Books/Demo/Method/route/test/finding/f.md",
                KindLabel::Method
            )
            .is_some());
        assert!(location
            .imported(
                "Books/Demo/Method/route/test/output/f.md",
                KindLabel::Method
            )
            .is_none());
        assert!(location
            .imported("Books/Demo/Method/src/deep/f.md", KindLabel::Method)
            .is_none());
    }

    #[test]
    fn literature_review_keys_are_stable_across_labels_and_scoped_to_the_index_and_reason() {
        let node: Node =
            serde_json::from_str(r#"{"id":"lit:reader","title":"Reader","kind":"claim"}"#).unwrap();
        let mut file = DocumentFile {
            id: "index".into(),
            locator: DocumentLocator {
                toryo_id: "local".into(),
                root_id: "root".into(),
                relative_path: "Lantern.fuzukue-literature.json".into(),
            },
        };
        let key = candidate(&file, &node, "stale", "Review".into()).key;
        assert_eq!(key, candidate(&file, &node, "stale", "再調査".into()).key);
        assert_ne!(
            key,
            candidate(&file, &node, "findings", "Review".into()).key
        );
        file.locator.relative_path = "Other.fuzukue-literature.json".into();
        assert_ne!(key, candidate(&file, &node, "stale", "Review".into()).key);
    }
}
