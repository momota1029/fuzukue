//! Workspace-relative file listing, search and bounded downloads.

use std::{
    cmp::Ordering,
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{ensure, Result};
use axum::{
    body::Body,
    extract::{Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use fuzukue_proto::{FileEntry, FileKind, FilePage, ResolvedFile};
use rustix::fs::{open, openat, statat, AtFlags, Dir, FileType, Mode, OFlags};
use tokio::io::{AsyncReadExt, Take};

use crate::{App, Workspace};

const LIST_LIMIT: usize = 5_000;
const SEARCH_LIMIT: usize = 20_000;
const SEARCH_DEPTH: usize = 24;
const SEARCH_RESULTS: usize = 50;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::DIRECTORY);
const READ_FILE: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

fn valid_path(path: &str) -> bool {
    path.is_empty()
        || path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.contains(['\\', '\0']))
            && !path.as_bytes().get(1).is_some_and(|byte| *byte == b':')
}

fn hidden_path(path: &str) -> bool {
    path.split('/').any(|part| {
        part.starts_with('.') && !part.is_empty() || matches!(part, "target" | "node_modules")
    })
}

struct Root {
    path: PathBuf,
    fd: File,
}

impl Root {
    fn new(project: &Path) -> Result<Self> {
        let path = project.canonicalize()?;
        let fd = File::from(open(&path, DIRECTORY, Mode::empty())?);
        Ok(Self { path, fd })
    }

    fn resolve(&self, path: &str, hidden: bool) -> Result<PathBuf> {
        ensure!(valid_path(path), "invalid workspace-relative path");
        let full = self.path.join(path).canonicalize()?;
        let relative = full.strip_prefix(&self.path)?;
        ensure!(
            !fuzukue_proto::is_thread_save_artifact(Path::new(path))
                && !fuzukue_proto::is_thread_save_artifact(relative),
            "private thread save path"
        );
        ensure!(
            hidden || !hidden_path(path) && !hidden_path(&relative.to_string_lossy()),
            "hidden path"
        );
        Ok(relative.to_owned())
    }

    // Walk the canonical components from the workspace descriptor. A component
    // replaced with a symlink after canonicalization must fail the open.
    fn open(&self, relative: &Path, flags: OFlags) -> Result<File> {
        let mut fd = self.fd.try_clone()?;
        let mut parts = relative.iter().peekable();
        while let Some(part) = parts.next() {
            let flags = if parts.peek().is_none() {
                flags
            } else {
                DIRECTORY
            };
            fd = File::from(openat(&fd, part, flags, Mode::empty())?);
        }
        Ok(fd)
    }

    fn open_file(&self, path: &str) -> Result<(PathBuf, File)> {
        let relative = self.resolve(path, true)?;
        let file = self.open(&relative, READ_FILE)?;
        ensure!(file.metadata()?.is_file(), "expected a regular file");
        Ok((relative, file))
    }

    fn entries(
        &self,
        path: &str,
        physical: &Path,
        hidden: bool,
    ) -> Result<impl Iterator<Item = FileEntry> + '_> {
        let fd = self.open(physical, DIRECTORY)?;
        let dir = Dir::read_from(&fd)?;
        let path = path.to_owned();
        Ok(dir.filter_map(move |entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().to_str().ok()?;
            if name.is_empty() || !valid_path(name) || !hidden && hidden_path(name) {
                return None;
            }
            let path = if path.is_empty() {
                name.to_owned()
            } else {
                format!("{path}/{name}")
            };
            let relative = Path::new(&path);
            if crate::inbox::is_workspace_upload_path(relative)
                || fuzukue_proto::is_thread_save_artifact(relative)
            {
                return None;
            }
            let mut stat = statat(&fd, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW).ok()?;
            if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink {
                let relative = self.resolve(&path, hidden).ok()?;
                stat = rustix::fs::fstat(self.open(&relative, READ_FILE).ok()?).ok()?;
            }
            let kind = match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => FileKind::Directory,
                FileType::RegularFile => FileKind::File,
                _ => return None,
            };
            Some(FileEntry {
                path,
                name: name.to_owned(),
                kind,
                size: if kind == FileKind::File {
                    stat.st_size as u64
                } else {
                    0
                },
                document: None,
                modified_ms: (stat.st_mtime as i64)
                    .checked_mul(1000)
                    .and_then(|secs| secs.checked_add(stat.st_mtime_nsec as i64 / 1_000_000)),
            })
        }))
    }
}

