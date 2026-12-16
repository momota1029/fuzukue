//! Loading, screening and review of a canonical literature harness.

pub mod cli;
mod format;
mod input;
mod inhibitor;
mod ledger;
pub use ledger::{parse_search_ids, project_summaries, validate_response};
mod lookup;
mod review;
mod workflow;
pub mod index;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};

use self::format::{python_json_mapping, space, Fingerprint, ParsedYaml};
use self::input::Input;
use crate::{card_sections, split_frontmatter};

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Schema {
    pub context: String,
    pub subject: String,
}

impl Default for Schema {
    fn default() -> Self {
        Self {
            context: "system".into(),
            subject: "intervention".into(),
        }
    }
}

#[derive(Debug)]
pub struct Metadata {
    pub path: PathBuf,
    pub fields: Mapping,
}

#[derive(Debug)]
pub struct Card {
    pub metadata: Metadata,
    pub body: String,
}

impl Card {
    pub fn sections(&self) -> impl Iterator<Item = (&str, &str)> {
        card_sections(&self.body)
    }
}

#[derive(Debug)]
pub struct StoredReview {
    pub fields: Mapping,
    pub result: String,
    pub basis: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    Gap,
    Conflict,
    Single,
    Common,
    Conditional,
}

#[derive(Debug, Serialize)]
pub struct EvidenceGroups {
    pub supports: Vec<String>,
    pub against: Vec<String>,
    pub null: Vec<String>,
    pub context: Vec<String>,
}

impl EvidenceGroups {
    fn read(fields: &Mapping) -> Result<Self> {
        Ok(Self {
            supports: references(fields, "supports", "record")?,
            against: references(fields, "against", "record")?,
            null: references(fields, "null", "record")?,
            context: references(fields, "context", "record")?,
        })
    }

    fn iter(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("supports", &self.supports),
            ("against", &self.against),
            ("null", &self.null),
            ("context", &self.context),
        ]
        .into_iter()
        .flat_map(|(group, ids)| ids.iter().map(move |id| (group, id.as_str())))
    }
}

#[derive(Debug, Serialize)]
pub struct ClaimStatus {
    pub classification: Classification,
    pub groups: EvidenceGroups,
    pub review: String,
    /// The resolved portion of the basis. Missing targets also produce diagnostics.
    pub basis: BTreeMap<String, String>,
    pub basis_complete: bool,
}

#[derive(Debug, Serialize)]
pub struct DependencyDiagnostic {
    pub path: PathBuf,
    pub owner: String,
    pub field: &'static str,
    pub target: String,
    pub code: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Summary<'a> {
    pub sources: usize,
    pub records: usize,
    pub claims: usize,
    pub searches: usize,
    pub classifications: BTreeMap<Classification, usize>,
    pub reviews: BTreeMap<&'a str, usize>,
    pub diagnostics: usize,
}

#[derive(Serialize)]
pub struct Comparison<'a> {
    pub version: u32,
    pub summary: Summary<'a>,
    pub fingerprints: &'a BTreeMap<String, String>,
    pub claims: &'a BTreeMap<String, ClaimStatus>,
    pub diagnostics: &'a [DependencyDiagnostic],
}

#[derive(Debug)]
pub struct Harness {
    pub config: toml::Value,
    pub schema: Schema,
    pub sources: BTreeMap<String, Card>,
    pub claims: BTreeMap<String, Card>,
    pub records: BTreeMap<String, Metadata>,
    pub searches: BTreeMap<String, Metadata>,
    pub search_id_files: BTreeMap<PathBuf, String>,
    pub reviews: BTreeMap<String, StoredReview>,
    pub fingerprints: BTreeMap<String, String>,
    pub statuses: BTreeMap<String, ClaimStatus>,
    pub diagnostics: Vec<DependencyDiagnostic>,
    dependencies: BTreeMap<String, BTreeSet<String>>,
}

impl Harness {
    /// Read direct canonical inputs under a local corpus root. Malformed inputs
    /// fail loading. Unresolved links appear in the returned diagnostics.
    pub fn load(root: &Path) -> Result<Self> {
        Self::load_input(&mut Input::new(root)?, &BTreeMap::new())
    }

