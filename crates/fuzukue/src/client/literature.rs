mod navigation;
mod evidence;
mod passage;
mod reading;
mod view;
#[cfg(all(test, unix))]
mod transport_tests;
#[cfg(all(test, unix))]
mod smoke;

use std::{collections::HashSet, future::Future, net::SocketAddr, time::Duration};

use anyhow::{ensure, Result};
use fuzukue_server_protocol::{
    DocumentLocator, Request, Response, ENVIRONMENT_DOCUMENT_ROOT, MAX_DOCUMENT_VIEW_BYTES,
};
use serde::Deserialize;

use super::document_content::DocumentFile;
pub(super) use reading::Reading;
pub(super) use view::Literature;

const SUFFIX: &str = ".fuzukue-literature.json";
const DETAIL_LIMIT: usize = 512 * 1024;
const ENTRY_LIMIT: usize = 20_000;
const BUCKET: usize = 100;

pub(super) fn is_index(path: &str) -> bool {
    path.ends_with(SUFFIX)
}

fn relative(path: &str) -> bool {
    path.len() <= 1024
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with([' ', '.'])
                && !part.contains(['\\', ':', '?', '#', '%', '<', '>', '"', '|', '*'])
                && !part.chars().any(char::is_control)
        })
}

struct Location {
    base: String,
    project: String,
    locator: DocumentLocator,
}