fn name_order(a: &str, b: &str) -> Ordering {
    let (a_lower, b_lower) = (a.to_lowercase(), b.to_lowercase());
    let (mut left, mut right) = (a_lower.as_str(), b_lower.as_str());
    while let (Some(x), Some(y)) = (left.chars().next(), right.chars().next()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let x_end = left.bytes().take_while(u8::is_ascii_digit).count();
            let y_end = right.bytes().take_while(u8::is_ascii_digit).count();
            let x = left[..x_end].trim_start_matches('0');
            let y = right[..y_end].trim_start_matches('0');
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if order != Ordering::Equal {
                return order;
            }
            left = &left[x_end..];
            right = &right[y_end..];
        } else {
            let order = x.cmp(&y);
            if order != Ordering::Equal {
                return order;
            }
            left = &left[x.len_utf8()..];
            right = &right[y.len_utf8()..];
        }
    }
    left.is_empty()
        .cmp(&right.is_empty())
        .reverse()
        .then_with(|| a.cmp(b))
}

// Sidebar folders are workspace-relative. Resolve the parent, then walk it
// from the pinned workspace descriptor, never opening an existing leaf.
pub(crate) fn create_file(project: &Path, dir: &str, name: &str) -> Result<String, fuzukue_proto::CreateFileError> {
    use fuzukue_proto::CreateFileError;
    if !fuzukue_proto::valid_file_name(name) {
        return Err(CreateFileError::InvalidName);
    }
    let path = if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") };
    let parent = (|| -> Result<File> {
        let root = Root::new(project)?;
        let relative = root.resolve(dir, true)?;
        for target in [Path::new(&path), &relative.join(name)] {
            ensure!(!crate::inbox::is_workspace_upload_path(target)
                && !fuzukue_proto::is_thread_save_artifact(target), "private workspace path");
        }
        root.open(&relative, DIRECTORY)
    })().map_err(|e| CreateFileError::Other(format!("{e:#}")))?;
    openat(&parent, name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o666)).map_err(|e| match e {
            rustix::io::Errno::EXIST => CreateFileError::AlreadyExists,
            _ => CreateFileError::Other(e.to_string()),
        })?;
    Ok(path)
}

#[cfg(test)]
#[test]
fn create_file_is_exclusive_and_keeps_the_exact_name() {
    let project = crate::test_support::TestDir::new();
    project.write("notes/existing", "untouched");
    for (dir, name, path) in [("", ".env", ".env"), ("notes", "無題", "notes/無題"),
        ("notes", "a test.rs", "notes/a test.rs")] {
        assert_eq!(create_file(project.path(), dir, name).unwrap(), path);
        assert_eq!(std::fs::read(project.path().join(path)).unwrap(), b"");
    }
    assert_eq!(create_file(project.path(), "notes", "existing"), Err(fuzukue_proto::CreateFileError::AlreadyExists));
    assert_eq!(std::fs::read(project.path().join("notes/existing")).unwrap(), b"untouched");
}

#[cfg(test)]
#[test]
fn create_file_rejects_traversal_and_symlink_escapes() {
    use std::os::unix::fs::symlink;
    let project = crate::test_support::TestDir::new();
    let outside = crate::test_support::TestDir::new();
    project.write("sub/file", "existing");
    symlink(outside.path(), project.path().join("escape")).unwrap();
    symlink(outside.path().join("target"), project.path().join("leaf")).unwrap();
    for name in ["", ".", "..", "/x", "sub/x", r"sub\x", "C:x", "a\0b", "leaf"] {
        assert!(create_file(project.path(), "", name).is_err(), "{name:?}");
    }
    for dir in ["..", "sub/..", "/tmp", "C:/tmp", r"..\sub", "escape", "sub/file"] {
        assert!(create_file(project.path(), dir, "target").is_err(), "{dir:?}");
    }
    assert!(!outside.path().join("target").exists());
}