    /// Validate only the explicit destination for a standalone download.
    /// Downloading has no dependency on existing cards, reviews or search ledgers.
    pub fn fetch_fingerprint(root: &Path) -> Result<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let text = Input::new(root)?.read(Path::new("harness.toml"))?;
        Self::parse_config(&text)?;
        Ok(Sha256::digest(text.as_bytes()).into())
    }

    fn parse_config(text: &str) -> Result<(toml::Value, Schema)> {
        let config: toml::Value = toml::from_str(text)
            .context("harness.toml: invalid TOML")?;
        let schema = config
            .get("schema")
            .cloned()
            .map(toml::Value::try_into)
            .transpose()
            .context("harness.toml: invalid schema")?
            .unwrap_or_default();
        Ok((config, schema))
    }

    fn load_input(input: &mut Input<'_>, approved: &BTreeMap<String, String>) -> Result<Self> {
        let (config, schema) = Self::parse_config(&input.read(Path::new("harness.toml"))?)?;
        let mut seen = BTreeMap::new();
        let sources = read_cards(input, "src", &mut seen)?;
        let claims = read_cards(input, "pool/claims", &mut seen)?;
        let mut records = BTreeMap::new();
        let mut searches = BTreeMap::new();
        let mut search_id_files = BTreeMap::new();
        let mut ids_hashes = BTreeMap::new();
        let mut fingerprints = BTreeMap::new();
        let mut diagnostics = Vec::new();

        for path in input.list_extensions(Path::new("pool/records"), &["yaml", "yml"])? {
            let ParsedYaml {
                value: Value::Sequence(rows),
                container_bytes,
            } = read_yaml(input, &path)?
            else {
                bail!("{}: expected a list of records", path.display());
            };
            let row_bytes = rows.len() * size_of::<Mapping>();
            for (i, row) in rows.into_iter().enumerate() {
                let (id, fields, hash) = (|| -> Result<(String, Mapping, String)> {
                    let fields = mapping(row)?;
                    let id = id_field(&fields, "id")?;
                    let src = id_field(&fields, "src")?;
                    register(&mut seen, &id, &path)?;
                    if !sources.contains_key(&src) {
                        diagnostics.push(diagnostic(&path, &id, "src", &src, "missing"));
                    }
                    let hash = filtered_hash(
                        &fields,
                        &["status", "note"],
                        None,
                        input.yaml_budget.fingerprint_scratch(),
                    )
                    .with_context(|| format!("record {id:?}"))?;
                    Ok((id, fields, hash))
                })()
                .with_context(|| format!("{}: record {}", path.display(), i + 1))?;
                fingerprints.insert(id.clone(), hash);
                records.insert(
                    id,
                    Metadata {
                        path: path.clone(),
                        fields,
                    },
                );
            }
            input
                .yaml_budget
                .release_container(container_bytes.saturating_sub(row_bytes));
        }

        for path in input.list_extensions(Path::new("search"), &["yaml", "yml"])? {
            let id = stem(&path)?;
            register(&mut seen, &id, &path)?;
            let fields = mapping(read_yaml(input, &path)?.value)
                .with_context(|| format!("{}: expected a search mapping", path.display()))?;
            let hash = search_hash(input, &fields, &mut search_id_files, &mut ids_hashes)
                .with_context(|| format!("{}: cannot fingerprint search {id:?}", path.display()))?;
            fingerprints.insert(id.clone(), hash);
            searches.insert(id, Metadata { path, fields });
        }

        let reviews = read_reviews(input)?;
        for id in reviews.keys().filter(|id| !claims.contains_key(*id)) {
            diagnostics.push(diagnostic(
                Path::new("pool/reviews.yaml"),
                id,
                "claim",
                id,
                "missing",
            ));
        }

        let mut dependencies = BTreeMap::new();
        for (id, card) in &claims {
            let (hash, inline) =
                claim_hash(card, &records, input.yaml_budget.fingerprint_scratch()).with_context(
                    || {
                        format!(
                            "{}: cannot fingerprint claim {id:?}",
                            card.metadata.path.display()
                        )
                    },
                )?;
            fingerprints.insert(id.clone(), hash);
            dependencies.insert(id.clone(), inline.into_iter().map(str::to_owned).collect::<BTreeSet<_>>());
        }

        let mut statuses = BTreeMap::new();
        for (id, card) in &claims {
            let fields = &card.metadata.fields;
            let status = (|| -> Result<ClaimStatus> {
                let groups = EvidenceGroups::read(fields)?;
                let search_ids = references(fields, "searches", "search")?;
                let ext_ids = references(fields, "ext", "card")?;
                let (mut basis, mut basis_complete) = (
                    BTreeMap::from([(id.clone(), fingerprints[id].clone())]),
                    true,
                );
                for (field, target) in groups
                    .iter()
                    .chain(
                        dependencies
                            .get(id)
                            .into_iter()
                            .flatten()
                            .map(|id| ("section", id.as_str())),
                    )
                    .chain(search_ids.iter().map(|id| ("searches", id.as_str())))
                    .chain(ext_ids.iter().map(|id| ("ext", id.as_str())))
                {
                    let expected_kind = match field {
                        "searches" => searches.contains_key(target),
                        "ext" => true,
                        _ => records.contains_key(target),
                    };
                    if let Some(hash) = fingerprints.get(target).filter(|_| expected_kind)
                        .or_else(|| (field == "ext").then(|| approved.get(target)).flatten())
                    {
                        basis.insert(target.into(), hash.clone());
                    } else {
                        let code = if target.contains(':') || seen.contains_key(target) {
                            "unsupported"
                        } else {
                            "missing"
                        };
                        diagnostics.push(diagnostic(&card.metadata.path, id, field, target, code));
                        basis_complete = false;
                    }
                }
                let review = match reviews.get(id) {
                    None => "unread",
                    Some(review) if basis_complete && review.basis == basis => &review.result,
                    Some(_) => "stale",
                };
                Ok(ClaimStatus {
                    classification: classify(fields, &groups, &schema, &records)?,
                    groups,
                    review: review.into(),
                    basis,
                    basis_complete,
                })
            })()
            .with_context(|| format!("{}: invalid claim {id:?}", card.metadata.path.display()))?;
            statuses.insert(id.clone(), status);
        }

        Ok(Self {
            config,
            schema,
            sources,
            claims,
            records,
            searches,
            search_id_files,
            reviews,
            fingerprints,
            statuses,
            diagnostics,
            dependencies,
        })
    }

    pub fn summary(&self) -> Summary<'_> {
        let mut classifications = BTreeMap::new();
        let mut reviews = BTreeMap::new();
        for status in self.statuses.values() {
            *classifications.entry(status.classification).or_default() += 1;
            *reviews.entry(status.review.as_str()).or_default() += 1;
        }
        Summary {
            sources: self.sources.len(),
            records: self.records.len(),
            claims: self.claims.len(),
            searches: self.searches.len(),
            classifications,
            reviews,
            diagnostics: self.diagnostics.len(),
        }
    }

    pub fn comparison(&self) -> Comparison<'_> {
        Comparison {
            version: 1,
            summary: self.summary(),
            fingerprints: &self.fingerprints,
            claims: &self.statuses,
            diagnostics: &self.diagnostics,
        }
    }
}

