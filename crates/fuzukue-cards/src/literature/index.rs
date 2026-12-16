//! Offline projection of the canonical Harness into the client v1 index.
mod diagram;
pub(super) mod reading;
pub(super) mod wording;
mod entries;
mod evidence;
mod navigation;

pub(super) use diagram::map_report;
pub use evidence::{split_reference, CorpusKind};

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};

use super::input::{checked_metadata, open_directory, open_file, Kind, Snapshot};
use super::*;

const SUFFIX: &str = ".fuzukue-literature.json";
const FORMAT: &str = "fuzukue-literature";
const EXPORTER: &str = "fuzukue-cards-v1";
const PLACEHOLDER: &str = "00000000000000000000000000000000";
const CATALOG_LIMIT: usize = 4 * 1024 * 1024;
const MANIFEST_OVERFLOW: &str = "literature v1 manifest exceeds the 4 MiB size limit";
pub(super) const DETAIL_LIMIT: usize = 512 * 1024;
const ENTRY_LIMIT: usize = 20_000;
const TOTAL_LIMIT: usize = 256 * 1024 * 1024;

#[derive(Debug)]
pub struct Options {
    pub namespace: String,
    pub corpora: Vec<(CorpusKind, String, String)>,
    pub fingerprints: Vec<(String, String)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            namespace: "lit".into(),
            corpora: Vec::new(),
            fingerprints: Vec::new(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Refresh {
    pub manifest: String,
    pub generation: String,
    pub published: bool,
    /// Files with a changed payload, ignoring the generation field.
    pub changed_files: usize,
    pub written_files: usize,
    pub reused_details: usize,
    pub elapsed_ms: u128,
}

/// Resolve fingerprints in process for a trusted, explicitly selected deck.
pub type FingerprintResolver = fn(CorpusKind, &Path, &[String]) -> Result<BTreeMap<String, String>>;

#[derive(Clone, Copy)]
pub(super) struct NativeInputs<'a> {
    pub resolve: FingerprintResolver,
    pub roots: &'a BTreeMap<String, Vec<String>>,
}

pub struct Exporter {
    root: PathBuf,
    options: Options,
    last: Option<Last>,
}

struct Last {
    local: Snapshot,
    external: Snapshot,
    // Header snapshots do not cover Method code, figures and saved runs,
    // or the body of an imported Writing card. Compare their actual hashes.
    native: Option<BTreeMap<String, String>>,
    manifest: Vec<u8>,
}

impl Exporter {
    pub fn new(root: &Path, options: Options) -> Result<Self> {
        if !root.is_absolute() && root != Path::new(".") {
            ensure!(
                root.to_str().is_some_and(relative),
                "expected a scoped corpus root"
            );
        }
        let root = std::path::absolute(root)?;
        open_directory(&root).context("invalid literature corpus root")?;
        ensure!(
            root.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(relative),
            "invalid literature corpus name"
        );
        Ok(Self {
            root,
            options,
            last: None,
        })
    }

    pub fn refresh(&mut self) -> Result<Refresh> {
        self.refresh_with_resolver(None)
    }