pub(crate) fn new_document(project: &Path, mut name: String) -> Result<String> {
    name = name.trim().to_owned();
    ensure!(!name.is_empty() && valid_path(&name) && !hidden_path(&name)
        && !name.contains('/') && !name.chars().any(|ch| ch.is_control() || "<>:\"|?*".contains(ch)),
        "invalid document name");
    if !Path::new(&name).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("md")) {
        name.push_str(".md");
    }
    let root = Root::new(project)?;
    openat(&root.fd, name.as_str(), OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW,
        Mode::from_bits_truncate(0o666))?;
    Ok(name)
}

#[cfg(test)]
#[test]
fn material_listing_keeps_deck_directories_and_their_contents() -> Result<()> {
    let project = crate::test_support::TestDir::new();
    project.write("research/topic/deck.toml", "kind = 'research'\ntitle = 'Research notebook'\ndirs = ['cards']\n");
    project.write("research/topic/cards/idea.md", "# An individual idea");
    project.write("papers/topic/harness.toml", "structure = 'outline.yml'\n");
    project.write("papers/topic/outline.yml", "title: 'Bounds on $\\ell^1$'\nsections: []\n");
    project.write("papers/topic/build/cards.pdf", "synthetic file");
    assert_eq!(list_materials(project.path(), "", false)?.entries.iter()
        .filter_map(|entry| entry.document.as_ref()).count(), 0);
    project.write("papers/topic/cards/item/statement.tex", "A statement.");
    project.write("papers/topic/cards/item/proof.tex", "A proof.");
    project.write("writing/topic/main.tex", r"\documentclass{article}\input{chapter}");
    project.write("writing/topic/chapter.tex", "A chapter.");
    let files = list(project.path(), "papers", false)?;
    assert_eq!(files.entries.len(), 1);
    assert_eq!(files.entries[0].kind, FileKind::Directory);
    assert_eq!(files.entries[0].document, None);
    let contents = list(project.path(), "papers/topic", false)?;
    assert!(contents.entries.iter().all(|entry| entry.document.is_none()));
    for name in ["cards", "outline.yml", "harness.toml", "build"] {
        assert!(contents.entries.iter().any(|entry| entry.name == name), "{name}");
    }
    let contents = list(project.path(), "papers/topic/cards/item", false)?;
    assert_eq!(contents.entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        ["proof.tex", "statement.tex"]);
    let research = list_materials(project.path(), "research", false)?;
    let paper = list_materials(project.path(), "papers", false)?;
    assert_eq!(research.entries.len(), 1);
    assert_eq!(research.entries[0].document.as_deref(), Some("Research notebook"));
    assert_eq!(paper.entries.len(), 1);
    assert_eq!(paper.entries[0].document.as_deref(), Some("Bounds on $\\ell^1$"));
    let contents = list_materials(project.path(), "papers/topic", false)?;
    assert_eq!(contents.entries[0].path, "papers/topic");
    assert_eq!(contents.entries[0].document.as_deref(), Some("Bounds on $\\ell^1$"));
    for name in ["cards", "outline.yml", "harness.toml", "build"] {
        assert!(contents.entries.iter().any(|entry| entry.name == name), "{name}");
    }
    let nested = list_materials(project.path(), "papers/topic/cards/item", false)?;
    assert_eq!(nested.entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        ["proof.tex", "statement.tex"]);
    Ok(())
}

fn material_title(root: &Root, path: &str, physical: &Path) -> Option<String> {
    let dir = root.path.join(physical);
    let config = ["deck.toml", "harness.toml", "cards.toml"].iter().any(|name| {
        std::fs::symlink_metadata(dir.join(name)).is_ok_and(|meta| meta.is_file())
    }).then(|| fuzukue_cards::DeckConfig::read(&dir).ok()).flatten();
    let legacy = path.starts_with("research/") && dir.join("plan.md").is_file();
    match config {
        Some(config) if config.meta.kind != crate::memos::DECK =>
            Some(crate::workspace::deck_title(&dir, Some(&config))),
        None if legacy => Some(crate::workspace::deck_title(&dir, None)),
        _ => None,
    }
}