fn read_cards(
    input: &mut Input<'_>,
    folder: &str,
    seen: &mut BTreeMap<String, PathBuf>,
) -> Result<BTreeMap<String, Card>> {
    let mut cards = BTreeMap::new();
    for path in input.list(Path::new(folder), "md")? {
        let text = input.read(&path)?;
        if input.snapshot.is_some() && folder == "pool/claims" {
            ensure!(text.len() <= index::DETAIL_LIMIT, "{}: claim card exceeds the detail limit", path.display());
        }
        let card = (|| -> Result<_> {
            let (front, body) =
                split_frontmatter(&text).context("missing or incomplete YAML front matter")?;
            let fields = mapping(input.parse_yaml(front)?.value)?;
            let id = id_field(&fields, "id")?;
            ensure!(
                id == stem(&path)?,
                "card ID {id:?} does not match its filename stem"
            );
            register(seen, &id, &path)?;
            Ok((id, fields, body.to_owned()))
        })()
        .with_context(|| format!("{}: invalid card", path.display()))?;
        let (id, fields, body) = card;
        cards.insert(
            id,
            Card {
                metadata: Metadata { path, fields },
                body,
            },
        );
    }
    Ok(cards)
}

fn read_yaml(input: &mut Input<'_>, path: &Path) -> Result<ParsedYaml> {
    let text = input.read(path)?;
    input
        .parse_yaml(&text)
        .with_context(|| format!("{}: invalid YAML", path.display()))
}

fn mapping(value: Value) -> Result<Mapping> {
    match value {
        Value::Mapping(fields) => Ok(fields),
        _ => bail!("expected a YAML mapping"),
    }
}

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn id_field(fields: &Mapping, name: &str) -> Result<String> {
    let id = string(fields.get(name))
        .with_context(|| format!("expected a nonempty string in {name}"))?;
    valid_id(id)?;
    Ok(id.into())
}

fn stem(path: &Path) -> Result<String> {
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .with_context(|| format!("{}: expected a UTF-8 filename stem", path.display()))?;
    valid_id(id).with_context(|| format!("{}: invalid filename stem", path.display()))?;
    Ok(id.into())
}

