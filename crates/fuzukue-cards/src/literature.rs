//! Compare selection decisions with saved acquisition ledgers, without writes.
//! An identical file in another library never supplies a decision or a source.

use std::collections::{btree_map, BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{anyhow, ensure, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::workspace_paths::resolve;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    schema: u32,
    libraries: BTreeMap<String, PathBuf>,
    items: Vec<Item>,
    #[serde(default)]
    decisions: Vec<Saved>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    library: String,
    item: String,
    criteria: String,
    #[serde(default)]
    consumers: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    library: String,
    item: String,
    decision: Decision,
    evidence_sha256: Option<String>,
    criteria_sha256: Option<String>,
    source_sha256: Option<String>,
    terms_sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Include,
    Exclude,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    NoDecision,
    MissingBasis,
    EvidenceUnavailable,
    LedgerMismatch,
    EvidenceChanged,
    CriteriaChanged,
    SourceChanged,
    TermsChanged,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub items: Vec<Assessment>,
}

#[derive(Debug, Serialize)]
pub struct Assessment {
    pub library: String,
    pub item: String,
    pub consumers: Vec<String>,
    /// Only a decision valid for the current evidence and criteria is exposed.
    pub decision: Option<Decision>,
    pub reasons: Vec<Reason>,
    pub evidence_sha256: Option<String>,
    pub criteria_sha256: String,
    pub source_sha256: Option<String>,
    pub terms_sha256: Option<String>,
    /// Identifies the item and exact inputs seen before a human decision.
    pub review_id: Option<String>,
}

/// The entire teaching export. Keep ledger entries and reviews private.
#[derive(Debug, Serialize)]
pub struct Citation {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terms_url: Option<String>,
}

// Existing ledgers contain more fields. Never infer a source from an entry's
// title, candidate locations, acquisition attempts or local path.
#[derive(Deserialize)]
struct Ledger {
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    key: String,
    status: String,
    acquired: Option<Acquired>,
}

#[derive(Deserialize)]
struct Acquired {
    file: PathBuf,
    sha256: String,
    source: Option<String>,
    license: Option<String>,
    terms_url: Option<String>,
}

struct Library {
    project: PathBuf,
    entries: BTreeMap<String, Option<Acquired>>,
}

fn read_plan(root: &Path, path: &Path) -> Result<String> {
    let path = resolve(root, root, path)?;
    ensure!(path.is_file(), "expected a TOML file at {}", path.display());
    fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))
}

type Open<'a> = dyn FnMut(&Path, &Path) -> Result<Option<Box<dyn Read>>> + 'a;

fn local_files(root: &Path) -> impl FnMut(&Path, &Path) -> Result<Option<Box<dyn Read>>> + '_ {
    move |dir, file| {
        let project = resolve(root, root, dir)?;
        let path = resolve(root, root, &dir.join(file))?;
        ensure!(
            path.starts_with(project.join("references")),
            "file outside library references"
        );
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(path.is_file(), "expected a regular file");
        Ok(Some(Box::new(fs::File::open(path)?) as Box<dyn Read>))
    }
}