pub(crate) fn list_materials(project: &Path, dir: &str, hidden: bool) -> Result<FilePage> {
    let root = Root::new(project)?;
    let physical = root.resolve(dir, hidden)?;
    let mut page = list_directory(&root, dir, &physical, hidden)?;
    for entry in page.entries.iter_mut().filter(|entry| entry.kind == FileKind::Directory) {
        let Ok(path) = root.resolve(&entry.path, hidden) else { continue };
        entry.document = material_title(&root, &entry.path, &path);
    }
    if let Some(title) = material_title(&root, dir, &physical) {
        page.entries.insert(0, FileEntry {
            path: dir.to_owned(), name: title.clone(), document: Some(title),
            kind: FileKind::Directory, size: 0, modified_ms: None,
        });
    }
    Ok(page)
}

#[derive(serde::Serialize)]
pub(crate) struct DocumentMatch {
    pub path: String,
    pub title: String,
    #[serde(skip)]
    pub deck: String,
}

/// Find documents offered by the sidebar picker with hidden files off.
pub(crate) fn matching_documents(project: &Path, name: &str) -> Result<Vec<DocumentMatch>> {
    struct Search<'a> {
        root: Root,
        tabs: Vec<fuzukue_proto::TabView>,
        name: &'a str,
        query: String,
        ancestors: Vec<PathBuf>,
        matches: Vec<DocumentMatch>,
    }

    impl Search<'_> {
        fn visit(&mut self, path: String, physical: PathBuf) -> Option<DocumentMatch> {
            let title = material_title(&self.root, &path, &physical)
                .or_else(|| fuzukue_view::document_title(&self.tabs, &path).map(str::to_owned));
            if let Some(title) = title {
                let selector = if path.is_empty() { "." } else { &path };
                let label = fuzukue_view::plain_document_title(&title);
                let exact = selector == self.name;
                if exact || label.to_lowercase().contains(&self.query) || title.to_lowercase().contains(&self.query) {
                    let document = DocumentMatch {
                        path: selector.to_owned(),
                        title: label,
                        deck: if physical.as_os_str().is_empty() { ".".into() } else { physical.to_string_lossy().into_owned() },
                    };
                    if exact {
                        return Some(document);
                    }
                    self.matches.push(document);
                }
            }
            // Directory links are visible in the picker. Stop at cycles within the current branch.
            if self.ancestors.contains(&physical) {
                return None;
            }
            let entries = list_directory(&self.root, &path, &physical, false).ok()?.entries;
            self.ancestors.push(physical);
            for entry in entries.into_iter().filter(|entry| entry.kind == FileKind::Directory) {
                let Ok(physical) = self.root.resolve(&entry.path, false) else { continue };
                if let Some(exact) = self.visit(entry.path, physical) {
                    return Some(exact);
                }
            }
            self.ancestors.pop();
            None
        }
    }

    let mut search = Search {
        root: Root::new(project)?,
        tabs: crate::workspace::scan(project, &[]),
        name,
        query: name.trim().to_lowercase(),
        ancestors: Vec::new(),
        matches: Vec::new(),
    };
    if let Some(exact) = search.visit(String::new(), PathBuf::new()) {
        return Ok(vec![exact]);
    }
    search.matches.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(search.matches)
}

pub(crate) fn list(project: &Path, dir: &str, hidden: bool) -> Result<FilePage> {
    let root = Root::new(project)?;
    let physical = root.resolve(dir, hidden)?;
    list_directory(&root, dir, &physical, hidden)
}

fn list_directory(root: &Root, dir: &str, physical: &Path, hidden: bool) -> Result<FilePage> {
    let mut entries: Vec<_> = root
        .entries(dir, physical, hidden)?
        .take(LIST_LIMIT + 1)
        .collect();
    let truncated = entries.len() > LIST_LIMIT;
    entries.truncate(LIST_LIMIT);
    entries.sort_by(|a, b| {
        (b.kind == FileKind::Directory)
            .cmp(&(a.kind == FileKind::Directory))
            .then_with(|| name_order(&a.name, &b.name))
    });
    Ok(FilePage { entries, truncated })
}