fn valid_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 200
            && !matches!(id, "." | "..")
            && !id
                .chars()
                .any(|c| space(c) || c.is_control() || matches!(c, ':' | '/' | '\\')),
        "invalid ID {id:?}"
    );
    Ok(())
}

fn register(seen: &mut BTreeMap<String, PathBuf>, id: &str, path: &Path) -> Result<()> {
    if let Some(previous) = seen.insert(id.into(), path.to_owned()) {
        bail!(
            "{}: duplicate ID {id:?}, first seen in {}",
            path.display(),
            previous.display()
        );
    }
    Ok(())
}

fn references(fields: &Mapping, field: &str, key: &str) -> Result<Vec<String>> {
    let values = match fields.get(field) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Sequence(values)) => values.as_slice(),
        Some(value) => std::slice::from_ref(value),
    };
    values
        .iter()
        .map(|value| {
            let id = match value {
                Value::Mapping(entry) => string(entry.get("id").or_else(|| entry.get(key))),
                value => value.as_str(),
            }
            .with_context(|| format!("{field}: expected an ID or a mapping with id/{key}"))?;
            // Preserve qualified targets so dependency resolution can report them.
            if let Some((namespace, target)) = id.split_once(':') {
                valid_id(namespace)?;
                valid_id(target)?;
            } else {
                valid_id(id)?;
            }
            Ok(id.into())
        })
        .collect()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::String(value) => !value.is_empty(),
        Value::Sequence(value) => !value.is_empty(),
        Value::Mapping(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::Tagged(_) => true,
    }
}

fn classify(
    fields: &Mapping,
    groups: &EvidenceGroups,
    schema: &Schema,
    records: &BTreeMap<String, Metadata>,
) -> Result<Classification> {
    match fields.get("kind") {
        Some(Value::String(kind)) if kind == "gap" => return Ok(Classification::Gap),
        Some(Value::String(kind)) if kind == "claim" => {}
        None | Some(Value::Null) => {}
        _ => bail!("expected claim or gap kind"),
    }
    if groups.against.iter().any(|id| records.contains_key(id)) {
        return Ok(Classification::Conflict);
    }
    let supports = || groups.supports.iter().filter_map(|id| records.get(id));
    let mut sources = supports()
        .filter(|record| !record.fields.get("same_data_as").is_some_and(truthy))
        .filter_map(|record| string(record.fields.get("src")));
    if !sources
        .next()
        .is_some_and(|first| sources.any(|src| src != first))
    {
        return Ok(Classification::Single);
    }
    if schema.context.is_empty() {
        return Ok(Classification::Common);
    }
    let mut contexts = supports()
        .filter_map(|record| {
            record
                .fields
                .get("about")?
                .as_mapping()?
                .get(schema.context.as_str())
        })
        .filter(|value| !value.is_null());
    if contexts
        .next()
        .is_some_and(|first| contexts.any(|value| value != first))
    {
        Ok(Classification::Common)
    } else {
        Ok(Classification::Conditional)
    }
}

fn filtered_hash(
    fields: &Mapping,
    omitted: &[&str],
    ids: Option<Value>,
    scratch: usize,
) -> Result<String> {
    let entries = fields
        .iter()
        .map(|(key, value)| (key.as_str().expect("validated YAML key"), value))
        .filter(|(key, _)| !omitted.contains(key) && (ids.is_none() || *key != "_ids"))
        .chain(ids.as_ref().map(|value| ("_ids", value)));
    let mut fingerprint = Fingerprint::default();
    python_json_mapping(
        entries,
        fields.len() + usize::from(ids.is_some()),
        false,
        &mut fingerprint,
        scratch,
    )?;
    Ok(fingerprint.finish())
}

fn search_hash(
    input: &mut Input<'_>,
    fields: &Mapping,
    ids_files: &mut BTreeMap<PathBuf, String>,
    ids_hashes: &mut BTreeMap<PathBuf, String>,
) -> Result<String> {
    let ids = match fields.get("ids_file") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(path)) => {
            let path = Path::new(path);
            let hash = match ids_hashes.entry(path.to_owned()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let raw = input.read(path)?;
                    let mut lines = raw
                        .split([
                            '\r', '\n', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}',
                            '\u{2028}', '\u{2029}',
                        ])
                        .map(|line| line.trim_matches(space))
                        .filter(|line| !line.is_empty());
                    let mut fingerprint = Fingerprint::default();
                    if let Some(first) = lines.next() {
                        fingerprint.write_str(first)?;
                        for line in lines {
                            fingerprint.write_char('\n')?;
                            fingerprint.write_str(line)?;
                        }
                    }
                    ids_files.insert(path.to_owned(), raw);
                    entry.insert(fingerprint.finish())
                }
            };
            Value::String(hash.clone())
        }
        _ => bail!("ids_file must be a relative path string or null"),
    };
    filtered_hash(
        fields,
        &["note"],
        Some(ids),
        input.yaml_budget.fingerprint_scratch(),
    )
}