fn fingerprint(fields: impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&fields)?)
    ))
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    // The full TOML error quotes the offending line, possibly a private note.
    toml::from_str(text).map_err(|error| {
        let line = error.span().map_or(1, |span| {
            1 + text.as_bytes()[..span.start]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
        });
        anyhow!("invalid TOML at line {line}")
    })
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Plan {
    fn read(text: &str) -> Result<Self> {
        let plan: Self = parse(text).context("invalid selection plan")?;
        ensure!(
            plan.schema == 1,
            "unsupported selection schema {}",
            plan.schema
        );
        let mut keys = BTreeSet::new();
        for item in &plan.items {
            ensure!(
                !item.library.trim().is_empty() && !item.item.trim().is_empty(),
                "empty library or item ID"
            );
            ensure!(
                plan.libraries.contains_key(&item.library),
                "unknown library {}",
                item.library
            );
            ensure!(!item.criteria.trim().is_empty(), "empty selection criteria");
            ensure!(
                keys.insert((&item.library, &item.item)),
                "duplicate selection item"
            );
        }
        Ok(plan)
    }

    fn saved(&self) -> Result<BTreeMap<(&str, &str), &Saved>> {
        let mut saved = BTreeMap::new();
        for row in &self.decisions {
            ensure!(
                [
                    &row.evidence_sha256,
                    &row.criteria_sha256,
                    &row.source_sha256,
                    &row.terms_sha256
                ]
                .into_iter()
                .all(|value| value.as_deref().is_none_or(valid_hash)),
                "invalid saved SHA-256"
            );
            let key = (row.library.as_str(), row.item.as_str());
            ensure!(
                saved.insert(key, row).is_none(),
                "duplicate selection decision"
            );
        }
        Ok(saved)
    }

    fn library(&self, id: &str, open: &mut Open<'_>) -> Result<Library> {
        let dir = &self.libraries[id];
        ensure!(
            dir.is_relative() && !dir.as_os_str().is_empty(),
            "expected a relative library directory"
        );
        let project = dir.clone();
        let mut entries = BTreeMap::new();
        // An offline library leaves just its own items unavailable.
        let Some(mut file) = open(dir, Path::new("references/ledger.toml"))? else {
            return Ok(Library { project, entries });
        };
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let ledger: Ledger =
            parse(&text).with_context(|| format!("invalid ledger in library {id}"))?;
        for entry in ledger.entries {
            let acquired = entry.acquired.filter(|_| entry.status == "acquired");
            ensure!(
                entries.insert(entry.key, acquired).is_none(),
                "duplicate entry in library {id}"
            );
        }
        Ok(Library { project, entries })
    }
}

impl Library {
    fn acquired(&self, item: &str) -> Option<&Acquired> {
        self.entries.get(item)?.as_ref()
    }

    fn file_hash(&self, acquired: &Acquired, open: &mut Open<'_>) -> Result<Option<String>> {
        ensure!(valid_hash(&acquired.sha256), "invalid ledger SHA-256");
        ensure!(
            acquired.file.starts_with("references")
                && acquired.file.components().all(|c| matches!(
                    c,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )),
            "acquired file must be under references"
        );
        let Some(mut file) = open(&self.project, &acquired.file)? else {
            return Ok(None);
        };
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        Ok(Some(format!("{:x}", hash.finalize())))
    }

    fn assess(
        &self,
        item: &Item,
        saved: Option<&Saved>,
        open: &mut Open<'_>,
    ) -> Result<Assessment> {
        let mut reasons = Vec::new();
        let criteria_sha256 = format!("{:x}", Sha256::digest(item.criteria.as_bytes()));
        let acquired = self.acquired(&item.item);
        let evidence_sha256 = match acquired {
            Some(record) => self.file_hash(record, open)?,
            None => None,
        };
        // A modified file cannot be the basis of a new decision until the
        // acquisition ledger identifies the same edition.
        let evidence_sha256 = match (acquired, evidence_sha256) {
            (Some(record), Some(hash)) if record.sha256 == hash => Some(hash),
            (Some(_), Some(_)) => {
                reasons.push(Reason::LedgerMismatch);
                None
            }
            _ => {
                reasons.push(Reason::EvidenceUnavailable);
                None
            }
        };
        // Version field names separately so a missing term cannot silently
        // match an explicit term, or a source be confused with its licence.
        let source_sha256 = acquired
            .map(|r| fingerprint(("source-v1", &r.source)))
            .transpose()?;
        let terms_sha256 = acquired
            .map(|r| fingerprint(("terms-v1", &r.license, &r.terms_url)))
            .transpose()?;
        let review_id = evidence_sha256
            .as_ref()
            .map(|hash| {
                fingerprint((
                    "review-v1",
                    &item.library,
                    &item.item,
                    hash,
                    &criteria_sha256,
                    &source_sha256,
                    &terms_sha256,
                ))
            })
            .transpose()?;
        if let Some(row) = saved {
            let comparisons = [
                (
                    row.evidence_sha256.as_ref(),
                    evidence_sha256.as_ref(),
                    Reason::EvidenceChanged,
                ),
                (
                    row.criteria_sha256.as_ref(),
                    Some(&criteria_sha256),
                    Reason::CriteriaChanged,
                ),
                (
                    row.source_sha256.as_ref(),
                    source_sha256.as_ref(),
                    Reason::SourceChanged,
                ),
                (
                    row.terms_sha256.as_ref(),
                    terms_sha256.as_ref(),
                    Reason::TermsChanged,
                ),
            ];
            if comparisons.iter().any(|(old, _, _)| old.is_none()) {
                reasons.push(Reason::MissingBasis);
            }
            for (old, current, reason) in comparisons {
                if old.zip(current).is_some_and(|(a, b)| a != b) {
                    reasons.push(reason);
                }
            }
        } else {
            reasons.push(Reason::NoDecision);
        }
        Ok(Assessment {
            library: item.library.clone(),
            item: item.item.clone(),
            consumers: item.consumers.clone(),
            decision: saved.filter(|_| reasons.is_empty()).map(|row| row.decision),
            reasons,
            evidence_sha256,
            criteria_sha256,
            source_sha256,
            terms_sha256,
            review_id,
        })
    }
}