    pub(super) fn refresh_with_resolver(
        &mut self,
        resolver: Option<NativeInputs<'_>>,
    ) -> Result<Refresh> {
        if resolver.is_some() {
            ensure!(
                !self.options.corpora.is_empty() && self.options.fingerprints.is_empty(),
                "select --method or --writing and omit --fingerprints with --native-fingerprints"
            );
        }
        let start = std::time::Instant::now();
        let base = self
            .root
            .parent()
            .context("literature corpus needs a parent directory")?;
        let name = self.root.file_name().unwrap().to_str().unwrap();
        let manifest = format!("{name}{SUFFIX}");
        let destination = base.join(&manifest);
        // A directory lock avoids creating or replacing a lock file beside the corpus.
        #[cfg(unix)]
        let _lock = {
            let dir = open_directory(base)?;
            rustix::fs::flock(&dir, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                .context("another literature export is using this parent directory")?;
            dir
        };
        let previous = Previous::load(base, &manifest)?;
        let mut observed = None;
        if let (Some(last), Some(previous)) = (&self.last, &previous) {
            if last.manifest == previous.bytes
                && last.local.matches(&self.root)?
                && last.external.matches(base)?
            {
                if let Some(inputs) = resolver {
                    observed = Some(evidence::native_hashes(
                        base,
                        &self.root,
                        &self.options,
                        inputs,
                    )?);
                }
                if observed == last.native {
                    return Ok(Refresh {
                        manifest,
                        generation: previous.generation().to_owned(),
                        published: false,
                        changed_files: 0,
                        written_files: 0,
                        reused_details: 0,
                        elapsed_ms: start.elapsed().as_millis(),
                    });
                }
            }
        }

        let mut local = Input::at(&self.root)?;
        let mut external = Input::at(base)?;
        local.snapshot = Some(Snapshot::default());
        external.snapshot = Some(Snapshot::default());
        let mut imports = evidence::Imports::load(base, &self.root, &mut external, &self.options)?;
        // Validate namespaces, directory identities and overlaps before
        // handing a path to the application.
        if let Some(resolve) = resolver {
            imports.approved = match observed {
                Some(hashes) => hashes,
                None => evidence::native_hashes(base, &self.root, &self.options, resolve)?,
            };
        }
        let namespace = &self.options.namespace;
        let harness = Harness::load_input(&mut local, &imports.approved)?;
        let (mut data, mut edition) =
            project_manifest(&harness, &mut local, namespace, &imports, name)?;
        let local = local.snapshot.take().unwrap();
        let external = external.snapshot.take().unwrap();
        let verify = || -> Result<()> {
            if let Some(resolve) = resolver {
                ensure!(
                    imports.approved
                        == evidence::native_hashes(base, &self.root, &self.options, resolve)?,
                    "external fingerprints changed during export; retry"
                );
            }
            ensure!(
                local.matches(&self.root)? && external.matches(base)?,
                "literature inputs changed during export; retry"
            );
            Ok(())
        };

        let mut bytes = encode_manifest(&mut data).context(MANIFEST_OVERFLOW)?;
        let old_generation = previous.as_ref().map(Previous::generation);
        let old_folder =
            old_generation.map(|generation| base.join(format!("{name}.literature-{generation}")));
        if let (Some(folder), Some(generation)) = (&old_folder, old_generation) {
            edition.compare(folder, generation);
        }
        let changed = edition.files.iter().filter(|file| !file.same).count();
        let same_manifest = previous.as_ref().is_some_and(|previous| {
            let mut same = data;
            same["generation"] = json!(previous.generation());
            same == previous.data
        });
        let changed_files = changed + usize::from(!same_manifest);
        if changed_files == 0 {
            verify()?;
            let previous = previous.unwrap();
            let generation = previous.generation().to_owned();
            self.last = Some(Last {
                local,
                external,
                native: resolver.map(|_| imports.approved),
                manifest: previous.bytes,
            });
            return Ok(Refresh {
                manifest,
                generation,
                published: false,
                changed_files,
                written_files: 0,
                reused_details: 0,
                elapsed_ms: start.elapsed().as_millis(),
            });
        }

        let stage = tempfile::Builder::new()
            .prefix(".literature-")
            .rand_bytes(32)
            .tempdir_in(base)?;
        let nonce = stage.path().file_name().unwrap().as_encoded_bytes();
        let generation = format!("{:x}", Sha256::digest(nonce))[..32].to_owned();
        relocate_generation(&mut bytes, &generation);
        let final_dir = base.join(format!("{name}.literature-{generation}"));
        let details = stage.path().join("details");
        fs::create_dir(&details)?;
        let mut reused_details = 0;
        let can_reuse = previous
            .as_ref()
            .is_some_and(|old| old.data["exporter"] == EXPORTER);
        let files = edition.files.len();
        for mut output in edition.files {
            let path = details.join(&output.path);
            fs::create_dir_all(path.parent().unwrap())?;
            if output.bound {
                relocate_generation(&mut output.bytes, &generation);
            } else if output.same
                && can_reuse
                && reuse(
                    &old_folder.as_ref().unwrap().join(&output.path),
                    &path,
                    &output.bytes,
                )
            {
                reused_details += 1;
                continue;
            }
            write_detail(&path, &output.bytes)?;
        }
        let written_files = files + 1 - reused_details;
        let mut pending = tempfile::NamedTempFile::new_in(stage.path())?;
        pending.write_all(&bytes)?;
        pending.as_file().sync_all()?;
        verify()?;
        ensure!(
            Previous::load(base, &manifest)?.as_ref().map(|p| &p.bytes)
                == previous.as_ref().map(|p| &p.bytes),
            "manifest destination changed during export"
        );
        // Reserve the final name exclusively. Keep complete older generations
        // available to readers holding an earlier manifest.
        let mut directory = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(&final_dir)?;
        for child in fs::read_dir(&details)? {
            let child = child?;
            fs::rename(child.path(), final_dir.join(child.file_name()))?;
        }
        if previous.is_some() {
            pending
                .persist(&destination)
                .context("cannot replace literature manifest")?;
        } else {
            pending
                .persist_noclobber(&destination)
                .context("cannot create literature manifest")?;
        }
        self.last = Some(Last {
            local,
            external,
            native: resolver.map(|_| imports.approved),
            manifest: bytes,
        });
        Ok(Refresh {
            manifest,
            generation,
            published: true,
            changed_files,
            written_files,
            reused_details,
            elapsed_ms: start.elapsed().as_millis(),
        })
    }

    /// Watch a single explicit corpus in the foreground. Changes between polls
    /// are exported together. A failed attempt leaves the last good edition.
    pub fn watch(&mut self, published: impl FnMut(&Refresh) -> Result<()>) -> Result<()> {
        self.watch_with_resolver(None, published)
    }

    pub(super) fn watch_with_resolver(
        &mut self,
        resolver: Option<NativeInputs<'_>>,
        mut published: impl FnMut(&Refresh) -> Result<()>,
    ) -> Result<()> {
        let mut error = String::new();
        loop {
            let first = self.last.is_none();
            match self.refresh_with_resolver(resolver) {
                Ok(result) => {
                    error.clear();
                    if first || result.published {
                        published(&result)?;
                    }
                }
                // A bad initial native scope must fail immediately instead of
                // keeping an unusable watcher alive. Later failures are retried.
                Err(problem) if first && resolver.is_some() => return Err(problem),
                Err(problem) => {
                    let message = format!("{problem:#}");
                    if message != error {
                        eprintln!("Literature refresh failed: {message}");
                        error = message;
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

// Preserve small v1 manifests as-is. Starting at 75% of the limit, omit only
// fields whose missing value decodes identically in the v1 reader. Keep
// the in-memory manifest in sync for the next unchanged-export comparison.
fn encode_manifest(data: &mut Json) -> Result<Vec<u8>> {
    let original = encode(data, CATALOG_LIMIT);
    if original
        .as_ref()
        .is_ok_and(|bytes| bytes.len() < CATALOG_LIMIT * 3 / 4)
    {
        return original;
    }
    let mut removed = false;
    for entry in data["entries"].as_array_mut().unwrap() {
        let fields = entry.as_object_mut().unwrap();
        if fields.get("search").and_then(Json::as_str) == Some("") {
            fields.remove("search");
            removed = true;
        }
        if fields.get("review").is_some_and(Json::is_null) {
            fields.remove("review");
            removed = true;
        }
    }
    for node in data["evidence"].as_array_mut().unwrap() {
        if node.get("path").is_some_and(Json::is_null) {
            node.as_object_mut().unwrap().remove("path");
            removed = true;
        }
    }
    if !removed {
        return original;
    }
    drop(original);
    encode(data, CATALOG_LIMIT)
}

fn project_manifest(
    harness: &Harness,
    local: &mut Input<'_>,
    namespace: &str,
    imports: &evidence::Imports,
    name: &str,
) -> Result<(Json, Edition)> {
    let tags = navigation::Tags::load(local, harness)?;
    let (maps, routes) = navigation::documents(local)?;
    let mut edition = Edition::default();
    let entries = entries::project(harness, local, &tags, &mut edition)?;
    ensure!(
        entries.len() + maps.len() + routes.len() <= ENTRY_LIMIT,
        "too many literature summaries"
    );
    let evidence = evidence::graph(
        harness,
        local,
        namespace,
        imports,
        &entries,
        &routes,
        &mut edition,
    )?;
    let maps = edition.navigation("maps", maps)?;
    let routes = edition.navigation("routes", routes)?;
    let title = harness
        .config
        .get("project")
        .and_then(|project| project.get("title"))
        .and_then(toml::Value::as_str)
        .filter(|title| !title.is_empty())
        .unwrap_or(name);
    let data = json!({
        "format": FORMAT, "version": 1, "generation": PLACEHOLDER, "exporter": EXPORTER,
        "title": title.replace('\0', ""), "entries": entries, "maps": maps, "routes": routes,
        "facets": tags.facets, "evidence": evidence,
    });
    Ok((data, edition))
}

struct Previous {
    data: Json,
    bytes: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_compaction_recovers_a_near_miss_without_dropping_data() {
        let mut manifest = json!({
            "format": FORMAT, "version": 1, "generation": PLACEHOLDER, "title": "Atlas",
            "entries": [
                {"id": "a", "kind": "claim", "title": "Reading", "class": "single", "review": null, "search": ""},
                {"id": "b", "kind": "claim", "title": "Other", "class": "gap", "review": "stale", "search": "Japanese 検索"},
            ],
            "evidence": [
                {"id": "lit:a", "kind": "claim", "entry": 0, "review": "unread"},
                {"id": "lit:b", "kind": "claim", "entry": 1, "review": "stale"},
                {"id": "method:c", "kind": "method", "title": "Method", "path": null},
            ],
        });
        let small = encode(&manifest, CATALOG_LIMIT).unwrap();
        assert_eq!(encode_manifest(&mut manifest).unwrap(), small);
        manifest["title"] = json!("x".repeat(CATALOG_LIMIT - small.len() + 6));
        assert!(encode(&manifest, CATALOG_LIMIT).is_err());
        let mut expected = manifest.clone();
        let bytes = encode_manifest(&mut manifest).unwrap();
        assert!(bytes.len() < CATALOG_LIMIT);
        assert_eq!(serde_json::from_slice::<Json>(&bytes).unwrap(), manifest);
        expected["entries"][0]
            .as_object_mut()
            .unwrap()
            .remove("search");
        expected["entries"][0]
            .as_object_mut()
            .unwrap()
            .remove("review");
        expected["evidence"][2]
            .as_object_mut()
            .unwrap()
            .remove("path");
        assert_eq!(manifest, expected);
        assert_eq!(encode_manifest(&mut manifest).unwrap(), bytes);
    }

    #[test]
    fn large_manifest_fits_with_all_entry_and_evidence_summaries() {
        const COUNT: usize = 11_000;
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("Atlas");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("harness.toml"), "").unwrap();
        let mut local = Input::at(&root).unwrap();
        let mut harness = Harness::load_input(&mut local, &BTreeMap::new()).unwrap();
        let fields = Mapping::from_iter([
            ("about".into(), "Invented field observation".into()),
            ("loc".into(), "架".repeat(80).into()),
            ("comparisons".into(), "別".repeat(160).into()),
        ]);
        for ordinal in 0..COUNT {
            harness.records.insert(
                format!("record-{ordinal:05}"),
                Metadata {
                    path: "pool/records/synthetic.yaml".into(),
                    fields: fields.clone(),
                },
            );
        }
        let options = Options::default();
        let imports =
            evidence::Imports::load(&base, &root, &mut Input::at(&base).unwrap(), &options)
                .unwrap();
        let (manifest, edition) =
            project_manifest(&harness, &mut local, &options.namespace, &imports, "Atlas").unwrap();
        assert_eq!(manifest["entries"].as_array().unwrap().len(), COUNT);
        assert_eq!(manifest["evidence"].as_array().unwrap().len(), COUNT);
        assert_eq!(edition.files.len(), 2 * COUNT);
        assert_eq!(manifest["entries"][COUNT - 1]["search"], "架".repeat(64));
        assert_eq!(manifest["evidence"][COUNT - 1]["entry"], COUNT - 1);
        assert!(encode(&manifest, CATALOG_LIMIT).is_ok());
    }
}

impl Previous {
    fn load(base: &Path, name: &str) -> Result<Option<Self>> {
        let path = Path::new(name);
        if checked_metadata(base, path)?.is_none() {
            return Ok(None);
        }
        let bytes = read_bounded(&base.join(path), CATALOG_LIMIT)
            .context("manifest destination is occupied")?;
        let data: Json =
            serde_json::from_slice(&bytes).context("manifest destination is occupied")?;
        ensure!(
            data["format"] == FORMAT
                && data["version"] == 1
                && data["title"].is_string()
                && data["entries"].is_array()
                && data["generation"].as_str().is_some_and(valid_generation),
            "manifest destination is occupied"
        );
        Ok(Some(Self { data, bytes }))
    }

    fn generation(&self) -> &str {
        self.data["generation"].as_str().unwrap()
    }
}

fn valid_generation(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Default)]
struct Edition {
    files: Vec<Output>,
    bytes: usize,
}

impl Edition {
    fn compare(&mut self, folder: &Path, generation: &str) {
        // Outputs are grouped by directory. Open each parent once, retaining
        // the same no-follow checks for every component and every leaf.
        #[cfg(unix)]
        {
            use rustix::fs::{openat, Mode, OFlags};
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
            for group in self
                .files
                .chunk_by_mut(|a, b| Path::new(&a.path).parent() == Path::new(&b.path).parent())
            {
                let parent = Path::new(&group[0].path).parent().unwrap();
                let Ok(dir) = open_directory(&folder.join(parent)) else {
                    continue;
                };
                for file in group {
                    let name = Path::new(&file.path).file_name().unwrap();
                    if let Ok(fd) = openat(&dir, name, flags, Mode::empty()) {
                        file.same = file.matches(fd.into(), generation);
                    }
                }
            }
        }
        #[cfg(not(unix))]
        for file in &mut self.files {
            if let Ok(handle) = open_file(&folder.join(&file.path)) {
                file.same = file.matches(handle, generation);
            }
        }
    }

    fn add(&mut self, path: String, data: &Json, bound: bool) -> Result<()> {
        let bytes =
            encode(data, DETAIL_LIMIT).with_context(|| format!("invalid index output {path}"))?;
        self.bytes += bytes.len();
        ensure!(
            self.bytes <= TOTAL_LIMIT,
            "literature edition exceeds the aggregate size limit"
        );
        self.files.push(Output {
            path,
            bytes,
            bound,
            same: false,
        });
        Ok(())
    }

    fn navigation(&mut self, kind: &str, docs: Vec<navigation::Document>) -> Result<Vec<Json>> {
        let mut result = Vec::new();
        for (i, doc) in docs.into_iter().enumerate() {
            let mut data = doc.data;
            data["id"] = json!(doc.id);
            data["generation"] = json!(PLACEHOLDER);
            self.add(format!("{kind}-{i}.json"), &data, true)?;
            result.push(json!({"id": doc.id, "title": doc.title}));
        }
        Ok(result)
    }
}

struct Output {
    path: String,
    bytes: Vec<u8>,
    bound: bool,
    same: bool,
}

impl Output {
    fn matches(&self, file: fs::File, generation: &str) -> bool {
        if !file
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == self.bytes.len() as u64)
        {
            return false;
        }
        let mut bytes = Vec::with_capacity(self.bytes.len() + 1);
        if file
            .take(self.bytes.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return false;
        }
        if !self.bound {
            return self.bytes == bytes;
        }
        let pos = generation_offset(&self.bytes);
        bytes.len() == self.bytes.len()
            && bytes[..pos] == self.bytes[..pos]
            && &bytes[pos..pos + 32] == generation.as_bytes()
            && bytes[pos + 32..] == self.bytes[pos + 32..]
    }
}

fn relocate_generation(bytes: &mut [u8], generation: &str) {
    let pos = generation_offset(bytes);
    bytes[pos..pos + 32].copy_from_slice(generation.as_bytes());
}

fn generation_offset(bytes: &[u8]) -> usize {
    let marker = b"\"generation\":\"00000000000000000000000000000000\"";
    bytes
        .windows(marker.len())
        .position(|window| window == marker)
        .expect("generation placeholder")
        + b"\"generation\":\"".len()
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = open_file(path)?;
    ensure!(
        file.metadata()?.len() <= limit as u64,
        "file exceeds the size limit"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "file exceeds the size limit");
    Ok(bytes)
}

#[cfg(unix)]
fn reuse(old: &Path, dest: &Path, expected: &[u8]) -> bool {
    let Ok(file) = open_file(old) else {
        return false;
    };
    if !file
        .metadata()
        .is_ok_and(|meta| meta.permissions().readonly())
    {
        return false;
    }
    if fs::hard_link(old, dest).is_err() {
        return false;
    }
    if read_bounded(dest, expected.len()).is_ok_and(|bytes| bytes == expected)
        && open_file(dest)
            .and_then(|file| Ok(file.metadata()?.permissions().readonly()))
            .unwrap_or(false)
    {
        return true;
    }
    // The destination is an unpublished entry created by this process.
    let _ = fs::remove_file(dest);
    false
}

#[cfg(not(unix))]
fn reuse(_: &Path, _: &Path, _: &[u8]) -> bool {
    false
}

fn write_detail(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o400);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn encode(data: &Json, limit: usize) -> Result<Vec<u8>> {
    struct Bounded {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.limit - self.bytes.len() {
                return Err(std::io::Error::other("index output exceeds the size limit"));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Bounded {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut writer, data)?;
    Ok(writer.bytes)
}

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

fn extension(value: &str) -> String {
    value
        .rsplit_once('.')
        .map_or_else(String::new, |(_, ext)| ext.to_ascii_lowercase())
}

fn locator(path: &Path) -> Option<String> {
    let path = path.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
    relative(&path).then_some(path)
}

fn prefix(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit.min(text.len()))]
}

fn fallback<'a>(value: &'a str, default: &'a str) -> &'a str {
    if value.is_empty() {
        default
    } else {
        value
    }
}

fn valid_summary_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

fn one_or_many(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Sequence(items)) => items,
        Some(value) if !value.is_null() => std::slice::from_ref(value),
        _ => &[],
    }
}

fn rows(value: Option<&Value>) -> &[Value] {
    value
        .and_then(Value::as_sequence)
        .map_or(&[], Vec::as_slice)
}

fn ref_id<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    match value {
        Value::Mapping(m) => keys
            .iter()
            .find_map(|key| m.get(*key))
            .and_then(Value::as_str),
        value => value.as_str(),
    }
    .filter(|id| valid_summary_id(id))
}

fn ids<'a>(value: Option<&'a Value>, keys: &'a [&str]) -> impl Iterator<Item = &'a str> {
    one_or_many(value)
        .iter()
        .filter_map(move |v| ref_id(v, keys))
}

fn field(fields: &Mapping, keys: &[&str]) -> Result<String> {
    fn render(value: &Value, text: &mut String) -> Result<()> {
        match value {
            Value::String(value) => text.extend(value.chars().filter(|&c| c != '\0')),
            Value::Bool(value) => text.push_str(if *value { "True" } else { "False" }),
            Value::Number(value) => text.push_str(&value.to_string()),
            Value::Sequence(values) => {
                let start = text.len();
                for value in values {
                    let len = text.len();
                    if len != start {
                        text.push_str(" / ");
                    }
                    let previous = text.len();
                    render(value, text)?;
                    if text.len() == previous {
                        text.truncate(len);
                    }
                }
            }
            Value::Mapping(map) => {
                let sorted: BTreeMap<_, _> = map
                    .iter()
                    .filter_map(|(key, value)| Some((key.as_str()?, value)))
                    .collect();
                let start = text.len();
                for (key, value) in sorted {
                    let len = text.len();
                    if len != start {
                        text.push_str("; ");
                    }
                    text.extend(key.chars().filter(|&c| c != '\0'));
                    text.push_str(": ");
                    let previous = text.len();
                    render(value, text)?;
                    if text.len() == previous {
                        text.truncate(len);
                    }
                }
            }
            _ => {}
        }
        ensure!(
            text.len() <= DETAIL_LIMIT,
            "display field exceeds the size limit"
        );
        Ok(())
    }
    let mut label = String::new();
    for key in keys {
        if let Some(value) = fields.get(*key) {
            render(value, &mut label)?;
            if !label.is_empty() {
                break;
            }
        }
    }
    Ok(label)
}

fn read_value(input: &mut Input<'_>, path: &str) -> Result<Option<Value>> {
    let Some(text) = input.read_optional(Path::new(path))? else {
        return Ok(None);
    };
    Ok(Some(
        input
            .parse_yaml(&text)
            .with_context(|| format!("{path}: invalid YAML"))?
            .value,
    ))
}

fn read_mapping(input: &mut Input<'_>, path: &str) -> Result<Mapping> {
    read_value(input, path)?
        .map(mapping)
        .transpose()
        .map(Option::unwrap_or_default)
}

fn markdown_documents(input: &mut Input<'_>, folder: &str) -> Result<Vec<(String, Mapping)>> {
    let mut documents = Vec::new();
    for path in input.list(Path::new(folder), "md")? {
        let stem = path
            .file_stem()
            .and_then(|name| name.to_str())
            .filter(|name| relative(name) && valid_summary_id(name))
            .with_context(|| format!("{}: invalid document filename", path.display()))?;
        let header = input
            .read_header(&path)?
            .with_context(|| format!("{}: document disappeared", path.display()))?;
        ensure!(
            !header.is_empty(),
            "{}: expected front matter",
            path.display()
        );
        let fields = mapping(
            input
                .parse_yaml(&header)
                .with_context(|| format!("{}: invalid front matter", path.display()))?
                .value,
        )?;
        let id = match fields.get("id") {
            Some(value) => value.as_str().context("expected a document ID")?,
            None => stem,
        };
        ensure!(
            valid_summary_id(id),
            "{}: invalid document ID",
            path.display()
        );
        documents.push((id.to_owned(), fields));
    }
    Ok(documents)
}

fn keyed(value: Option<Value>) -> Result<Vec<(String, Mapping)>> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::Mapping(m)) => m
            .into_iter()
            .map(|(key, fields)| {
                let key = key
                    .as_str()
                    .filter(|id| valid_summary_id(id))
                    .context("invalid document ID")?;
                Ok((key.to_owned(), mapping(fields)?))
            })
            .collect(),
        Some(Value::Sequence(rows)) => rows
            .into_iter()
            .map(|row| {
                let fields = mapping(row)?;
                let id = string(fields.get("id"))
                    .filter(|id| valid_summary_id(id))
                    .context("expected a document ID")?;
                Ok((id.to_owned(), fields))
            })
            .collect(),
        _ => bail!("expected keyed documents or a list with IDs"),
    }
}