fn score(query: &str, path: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let path = path.to_lowercase();
    let name = path.rsplit('/').next()?;
    let text = if name.contains(query) { name } else { &path };
    let mut chars = text.chars().enumerate();
    let mut previous = None;
    let mut gaps = 0;
    let mut start = 0;
    for letter in query.chars() {
        let (index, _) = chars.find(|&(_, candidate)| candidate == letter)?;
        if let Some(last) = previous {
            gaps += index - last - 1;
        } else {
            start = index;
        }
        previous = Some(index);
    }
    let bonus = if name == query {
        3000
    } else if name.starts_with(query) {
        2000
    } else if name.contains(query) {
        1000
    } else if path.contains(query) {
        500
    } else {
        0
    };
    Some(bonus - (gaps * 4 + start + path.chars().count()) as i64)
}

struct Search<'a> {
    root: &'a Root,
    hidden: bool,
    query: String,
    recent: &'a [String],
    files: usize,
    directories: usize,
    truncated: bool,
    matches: Vec<(usize, i64, FileEntry)>,
}

impl Search<'_> {
    fn add(&mut self, entry: FileEntry) {
        if let Some(score) = score(&self.query, &entry.path) {
            let recent = self
                .recent
                .iter()
                .position(|path| path == &entry.path)
                .unwrap_or(usize::MAX);
            self.matches.push((recent, score, entry));
        }
    }

    fn visit(&mut self, path: &str, physical: PathBuf, ancestors: &mut Vec<PathBuf>) -> Result<()> {
        if ancestors.contains(&physical) {
            return Ok(());
        }
        if ancestors.len() > SEARCH_DEPTH || self.directories >= SEARCH_LIMIT {
            self.truncated = true;
            return Ok(());
        }
        self.directories += 1;
        let mut entries = self.root.entries(path, &physical, self.hidden)?;
        ancestors.push(physical);
        loop {
            if self.files >= SEARCH_LIMIT || self.directories >= SEARCH_LIMIT {
                self.truncated = true;
                break;
            }
            let Some(entry) = entries.next() else { break };
            match entry.kind {
                FileKind::Directory => {
                    if let Ok(physical) = self.root.resolve(&entry.path, self.hidden) {
                        let _ = self.visit(&entry.path, physical, ancestors);
                    }
                }
                FileKind::File => {
                    self.files += 1;
                    self.add(entry);
                }
            }
        }
        ancestors.pop();
        Ok(())
    }
}

pub(crate) fn find(
    project: &Path,
    query: &str,
    hidden: bool,
    recent: &[String],
) -> Result<FilePage> {
    let root = Root::new(project)?;
    let mut search = Search {
        root: &root,
        hidden,
        query: query
            .trim()
            .chars()
            .take(256)
            .collect::<String>()
            .to_lowercase(),
        recent: &recent[..recent.len().min(50)],
        files: 0,
        directories: 0,
        truncated: false,
        matches: Vec::new(),
    };
    search.visit("", PathBuf::new(), &mut Vec::new())?;
    search.matches.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| name_order(&a.2.path, &b.2.path))
    });
    Ok(FilePage {
        truncated: search.truncated || search.matches.len() > SEARCH_RESULTS,
        entries: search
            .matches
            .into_iter()
            .take(SEARCH_RESULTS)
            .map(|(_, _, entry)| entry)
            .collect(),
    })
}

pub(crate) fn resolve_file(
    app: &Workspace, folder: &crate::work_destination::FolderContext, path: &str, lookup_deck: bool,
) -> Result<ResolvedFile> {
    if fuzukue_proto::is_inbox_upload_path(Path::new(path)) {
        let path = crate::inbox::attachment(&folder.root, &app.state_dir, path)?;
        return Ok(ResolvedFile { absolute: path.to_str().map(str::to_owned), deck: None });
    }
    let root = Root::new(&folder.root)?;
    let (relative, _) = root.open_file(path)?;
    let absolute = root.path.join(relative);
    let deck = (lookup_deck && !crate::tex_editor::is_tex(Path::new(path)))
        .then(|| {
            app.graph
                .deck_for_file(&folder.root, &app.state_dir, &absolute)
        })
        .flatten();
    Ok(ResolvedFile {
        absolute: absolute.to_str().map(str::to_owned),
        deck,
    })
}