/// Read each ledger once, and hash only the files explicitly listed in the plan.
pub fn check(root: &Path, path: &Path) -> Result<Report> {
    check_with_reader(&read_plan(root, path)?, local_files(root))
}

/// The host owns access to every file. The callback receives the library
/// directory and a path under its references folder. Return None for missing
/// files, and an error for refused access or malformed input.
pub fn check_with_reader(
    text: &str,
    mut open: impl FnMut(&Path, &Path) -> Result<Option<Box<dyn Read>>>,
) -> Result<Report> {
    let plan = Plan::read(text)?;
    let saved = plan.saved()?;
    let mut libraries = BTreeMap::new();
    let mut items = Vec::new();
    for item in &plan.items {
        let key = (item.library.as_str(), item.item.as_str());
        let library = match libraries.entry(key.0) {
            btree_map::Entry::Occupied(entry) => entry.into_mut(),
            btree_map::Entry::Vacant(entry) => entry.insert(plan.library(key.0, &mut open)?),
        };
        items.push(library.assess(item, saved.get(&key).copied(), &mut open)?);
    }
    Ok(Report { items })
}

fn inspect(root: &Path, path: &Path, library: &str, id: &str) -> Result<(Library, Assessment)> {
    let plan = Plan::read(&read_plan(root, path)?)?;
    let mut open = local_files(root);
    let saved = plan.saved()?;
    let item = plan
        .items
        .iter()
        .find(|row| row.library == library && row.item == id)
        .context("unknown selection item")?;
    let collection = plan.library(library, &mut open)?;
    let row = collection.assess(item, saved.get(&(library, id)).copied(), &mut open)?;
    Ok((collection, row))
}

/// Produce one TOML decision for the reviewed inputs, without writing to disk.
pub fn decision(
    root: &Path,
    path: &Path,
    library: &str,
    id: &str,
    choice: Decision,
    review_id: &str,
) -> Result<String> {
    let (_, row) = inspect(root, path, library, id)?;
    ensure!(
        row.review_id.as_deref() == Some(review_id),
        "review unavailable or changed: run literature check again"
    );
    let entry = Saved {
        library: row.library,
        item: row.item,
        decision: choice,
        evidence_sha256: row.evidence_sha256,
        criteria_sha256: Some(row.criteria_sha256),
        source_sha256: row.source_sha256,
        terms_sha256: row.terms_sha256,
    };
    Ok(format!("[[decisions]]\n{}", toml::to_string(&entry)?))
}

/// Recheck the specified item against disk even if the caller already ran check.
pub fn cite(root: &Path, path: &Path, library: &str, id: &str) -> Result<Citation> {
    let (collection, row) = inspect(root, path, library, id)?;
    ensure!(
        row.decision == Some(Decision::Include),
        "citation requires a current include decision"
    );
    let record = collection.acquired(id).context("missing acquisition")?;
    let source = record.source.as_ref().context("missing source")?;
    // Limit copied links to a simple web address. Never copy a local path,
    // user info, query parameters or a fragment from an acquisition URL.
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^https?://[A-Za-z0-9][A-Za-z0-9.-]*(?::[0-9]+)?(?:/[^\s\\?#\p{Cc}]*)?$")
            .unwrap()
    });
    ensure!(
        LINK.is_match(source),
        "expected a citation link without credentials, query or fragment"
    );
    ensure!(
        record
            .terms_url
            .as_ref()
            .is_none_or(|url| LINK.is_match(url)),
        "invalid terms link"
    );
    Ok(Citation {
        source: source.clone(),
        license: record.license.clone().filter(|s| !s.trim().is_empty()),
        terms_url: record.terms_url.clone(),
    })
}