impl Location {
    fn new(locator: &DocumentLocator) -> Result<Self> {
        let path = &locator.relative_path;
        if locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
            ensure!(
                path.strip_prefix('/').is_some_and(|path| relative(path) && path.contains('/')),
                "A canonical Unix path in an environment folder is required"
            );
        } else {
            ensure!(relative(path), "A workspace-relative path is required");
        }
        let (base, name) = path
            .rsplit_once('/')
            .map_or(("", path.as_str()), |parts| parts);
        let project = name
            .strip_suffix(SUFFIX)
            .filter(|name| relative(name))
            .ok_or_else(|| anyhow::anyhow!("Invalid literature index name"))?;
        Ok(Self {
            base: base.into(),
            project: project.into(),
            locator: locator.clone(),
        })
    }

    fn at(&self, name: &str) -> DocumentLocator {
        let relative_path = if self.base.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.base)
        };
        DocumentLocator {
            relative_path,
            ..self.locator.clone()
        }
    }

    fn display_path<'a>(&self, locator: &'a DocumentLocator) -> &'a str {
        if self.locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
            locator.relative_path.strip_prefix(&self.base)
                .and_then(|path| path.strip_prefix('/')).unwrap_or_default()
        } else {
            &locator.relative_path
        }
    }

    fn detail(&self, generation: &str, index: usize) -> DocumentLocator {
        self.at(&format!(
            "{}.literature-{generation}/{}/{index}.json",
            self.project,
            index / BUCKET
        ))
    }

    fn reference(&self, path: &str, target: Target) -> Option<DocumentLocator> {
        if !relative(path) {
            return None;
        }
        let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
        let valid = match target {
            Target::Claim => path.starts_with("pool/claims/") && extension == "md",
            Target::Source => path.starts_with("src/") && extension == "md",
            Target::Record => {
                path.starts_with("pool/records/") && matches!(extension.as_str(), "yaml" | "yml")
            }
            Target::Original => matches!(
                extension.as_str(),
                "pdf" | "txt" | "md" | "png" | "jpg" | "jpeg" | "gif" | "webp"
            ),
        };
        valid.then(|| self.at(&format!("{}/{path}", self.project)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Claim,
    Source,
    Record,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Class {
    Common,
    Conditional,
    Conflict,
    Single,
    Gap,
}

impl Class {
    const FILTERS: [Self; 4] = [
        Self::Common,
        Self::Conditional,
        Self::Conflict,
        Self::Single,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Common => "literature-common",
            Self::Conditional => "literature-conditional",
            Self::Conflict => "literature-conflict",
            Self::Single => "literature-single",
            Self::Gap => "literature-gaps",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Review {
    Pass,
    Findings,
    Stale,
}

fn review_key(review: Option<Review>) -> &'static str {
    match review {
        Some(Review::Pass) => "literature-pass",
        Some(Review::Findings) => "literature-findings",
        Some(Review::Stale) => "literature-stale",
        None => "literature-unreviewed",
    }
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    kind: Kind,
    title: String,
    #[serde(rename = "class")]
    class: Option<Class>,
    review: Option<Review>,
    #[serde(default)]
    search: String,
    #[serde(default)]
    tags: Vec<[usize; 2]>,
}

#[derive(Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    generation: String,
    title: String,
    entries: Vec<Entry>,
    #[serde(default)]
    maps: Vec<navigation::Descriptor>,
    #[serde(default)]
    routes: Vec<navigation::Descriptor>,
    #[serde(default)]
    facets: Vec<navigation::Facet>,
    #[serde(default)]
    evidence: Vec<evidence::Node>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

impl Manifest {
    fn parse(text: &str) -> Result<Self> {
        ensure!(text.len() <= MAX_DOCUMENT_VIEW_BYTES, "Index exceeds size limit");
        let mut index: Self = serde_json::from_str(text)?;
        ensure!(
            index.format == "fuzukue-literature" && index.version == 1,
            "Unsupported literature index"
        );
        ensure!(
            index.generation.len() == 32 && index.generation.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid generation"
        );
        ensure!(index.entries.len() <= ENTRY_LIMIT, "Too many entries");
        ensure!(
            index.entries.len() + index.maps.len() + index.routes.len() <= ENTRY_LIMIT,
            "Too many literature summaries"
        );
        for descriptors in [&index.maps, &index.routes] {
            let mut seen = HashSet::new();
            for d in descriptors {
                ensure!(valid_id(&d.id) && seen.insert(&d.id), "Invalid navigation ID");
            }
        }
        let mut seen = HashSet::new();
        for entry in &index.entries {
            ensure!(
                valid_id(&entry.id)
                    && entry.tags.iter().all(|&[f, v]| index.facets.get(f)
                        .is_some_and(|facet| v < facet.values.len()))
                    && entry.title.len() <= 2048
                    && entry.search.len() <= 3072
                    && (entry.kind == Kind::Claim) == entry.class.is_some()
                    && (entry.kind == Kind::Claim || entry.review.is_none())
                    && seen.insert((entry.kind, &entry.id)),
                "Invalid literature entry"
            );
        }
        evidence::resolve_titles(&mut index)?;
        Ok(index)
    }
}

#[derive(Deserialize)]
struct Detail {
    id: String,
    kind: Kind,
    card: Option<String>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    conditions: String,
    groups: Option<Groups>,
    #[serde(default)]
    searches: Vec<Search>,
    source_info: Option<Source>,
    record: Option<Record>,
}

impl Detail {
    fn parse(text: &str, id: &str, kind: Kind) -> Result<Self> {
        let detail: Self = serde_json::from_str(text)?;
        ensure!(
            detail.id == id && detail.kind == kind,
            "Mismatched literature detail"
        );
        ensure!(
            match kind {
                Kind::Claim => detail.groups.is_some(),
                Kind::Source => detail
                    .source_info
                    .as_ref()
                    .is_some_and(|source| source.id == id),
                Kind::Record => detail.record.as_ref().is_some_and(|record| record.id == id),
            },
            "Missing literature detail"
        );
        Ok(detail)
    }
}

#[derive(Deserialize)]
struct Groups {
    supports: Vec<Record>,
    against: Vec<Record>,
    null: Vec<Record>,
    context: Vec<Record>,
}

#[derive(Deserialize)]
struct Search {
    id: String,
    date: String,
    hits: String,
    screened: String,
}

#[derive(Deserialize)]
struct Source {
    id: String,
    title: String,
    card: Option<String>,
    originals: Vec<String>,
    depth: String,
    license: String,
    terms_url: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Record {
    id: String,
    file: Option<String>,
    source: String,
    source_info: Option<Source>,
    loc: String,
    about: String,
    direction: String,
    conditions: String,
    group_conditions: String,
    missing: bool,
}

#[derive(Clone, Copy)]
enum Target {
    Claim,
    Source,
    Record,
    Original,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Browse {
    Claims,
    Gaps,
    Sources,
    Records,
}

impl Browse {
    const ALL: [Self; 4] = [Self::Claims, Self::Gaps, Self::Sources, Self::Records];

    fn key(self) -> &'static str {
        match self {
            Self::Claims => "literature-claims",
            Self::Gaps => "literature-gaps",
            Self::Sources => "literature-sources",
            Self::Records => "literature-records",
        }
    }

    fn for_entry(entry: &Entry) -> Self {
        match entry.kind {
            Kind::Claim if entry.class == Some(Class::Gap) => Self::Gaps,
            Kind::Claim => Self::Claims,
            Kind::Source => Self::Sources,
            Kind::Record => Self::Records,
        }
    }
}

fn normalize(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn matches_query(text: &str, query: &str) -> bool {
    query.split_whitespace().all(|word| text.contains(word))
}

async fn manifest(address: SocketAddr, file: &DocumentFile) -> Result<(Location, Manifest)> {
    let location = Location::new(&file.locator)?;
    ensure!(resolve(address, file.locator.clone()).await? == *file, "Index moved");
    let data = file
        .read_bounded_text(address, MAX_DOCUMENT_VIEW_BYTES)
        .await?;
    if file.locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
        revalidate(address, file).await?;
    }
    Ok((location, Manifest::parse(&data.text)?))
}

async fn detail(
    address: SocketAddr,
    locator: DocumentLocator,
    id: &str,
    kind: Kind,
) -> Result<Detail> {
    let file = resolve(address, locator).await?;
    let data = file.read_bounded_text(address, DETAIL_LIMIT).await?;
    if file.locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
        revalidate(address, &file).await?;
    }
    Detail::parse(&data.text, id, kind)
}

async fn resolve(address: SocketAddr, locator: DocumentLocator) -> Result<DocumentFile> {
    let file = DocumentFile::resolve(address, locator).await?;
    revalidate(address, &file).await?;
    Ok(file)
}

async fn revalidate(address: SocketAddr, file: &DocumentFile) -> Result<()> {
    // The listing routes by host. Check the entire registered locator before using the ID.
    let response = super::wire::command(
        address,
        &Request::GetDocument {
            document_id: file.id.clone(),
        },
    )
    .await?;
    ensure!(
        matches!(response, Response::Document { document }
        if document.id == file.id && document.locator == file.locator),
        "Document location changed"
    );
    Ok(())
}

async fn timely<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    smol::future::race(work, async {
        smol::Timer::after(Duration::from_secs(30)).await;
        anyhow::bail!("Literature request timed out")
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literature_paths_stay_in_the_manifest_workspace_and_project() {
        let root = DocumentLocator {
            toryo_id: "fixture".into(),
            root_id: "workspace".into(),
            relative_path: "Shelf/Library.fuzukue-literature.json".into(),
        };
        let location = Location::new(&root).unwrap();
        assert_eq!(
            location.detail("abcd", 123).relative_path,
            "Shelf/Library.literature-abcd/1/123.json"
        );
        assert_eq!(
            location
                .reference("src/図書.md", Target::Source)
                .unwrap()
                .relative_path,
            "Shelf/Library/src/図書.md"
        );
        for path in [
            "../outside.pdf",
            "src/../other.md",
            "src/.hidden.md",
            "C:/a.pdf",
            "src//a.md",
            "src/%2e%2e/a.md",
            "src/a.html",
            "src\\a.md",
        ] {
            assert!(
                location.reference(path, Target::Original).is_none(),
                "{path}"
            );
        }
        assert!(location.reference("src/図書.md", Target::Claim).is_none());
        assert!(Location::new(&DocumentLocator {
            root_id: ENVIRONMENT_DOCUMENT_ROOT.into(),
            ..root
        })
        .is_err());
    }

    #[test]
    fn literature_environment_paths_stay_under_the_selected_parent() {
        let mut locator = DocumentLocator {
            toryo_id: "mac-fixture".into(),
            root_id: ENVIRONMENT_DOCUMENT_ROOT.into(),
            relative_path: "/fixture/研究 資料/Lantern Library.fuzukue-literature.json".into(),
        };
        let location = Location::new(&locator).unwrap();
        let reference = location.reference("src/図書.md", Target::Source).unwrap();
        assert_eq!(reference.toryo_id, locator.toryo_id);
        assert_eq!(reference.root_id, locator.root_id);
        assert_eq!(reference.relative_path, "/fixture/研究 資料/Lantern Library/src/図書.md");
        assert_eq!(location.display_path(&reference), "Lantern Library/src/図書.md");
        for (path, kind) in [
            ("方法 Notes/pool/図書.md", evidence::KindLabel::Method),
            ("原稿 Notes/cards/章/図書.md", evidence::KindLabel::Writing),
        ] {
            let card = location.imported(path, kind).unwrap();
            assert_eq!(card.relative_path, format!("/fixture/研究 資料/{path}"));
            assert!(location.imported(&format!("../{path}"), kind).is_none());
            assert!(location.imported(&format!("/{path}"), kind).is_none());
        }
        for path in [
            "fixture/Library", "/Library", "//host/share/Library", "C:/Library",
            r"\\host\share\Library", "/fixture//Library", "/fixture/./Library",
            "/fixture/../Library", "/fixture/%2e%2e/Library", "/fixture/.hidden/Library",
            "/fixture/C:/Library", "/fixture/\u{0000}Library",
        ] {
            locator.relative_path = format!("{path}{SUFFIX}");
            assert!(Location::new(&locator).is_err(), "{path:?}");
        }
        locator.root_id = "workspace".into();
        locator.relative_path = format!("/fixture/Library{SUFFIX}");
        assert!(Location::new(&locator).is_err());
    }

    #[test]
    fn literature_search_and_gaps_are_independent_of_review() {
        assert!(matches_query(
            &normalize("巡回図書館　ＢＯＯＫ A"),
            &normalize("図書 館 book")
        ));
        assert!(!matches_query(&normalize("巡回図書館"), &normalize("書店")));
        let entry: Entry = serde_json::from_str(
            r#"{"id":"a","title":"図書館","kind":"claim","class":"gap","review":"pass"}"#,
        )
        .unwrap();
        assert_eq!(Browse::for_entry(&entry), Browse::Gaps);
        assert_eq!(entry.review, Some(Review::Pass));
    }

    #[test]
    fn literature_rejects_unsupported_and_mismatched_data() {
        let text = r#"{"format":"fuzukue-literature","version":1,"generation":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","title":"Test","entries":[]}"#;
        assert!(Manifest::parse(text).is_ok());
        assert!(Manifest::parse(&text.replace(":1", ":2")).is_err());
        assert!(Manifest::parse(&text.replace("aaaa", "../a")).is_err());
        assert!(Detail::parse(r#"{"id":"a","kind":"claim"}"#, "a", Kind::Claim).is_err());
        assert!(Detail::parse(
            r#"{"id":"a","kind":"record","record":{"id":"b"}}"#,
            "a",
            Kind::Record
        )
        .is_err());
    }

    #[test]
    fn literature_comparison_preserves_membership_and_missing_data() {
        let detail = Detail::parse(
            r#"{
            "id":"c", "kind":"claim", "conditions":"weekends", "groups":{
                "supports":[{"id":"r","loc":"p. 4","conditions":"rain"}],
                "against":[{"id":"s","group_conditions":"weekdays"}],
                "null":[{"id":"s"}],
                "context":[{"id":"t","missing":true}]
            }
        }"#,
            "c",
            Kind::Claim,
        )
        .unwrap();
        let groups = detail.groups.unwrap();
        assert_eq!(detail.conditions, "weekends");
        assert_eq!(groups.supports[0].loc, "p. 4");
        assert_eq!(groups.supports[0].conditions, "rain");
        assert_eq!(groups.against[0].group_conditions, "weekdays");
        assert!(groups.against[0].loc.is_empty());
        assert_eq!(groups.null[0].id, groups.against[0].id);
        assert!(groups.context[0].missing);
    }
}