/// Open a canonical path from the workspace descriptor, without following symlinks.
pub(crate) fn open_resolved_path(project: &Path, path: &Path) -> Result<File> {
    let root = Root::new(project)?;
    root.open(path.strip_prefix(&root.path)?, READ_FILE)
}

#[derive(serde::Deserialize)]
pub(crate) struct DownloadQuery {
    workspace: Option<String>,
    folder: Option<String>,
    path: String,
}

pub(crate) async fn download(
    State(app): State<Arc<App>>,
    Query(query): Query<DownloadQuery>,
) -> Result<Response, StatusCode> {
    let (app, folder) = app
        .route_folder(query.workspace, query.folder.as_deref())
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let is_attachment = fuzukue_proto::is_inbox_upload_path(Path::new(&query.path));
    let file = tokio::task::spawn_blocking(move || -> Result<_> {
        if is_attachment {
            return crate::inbox::open_attachment(&folder.root, &app.state_dir, &query.path);
        }
        let (_, file) = Root::new(&folder.root)?.open_file(&query.path)?;
        Ok(file)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::NOT_FOUND)?;
    stream_file(file)
}

pub(crate) fn stream_file(file: File) -> Result<Response, StatusCode> {
    stream_file_with_limit(file, None)
}

pub(crate) fn stream_file_with_limit(file: File, limit: Option<u64>) -> Result<Response, StatusCode> {
    let size = file.metadata().map_err(|_| StatusCode::NOT_FOUND)?.len();
    if limit.is_some_and(|limit| size > limit) {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let reader = tokio::fs::File::from_std(file).take(size);
    let body = Body::from_stream(futures_util::stream::try_unfold(reader, download_chunk));
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        body,
    )
        .into_response())
}

