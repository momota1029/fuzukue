//! Private, per-edition reading library. Neither a URL nor an archive member
//! is a path. Files are immutable and addressed only by their verified digest.
mod fetch;
mod viewer;
pub use viewer::open;
#[cfg(any(test, all(target_os = "linux", feature = "headless-shot")))]
pub(crate) mod offline;

use super::{Anchor, Source};
use crate::research::recent::Pdf;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

const LIMIT: u64 = 32 << 20;
pub const MAX_ITEMS: usize = 128;
const MAX_ATTEMPTS: usize = 512;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Origin {
    Paper(usize),
    Publisher,
    Manual,
    Local,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Candidate {
    pub origin: Origin,
    // For local files retain the base name only.
    pub name: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Hop {
    pub url: String,
    pub status: u16,
    pub mime: String,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum Failure {
    Blocked,
    Network,
    Unavailable,
    Html,
    Invalid,
    Limit,
    Storage,
}

impl Failure {
    pub fn key(self) -> &'static str {
        match self {
            Self::Blocked => "paper-blocked",
            Self::Network => "paper-network",
            Self::Unavailable => "paper-unavailable",
            Self::Html => "paper-html",
            Self::Invalid => "paper-invalid",
            Self::Limit => "paper-limit",
            Self::Storage => "paper-storage",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Attempt {
    pub source: Candidate,
    pub time: i64,
    pub hops: Vec<Hop>,
    pub result: Result<String, Failure>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub struct Member {
    pub name: String,
    pub bytes: u64,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum Media {
    Pdf(usize),
    Image {
        mime: String,
        width: u32,
        height: u32,
    },
    Zip(Vec<Member>),
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
    pub media: Media,
}

// One-based page or member number. ZIP contents are metadata only.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum Part {
    Page(usize),
    Image,
    Member(usize),
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub struct Target {
    pub sha256: String,
    pub part: Part,
}

impl Item {
    pub fn target(&self, index: usize) -> Option<Target> {
        let part = match &self.media {
            Media::Image { .. } if index == 1 => Part::Image,
            Media::Pdf(n) if (1..=*n).contains(&index) => Part::Page(index),
            Media::Zip(entries) if (1..=entries.len()).contains(&index) => Part::Member(index),
            _ => return None,
        };
        Some(Target {
            sha256: self.sha256.clone(),
            part,
        })
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Bookmark {
    pub position: Pdf,
    pub mark: Option<Anchor>,
}

impl Bookmark {
    pub fn page(&self) -> usize {
        self.mark
            .as_ref()
            .map_or_else(|| self.position.position().page + 1, Anchor::page)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Figure {
    pub label: String,
    pub paper: Bookmark,
    pub targets: Vec<Target>,
    pub explain: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Library {
    source: Source,
    generation: u64,
    pub absent: bool,
    pub candidates: Vec<Candidate>,
    pub attempts: Vec<Attempt>,
    pub items: Vec<Item>,
    pub figures: Vec<Figure>,
    pub back: Option<Bookmark>,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn directory(root: &Path, source: &Source) -> Result<PathBuf> {
    Ok(root
        .join("reading")
        .join("supplements")
        .join(hash(&serde_json::to_vec(source)?)))
}

fn limited(path: &Path, limit: u64) -> Result<Vec<u8>, Failure> {
    let meta = fs::symlink_metadata(path).map_err(|_| Failure::Unavailable)?;
    if !meta.is_file() {
        return Err(Failure::Blocked);
    }
    if meta.len() > limit {
        return Err(Failure::Limit);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| Failure::Unavailable)?;
    if bytes.len() as u64 > limit {
        return Err(Failure::Limit);
    }
    Ok(bytes)
}

impl Library {
    pub fn load(root: &Path, source: &Source) -> Result<Self> {
        ensure!(source.sha256.len() == 64 && source.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
        let path = directory(root, source)?.join("library.json");
        if !path.try_exists()? {
            return Ok(Self {
                source: source.clone(),
                generation: 0,
                absent: false,
                candidates: vec![],
                items: vec![],
                attempts: vec![],
                figures: vec![],
                back: None,
            });
        }
        let lib: Self = serde_json::from_slice(
            &limited(&path, 16 << 20).map_err(|_| anyhow::anyhow!("library unavailable"))?,
        )?;
        ensure!(
            lib.source == *source
                && lib.generation > 0
                && lib.items.len() <= MAX_ITEMS
                && lib.candidates.len() <= MAX_ITEMS
                && lib.attempts.len() <= MAX_ATTEMPTS
                && lib.figures.len() <= MAX_ATTEMPTS
                && (!lib.absent || lib.items.is_empty())
        );
        for item in &lib.items {
            ensure!(
                item.target(1).is_some()
                    && item.sha256.len() == 64
                    && item.sha256.bytes().all(|c| c.is_ascii_hexdigit())
                    && item.bytes <= LIMIT
            );
        }
        for candidate in &lib.candidates {
            ensure!(
                candidate.origin != Origin::Local
                    && fetch::permitted(&candidate.name)
                        .is_ok_and(|url| url.as_str() == candidate.name)
            );
        }
        for link in &lib.figures {
            ensure!(
                link.targets.iter().all(|target| lib.item(target).is_some())
                    && valid_label(&link.label)
            );
        }
        Ok(lib)
    }

    // Serialize mutations across panes, rejecting stale row indices. Network
    // and parser work happens before this short critical section.
    pub fn edit(&mut self, root: &Path, change: impl FnOnce(&mut Self)) -> Result<()> {
        self.commit(root, false, change)
    }

    fn commit(&mut self, root: &Path, append: bool, change: impl FnOnce(&mut Self)) -> Result<()> {
        let dir = directory(root, &self.source)?;
        fs::create_dir_all(&dir)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("library.lock"))?;
        if append {
            lock.lock()?;
        } else {
            lock.try_lock()?;
        }
        let mut next = Self::load(root, &self.source)?;
        if !append {
            ensure!(next.generation == self.generation);
        }
        change(&mut next);
        next.generation = next
            .generation
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("overflow"))?;
        ensure!(
            next.figures.len() <= MAX_ATTEMPTS
                && next.candidates.len() <= MAX_ITEMS
                && next.attempts.len() <= MAX_ATTEMPTS
                && serde_json::to_vec(&next)?.len() <= 16 << 20
        );
        crate::preferences::save(&dir.join("library.json"), &next)?;
        *self = next;
        Ok(())
    }

    pub fn add(&mut self, candidate: Candidate) {
        if !self.candidates.iter().any(|c| c.name == candidate.name)
            && self.candidates.len() < MAX_ITEMS
        {
            self.absent = false;
            self.candidates.push(candidate);
        }
    }

    // A figure can precede any files and can refer to several of them.
    // Attaching another source must preserve the original bookmark and review choice.
    pub fn register(&mut self, label: String, paper: Bookmark, target: Option<Target>) {
        if let Some(figure) = self
            .figures
            .iter_mut()
            .find(|f| f.label == label && f.paper.page() == paper.page())
        {
            if let Some(target) = target {
                if !figure.targets.contains(&target) {
                    figure.targets.push(target);
                }
            }
        } else {
            self.figures.push(Figure {
                label,
                paper,
                targets: target.into_iter().collect(),
                explain: false,
            });
        }
    }

    pub fn item(&self, target: &Target) -> Option<&Item> {
        let index = match target.part {
            Part::Page(n) | Part::Member(n) => n,
            Part::Image => 1,
        };
        self.items
            .iter()
            .find(|i| i.sha256 == target.sha256 && i.target(index).as_ref() == Some(target))
    }

    pub fn read(&self, root: &Path, target: &Target) -> Result<(Item, Vec<u8>)> {
        let item = self
            .item(target)
            .ok_or_else(|| anyhow::anyhow!("missing target"))?;
        let bytes = limited(&directory(root, &self.source)?.join(&item.sha256), LIMIT)
            .map_err(|_| anyhow::anyhow!("missing supplement"))?;
        ensure!(
            bytes.len() as u64 == item.bytes
                && hash(&bytes) == item.sha256
                && inspect(&bytes, "").ok().as_ref() == Some(&item.media)
        );
        Ok((item.clone(), bytes))
    }

    pub fn import(&mut self, root: &Path, path: &Path) -> Result<()> {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .take(256)
            .collect();
        self.record(
            root,
            Candidate {
                origin: Origin::Local,
                name,
            },
            vec![],
            limited(path, LIMIT),
        )
    }

    // The only live transport entry point. Called from the confirmed single-row action.
    pub fn retrieve(&mut self, root: &Path, selected: Candidate) -> Result<()> {
        self.retrieve_with(root, selected, fetch::request)
    }

    fn retrieve_with(
        &mut self,
        root: &Path,
        selected: Candidate,
        request: impl FnMut(&url::Url, std::time::Duration) -> Result<ureq::Response, Failure>,
    ) -> Result<()> {
        ensure!(
            self.candidates.contains(&selected)
                && selected.origin != Origin::Local
                && self.attempts.len() < MAX_ATTEMPTS
        );
        let mut hops = Vec::new();
        let result = fetch::get(&selected.name, &mut hops, request);
        self.record(root, selected, hops, result)
    }

    fn record(
        &mut self,
        root: &Path,
        source: Candidate,
        hops: Vec<Hop>,
        bytes: Result<Vec<u8>, Failure>,
    ) -> Result<()> {
        ensure!(self.attempts.len() < MAX_ATTEMPTS);
        let dir = directory(root, &self.source)?;
        let mut pending = None;
        let result = bytes.and_then(|bytes| {
            let mime = hops.last().map_or("", |h| h.mime.as_str());
            let media = inspect(&bytes, mime)?;
            let sha256 = hash(&bytes);
            let item = Item {
                name: source
                    .name
                    .rsplit('/')
                    .find(|part| !part.is_empty())
                    .unwrap_or("supplement")
                    .chars()
                    .take(256)
                    .collect(),
                sha256: sha256.clone(),
                media,
                bytes: bytes.len() as u64,
            };
            if !self.items.iter().any(|i| i.sha256 == sha256) {
                if self.items.len() >= MAX_ITEMS {
                    return Err(Failure::Limit);
                }
                pending = Some(item);
            }
            store(&dir, &sha256, &bytes)?;
            Ok(sha256)
        });
        // A concurrent annotation or download must not erase this attempt.
        self.commit(root, true, |next| {
            let mut result = result;
            if let Some(item) = pending.filter(|i| !next.items.iter().any(|e| e.sha256 == i.sha256))
            {
                if result.is_ok() {
                    if next.items.len() == MAX_ITEMS {
                        result = Err(Failure::Limit)
                    } else {
                        next.items.push(item)
                    }
                }
            }
            if result.is_ok() {
                next.absent = false;
            }
            next.attempts.push(Attempt {
                time: chrono::Utc::now().timestamp(),
                source,
                hops,
                result,
            });
        })
    }
}

pub fn valid_label(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 100 && !s.chars().any(char::is_control)
}

fn store(dir: &Path, id: &str, data: &[u8]) -> Result<(), Failure> {
    fs::create_dir_all(dir).map_err(|_| Failure::Storage)?;
    let path = dir.join(id);
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| Failure::Storage)?;
    file.write_all(data)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| Failure::Storage)?;
    if let Err(e) = file.persist_noclobber(&path) {
        if e.error.kind() != std::io::ErrorKind::AlreadyExists
            || limited(&path, LIMIT)?.as_slice() != data
        {
            return Err(Failure::Storage);
        }
    }
    Ok(())
}

pub fn manual(raw: &str) -> Result<Candidate, Failure> {
    let url = fetch::permitted(raw.trim())?;
    Ok(Candidate {
        origin: Origin::Manual,
        name: url.into(),
    })
}

// Accept pasted metadata as data, never as an instruction to visit the
// article or resolve an identifier. Only explicit supplement fields qualify.
pub fn candidates(input: &str) -> Result<Vec<Candidate>, Failure> {
    use serde_json::Value;
    let raw = input.trim();
    if !raw.starts_with('{') {
        return manual(raw).map(|c| vec![c]);
    }
    if raw.len() > 64 * 1024 {
        return Err(Failure::Limit);
    }
    let data: Value = serde_json::from_str(raw).map_err(|_| Failure::Invalid)?;
    let mut found = vec![];
    for path in [
        "/supplementaryMaterial",
        "/supplements",
        "/relation/has-supplement",
        "/message/relation/has-supplement",
    ] {
        let Some(value) = data.pointer(path) else {
            continue;
        };
        let rows = match value {
            Value::Array(rows) => rows.as_slice(),
            one => std::slice::from_ref(one),
        };
        for row in rows {
            let Some(url) = row.as_str().or_else(|| {
                ["contentUrl", "url", "URL", "id"]
                    .into_iter()
                    .find_map(|key| row.get(key)?.as_str())
            }) else {
                continue;
            };
            if let Ok(mut item) = manual(url) {
                item.origin = Origin::Publisher;
                found.push(item);
                if found.len() >= MAX_ITEMS {
                    return Ok(found);
                }
            }
        }
    }
    if found.is_empty() {
        return Err(Failure::Blocked);
    }
    Ok(found)
}

pub fn discover(doc: &gpui_pdf::Document) -> Vec<Candidate> {
    let mut results = vec![];
    let mut consider = |page: usize, raw: &str| {
        if results.len() >= MAX_ITEMS {
            return;
        }
        let Ok(mut candidate) = manual(raw) else {
            return;
        };
        let name = candidate.name.to_ascii_lowercase();
        if [
            "supp",
            "supporting",
            "additional",
            "appendix",
            "-s00",
            "_s00",
            "-s0",
            ".zip",
            ".pdf",
            ".jpg",
            ".jpeg",
            ".png",
        ]
        .iter()
        .any(|k| name.contains(k))
            && !results.iter().any(|c: &Candidate| c.name == candidate.name)
        {
            candidate.origin = Origin::Paper(page + 1);
            results.push(candidate);
        }
    };
    for (page, links) in gpui_pdf::page_links(doc).into_iter().enumerate() {
        for link in links {
            if let gpui_pdf::LinkTarget::Uri(url) = link.target {
                consider(page, &url);
            }
        }
    }
    for page in 0..doc.pages().len().min(64) {
        if let Some(text) = gpui_pdf::extract_page_text(doc, page) {
            for word in text.text().split_whitespace().take(10000) {
                if let Some(start) = word.find("https://") {
                    consider(
                        page,
                        word[start..].trim_end_matches(['.', ')', ']', ',', ';']),
                    );
                }
            }
        }
    }
    results
}

fn inspect(bytes: &[u8], mime: &str) -> Result<Media, Failure> {
    std::panic::catch_unwind(|| validate(bytes, mime)).unwrap_or(Err(Failure::Invalid))
}

fn validate(bytes: &[u8], mime: &str) -> Result<Media, Failure> {
    use Failure::{Invalid, Limit};
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_lowercase();
    if matches!(mime, "text/html" | "application/xhtml+xml")
        || ["<html", "<!doctype html", "<head", "<body"]
            .iter()
            .any(|s| prefix.contains(s))
    {
        return Err(Failure::Html);
    }
    let accepts = |kind: &str| mime == kind || matches!(mime, "" | "application/octet-stream");
    if bytes.starts_with(b"%PDF-") && accepts("application/pdf") {
        if !bytes[bytes.len().saturating_sub(1024)..]
            .windows(5)
            .any(|s| s == b"%%EOF")
        {
            return Err(Invalid);
        }
        let doc = gpui_pdf::parse(Arc::new(bytes.to_vec())).map_err(|_| Invalid)?;
        let n = doc.pages().len();
        if n == 0 || n > 4096 {
            return Err(Invalid);
        }
        return Ok(Media::Pdf(n));
    }
    if bytes.starts_with(b"PK\x03\x04")
        && (accepts("application/zip") || mime == "application/x-zip-compressed")
    {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| Invalid)?;
        if archive.len() > 512 {
            return Err(Limit);
        }
        let mut entries = vec![];
        for i in 0..archive.len() {
            let f = archive.by_index_raw(i).map_err(|_| Invalid)?;
            if f.name().len() > 512
                || f.enclosed_name().is_none()
                || f.name().contains(['\\', ':'])
                || f.name().split('/').any(|p| p == "..")
                || f.name().chars().any(char::is_control)
                || f.is_symlink()
                || f.encrypted()
            {
                return Err(Invalid);
            }
            if !f.is_dir() {
                entries.push(Member {
                    name: f.name().to_owned(),
                    bytes: f.size(),
                });
            }
        }
        return if entries.is_empty() {
            Err(Invalid)
        } else {
            Ok(Media::Zip(entries))
        };
    }
    let format = image::guess_format(bytes).map_err(|_| Invalid)?;
    let kind = match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        _ => return Err(Invalid),
    };
    if !accepts(kind) {
        return Err(Invalid);
    }
    let reader = || image::ImageReader::with_format(Cursor::new(bytes), format);
    let (width, height) = reader().into_dimensions().map_err(|_| Invalid)?;
    if width > 16384 || height > 16384 || width as u64 * height as u64 > 24_000_000 {
        return Err(Limit);
    }
    let mut decoder = reader();
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 << 20);
    decoder.limits(limits);
    decoder.decode().map_err(|_| Invalid)?;
    Ok(Media::Image {
        mime: kind.into(),
        width,
        height,
    })
}