fn claim_hash<'a>(
    card: &'a Card,
    records: &BTreeMap<String, Metadata>,
    scratch: usize,
) -> Result<(String, BTreeSet<&'a str>)> {
    static RECORD_ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[A-Za-z0-9][A-Za-z0-9_-]{5,}").unwrap());
    let fields = &card.metadata.fields;
    let keys = [
        "kind",
        "scope",
        "supports",
        "against",
        "null",
        "relations",
        "searches",
    ];
    let context = fields.get("context").filter(|value| truthy(value));
    let selected = keys
        .into_iter()
        .map(|key| (key, fields.get(key).unwrap_or(&Value::Null)))
        .chain(context.map(|value| ("context", value)));
    let mut fingerprint = Fingerprint::default();
    python_json_mapping(
        selected,
        keys.len() + usize::from(context.is_some()),
        true,
        &mut fingerprint,
        scratch,
    )?;
    let mut first = true;
    let mut inline = BTreeSet::new();
    for (heading, body) in card.sections() {
        inline.extend(
            RECORD_ID
                .find_iter(body)
                .map(|m| m.as_str())
                .filter(|id| records.contains_key(*id)),
        );
        if heading == "注" {
            continue;
        }
        if !first {
            fingerprint.write_char('\0')?;
        }
        first = false;
        fingerprint.write_str(heading)?;
        fingerprint.write_char('\0')?;
        for (i, part) in body.split(space).filter(|s| !s.is_empty()).enumerate() {
            if i != 0 {
                fingerprint.write_char(' ')?;
            }
            fingerprint.write_str(part)?;
        }
    }
    Ok((fingerprint.finish(), inline))
}

fn read_reviews(input: &mut Input<'_>) -> Result<BTreeMap<String, StoredReview>> {
    let Some(text) = input.read_optional(Path::new("pool/reviews.yaml"))? else {
        return Ok(BTreeMap::new());
    };
    (|| {
        let ParsedYaml {
            value,
            container_bytes,
        } = input.parse_yaml(&text)?;
        let fields = mapping(value)?;
        let review_bytes = fields.len() * (size_of::<Mapping>() + size_of::<String>());
        let reviews = fields
            .into_iter()
            .map(|(id, value)| {
                let Value::String(id) = id else {
                    bail!("expected review claim ID");
                };
                valid_id(&id)?;
                let review = (|| {
                    let fields = mapping(value)?;
                    let result = string(fields.get("result"))
                        .filter(|result| !result.chars().any(char::is_control))
                        .context("expected a review result string")?
                        .into();
                    let basis = fields
                        .get("basis")
                        .and_then(Value::as_mapping)
                        .context("expected a review basis mapping")?;
                    let basis = basis
                        .iter()
                        .map(|(id, hash)| {
                            let id = id.as_str().context("expected a dependency ID")?;
                            let hash = hash
                                .as_str()
                                .filter(|hash| {
                                    hash.len() == 8
                                        && hash.bytes().all(|b| {
                                            b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                                        })
                                })
                                .with_context(|| format!("{id:?}: expected a sha8 fingerprint"))?;
                            Ok((id.into(), hash.into()))
                        })
                        .collect::<Result<_>>()?;
                    Ok::<_, anyhow::Error>(StoredReview {
                        fields,
                        result,
                        basis,
                    })
                })()
                .with_context(|| format!("invalid review {id:?}"))?;
                Ok((id, review))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        input
            .yaml_budget
            .release_container(container_bytes.saturating_sub(review_bytes));
        Ok::<_, anyhow::Error>(reviews)
    })()
    .context("pool/reviews.yaml")
}

fn diagnostic(
    path: &Path,
    owner: &str,
    field: &'static str,
    target: &str,
    code: &'static str,
) -> DependencyDiagnostic {
    DependencyDiagnostic {
        path: path.into(),
        owner: owner.into(),
        field,
        target: target.into(),
        code,
    }
}