async fn download_chunk(
    mut reader: Take<tokio::fs::File>,
) -> std::io::Result<Option<(Vec<u8>, Take<tokio::fs::File>)>> {
    let mut bytes = vec![0; 64 * 1024];
    let size = reader.read(&mut bytes).await?;
    bytes.truncate(size);
    Ok((size != 0).then_some((bytes, reader)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    #[test]
    fn creates_a_markdown_document_without_overwriting_or_following_links() {
        let dir = TestDir::new();
        assert_eq!(new_document(dir.path(), "Notes".into()).unwrap(), "Notes.md");
        assert_eq!(std::fs::read(dir.path().join("Notes.md")).unwrap(), b"");
        dir.write("Notes.md", "existing");
        assert!(new_document(dir.path(), "Notes.md".into()).is_err());
        assert_eq!(std::fs::read(dir.path().join("Notes.md")).unwrap(), b"existing");
        assert!(new_document(dir.path(), "../outside.md".into()).is_err());
        std::os::unix::fs::symlink(dir.path().join("other.md"), dir.path().join("link.md")).unwrap();
        assert!(new_document(dir.path(), "link.md".into()).is_err());
        assert!(!dir.path().join("other.md").exists());
    }

    #[test]
    fn streaming_limit_applies_only_when_requested() {
        let dir = TestDir::new();
        dir.write("file.txt", "12345");
        let open = || File::open(dir.path().join("file.txt")).unwrap();
        assert!(stream_file_with_limit(open(), Some(4)).is_err());
        assert!(stream_file_with_limit(open(), Some(5)).is_ok());
        assert!(stream_file(open()).is_ok());
    }

    #[test]
    fn rejects_traversal_and_absolute_paths() {
        let dir = TestDir::new();
        dir.write("file.txt", "text");
        let root = Root::new(dir.path()).unwrap();
        for path in [
            "../file.txt",
            "dir/../file.txt",
            "/file.txt",
            "C:/file.txt",
            r"..\file.txt",
        ] {
            assert!(root.open_file(path).is_err(), "{path}");
            assert!(list(dir.path(), path, true).is_err(), "{path}");
        }
    }

    #[test]
    fn rejects_symlink_escape_and_avoids_search_cycles() {
        let dir = TestDir::new();
        let outside = TestDir::new();
        dir.write("nested/inside.txt", "");
        outside.write("outside.txt", "");
        std::os::unix::fs::symlink(outside.path(), dir.path().join("escape")).unwrap();
        std::os::unix::fs::symlink("nested", dir.path().join("alias")).unwrap();
        std::os::unix::fs::symlink("..", dir.path().join("nested/cycle")).unwrap();

        assert!(list(dir.path(), "escape", true).is_err());
        assert!(Root::new(dir.path())
            .unwrap()
            .open_file("escape/outside.txt")
            .is_err());
        let names: Vec<_> = list(dir.path(), "alias", false)
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        assert_eq!(names, ["alias/cycle", "alias/inside.txt"]);
        let matches = find(dir.path(), "txt", false, &[]).unwrap();
        assert_eq!(matches.entries.len(), 2);
        assert!(!matches.truncated);
        assert!(matches.entries.iter().all(|file| file.name == "inside.txt"));
    }

    #[test]
    fn hides_dot_paths_and_build_directories_by_default() {
        let dir = TestDir::new();
        for file in [
            ".git/config",
            "target/bin",
            "node_modules/main",
            ".fuzukue/state",
            ".env",
            "readme",
        ] {
            dir.write(file, "");
        }
        std::os::unix::fs::symlink(".git", dir.path().join("alias")).unwrap();
        assert_eq!(list(dir.path(), "", false).unwrap().entries.len(), 1);
        assert_eq!(list(dir.path(), "", true).unwrap().entries.len(), 7);
        dir.write(".fuzukue/inbox/2026-11-19/upload.txt", "workspace attachment");
        let private = list(dir.path(), ".fuzukue", true).unwrap();
        assert_eq!(private.entries.len(), 1);
        assert_eq!(private.entries[0].path, ".fuzukue/state");
        assert_eq!(
            find(dir.path(), "", false, &[]).unwrap().entries[0].name,
            "readme"
        );
        assert!(list(dir.path(), "alias", false).is_err());
    }

    #[test]
    fn orders_directories_first_and_names_naturally() {
        let dir = TestDir::new();
        for path in [
            "A.txt",
            "z10/file",
            "z2/file",
            "page10.md",
            "page2.md",
            "page100000000000000000000.md",
        ] {
            dir.write(path, "");
        }
        let page = list(dir.path(), "", false).unwrap();
        let names: Vec<_> = page
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "z2",
                "z10",
                "A.txt",
                "page2.md",
                "page10.md",
                "page100000000000000000000.md"
            ]
        );
    }

    #[test]
    fn caps_listing_and_search_results() {
        let dir = TestDir::new();
        for number in 0..=LIST_LIMIT {
            dir.write(&format!("file{number}"), "");
        }
        let page = list(dir.path(), "", false).unwrap();
        assert_eq!(page.entries.len(), LIST_LIMIT);
        assert!(page.truncated);
        let page = find(dir.path(), "file", false, &[]).unwrap();
        assert_eq!(page.entries.len(), SEARCH_RESULTS);
        assert!(page.truncated);
    }

    #[test]
    fn stops_scanning_at_the_file_budget() {
        let dir = TestDir::new();
        dir.write("one.txt", "");
        dir.write("two.txt", "");
        let root = Root::new(dir.path()).unwrap();
        let mut search = Search {
            root: &root,
            hidden: false,
            query: "txt".into(),
            recent: &[],
            files: SEARCH_LIMIT - 1,
            directories: 0,
            truncated: false,
            matches: Vec::new(),
        };
        search.visit("", PathBuf::new(), &mut Vec::new()).unwrap();
        assert_eq!(search.files, SEARCH_LIMIT);
        assert_eq!(search.matches.len(), 1);
        assert!(search.truncated);
    }

    #[test]
    fn resolves_markdown_tex_and_bibliography_to_their_deck() {
        let dir = TestDir::new();
        let state = TestDir::new();
        dir.write("book/deck.toml", "kind = 'book'\nbibliography = 'refs.bib'");
        dir.write(
            "book/cards/thm/card.md",
            "---\nid: thm\nkind: theorem\n---\nTheorem.",
        );
        dir.write("book/cards/thm/statement.tex", "Statement.");
        dir.write("book/refs.bib", "@book{bk, title={Book}}");
        dir.write("README.md", "# Workspace");
        let graph = crate::graph::WorkspaceGraph::default();
        for path in ["book/cards/thm/card.md", "book/cards/thm/statement.tex"] {
            let deck = graph
                .deck_for_file(dir.path(), state.path(), &dir.path().join(path))
                .unwrap();
            assert_eq!(deck.path, "book");
            assert_eq!(deck.card.as_deref(), Some("thm"));
        }
        let deck = graph
            .deck_for_file(dir.path(), state.path(), &dir.path().join("book/refs.bib"))
            .unwrap();
        assert_eq!(deck.path, "book");
        assert_eq!(deck.card, None);
        assert!(graph
            .deck_for_file(dir.path(), state.path(), &dir.path().join("README.md"))
            .is_none());
    }

    #[tokio::test]
    async fn downloads_only_authenticated_workspace_files_and_streams_large_files() -> Result<()> {
        use axum::{body::to_bytes, extract::ConnectInfo, http::Request, Extension};
        use futures_util::StreamExt as _;
        use tower::ServiceExt;

        let project = TestDir::new();
        let state = TestDir::new();
        project.write("資料 100%.png", "image bytes");
        let large_size = 320 * 1024 * 1024;
        File::create(project.path().join("large.bin"))?.set_len(large_size)?;
        let app = Arc::new(Workspace::new(
            project.path().into(),
            "127.0.0.1:7878".into(),
            state.path().into(),
            Arc::new(crate::Hub::new()),
        ));
        let workspace = app.id.clone();
        let token = crate::remote::ensure_token(state.path(), false)?;
        let access = crate::remote::Access::new(state.path(), Default::default())?;
        let peer: std::net::SocketAddr = "192.168.1.25:1234".parse()?;
        let router =
            crate::router(App::fixture(app), Arc::new(access)).layer(Extension(ConnectInfo(peer)));
        let request = |path: &str, authorized: bool| {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("workspace", &workspace)
                .append_pair("path", path)
                .finish();
            let mut request = Request::get(format!("/file?{query}"));
            if authorized {
                request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
            }
            request.body(Body::empty()).unwrap()
        };

        let forbidden = router
            .clone()
            .oneshot(request("資料 100%.png", false))
            .await?;
        assert_eq!(forbidden.status(), StatusCode::UNAUTHORIZED);
        let file = router
            .clone()
            .oneshot(request("資料 100%.png", true))
            .await?;
        assert_eq!(file.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(file.into_body(), 100).await?.as_ref(),
            b"image bytes"
        );
        let outside = router
            .clone()
            .oneshot(request("../資料 100%.png", true))
            .await?;
        assert_eq!(outside.status(), StatusCode::NOT_FOUND);
        let large = router.oneshot(request("large.bin", true)).await?;
        assert_eq!(large.status(), StatusCode::OK);
        assert_eq!(large.headers()["content-length"], large_size.to_string());
        let first = large.into_body().into_data_stream().next().await.unwrap()?;
        assert_eq!(first.len(), 64 * 1024);
        Ok(())
    }

    #[test]
    fn ranks_recent_then_prefix_then_subsequence() {
        let dir = TestDir::new();
        for path in [
            "docs/Reader.md",
            "guides/myreadme.md",
            "r_e_a_d.md",
            "misc.txt",
        ] {
            dir.write(path, "");
        }
        let page = find(dir.path(), "rEaD", false, &["r_e_a_d.md".into()]).unwrap();
        let paths: Vec<_> = page
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert_eq!(
            paths,
            ["r_e_a_d.md", "docs/Reader.md", "guides/myreadme.md"]
        );
        assert!(score("docre", "docs/Reader.md").is_some());
    }
}
