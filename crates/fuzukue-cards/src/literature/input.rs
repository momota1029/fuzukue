use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};

use super::format::{self, ParsedYaml, YamlBudget};

pub(super) const FILE_LIMIT: usize = 4 * 1024 * 1024;
const TOTAL_LIMIT: usize = 64 * 1024 * 1024;
const ENTRY_LIMIT: usize = 40_000;
const HEADER_LIMIT: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Directory,
    File,
    Other,
}

type Children = Vec<(OsString, Kind)>;

#[derive(Default)]
pub(super) struct Snapshot {
    files: BTreeMap<(PathBuf, bool), Option<[u8; 32]>>,
    directories: BTreeMap<PathBuf, Option<Children>>,
    originals: BTreeMap<PathBuf, bool>,
}

impl Snapshot {
    pub(super) fn matches(&self, root: &Path) -> Result<bool> {
        let mut input = Input::at(root)?;
        for (path, expected) in &self.directories {
            if &input.children(path)? != expected {
                return Ok(false);
            }
        }
        for ((path, header), expected) in &self.files {
            let text = input.read_text(path, *header)?;
            if &digest(&text) != expected {
                return Ok(false);
            }
        }
        for (path, expected) in &self.originals {
            if input.original(path) != *expected {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn digest(text: &Option<String>) -> Option<[u8; 32]> {
    text.as_ref()
        .map(|text| Sha256::digest(text.as_bytes()).into())
}

pub(super) struct Input<'a> {
    root: &'a Path,
    bytes: usize,
    entries: usize,
    pub(super) yaml_budget: YamlBudget,
    pub(super) snapshot: Option<Snapshot>,
}

impl<'a> Input<'a> {
    pub(super) fn new(root: &'a Path) -> Result<Self> {
        if root.is_absolute() {
            // open_directory checks every component, including the root itself.
            return Self::at(root);
        }
        ensure!(
            checked_metadata(Path::new("."), root)?.is_some_and(|m| m.is_dir()),
            "{}: expected a directory",
            root.display()
        );
        Self::at(root)
    }

    pub(super) fn at(root: &'a Path) -> Result<Self> {
        ensure!(
            open_directory(root).is_ok(),
            "{}: expected an ordinary directory",
            root.display()
        );
        Ok(Self {
            root,
            bytes: 0,
            entries: 0,
            yaml_budget: YamlBudget::default(),
            snapshot: None,
        })
    }

    pub(super) fn parse_yaml(&mut self, text: &str) -> Result<ParsedYaml> {
        format::parse_yaml(text, &mut self.yaml_budget)
    }

    pub(super) fn list(&mut self, relative: &Path, extension: &str) -> Result<Vec<PathBuf>> {
        self.list_extensions(relative, &[extension])
    }

    pub(super) fn list_extensions(
        &mut self,
        relative: &Path,
        extensions: &[&str],
    ) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for (name, kind) in self.children(relative)?.unwrap_or_default() {
            let path = relative.join(name);
            ensure!(
                kind != Kind::Other,
                "{}: symbolic links and special files are unsupported",
                path.display()
            );
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| extensions.contains(&ext))
            {
                ensure!(
                    kind == Kind::File,
                    "{}: expected a regular file",
                    path.display()
                );
                paths.push(path);
            }
        }
        Ok(paths)
    }

    pub(super) fn children(&mut self, relative: &Path) -> Result<Option<Children>> {
        let children = self.read_children(relative)?;
        if let Some(snapshot) = &mut self.snapshot {
            snapshot
                .directories
                .insert(relative.into(), children.clone());
        }
        Ok(children)
    }

    fn read_children(&mut self, relative: &Path) -> Result<Option<Children>> {
        let Some(metadata) = checked_metadata(self.root, relative)? else {
            return Ok(None);
        };
        ensure!(
            metadata.is_dir(),
            "{}: expected a directory",
            relative.display()
        );
        let mut children = Vec::new();
        let path = self.root.join(relative);
        #[cfg(unix)]
        let entries = {
            use rustix::fs::{statat, AtFlags, Dir, FileType};
            use std::os::unix::ffi::OsStrExt;
            let dir = open_directory(&path)?;
            Dir::read_from(&dir)?.filter_map(move |entry| -> Option<Result<(OsString, Kind)>> {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => return Some(Err(error.into())),
                };
                let name = entry.file_name();
                if matches!(name.to_bytes(), b"." | b"..") {
                    return None;
                }
                let kind = match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(stat) => match FileType::from_raw_mode(stat.st_mode) {
                        FileType::RegularFile => Kind::File,
                        FileType::Directory => Kind::Directory,
                        _ => Kind::Other,
                    },
                    Err(error) => return Some(Err(error.into())),
                };
                Some(Ok((
                    std::ffi::OsStr::from_bytes(name.to_bytes()).to_owned(),
                    kind,
                )))
            })
        };
        #[cfg(not(unix))]
        let entries = fs::read_dir(&path)?.map(|entry| -> Result<_> {
            let entry = entry?;
            let kind = if entry.file_type()?.is_file() {
                Kind::File
            } else if entry.file_type()?.is_dir() {
                Kind::Directory
            } else {
                Kind::Other
            };
            Ok((entry.file_name(), kind))
        });
        for entry in entries {
            self.entries += 1;
            ensure!(
                self.entries <= ENTRY_LIMIT,
                "too many directory entries (limit {ENTRY_LIMIT})"
            );
            children.push(
                entry.with_context(|| {
                    format!("{}: cannot read directory entry", relative.display())
                })?,
            );
        }
        children.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(Some(children))
    }

    pub(super) fn read_optional(&mut self, relative: &Path) -> Result<Option<String>> {
        self.read_text(relative, false)
    }

    pub(super) fn read(&mut self, relative: &Path) -> Result<String> {
        self.read_optional(relative)?
            .with_context(|| format!("{}: missing input file", relative.display()))
    }

    pub(super) fn read_header(&mut self, relative: &Path) -> Result<Option<String>> {
        self.read_text(relative, true)
    }

    pub(super) fn original(&mut self, relative: &Path) -> bool {
        let valid = open_file(&self.root.join(relative)).is_ok();
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.originals.insert(relative.into(), valid);
        }
        valid
    }

    fn read_text(&mut self, relative: &Path, header: bool) -> Result<Option<String>> {
        let text = checked_metadata(self.root, relative)?
            .map(|_| self.read_file(relative, header))
            .transpose()
            .with_context(|| format!("{}: cannot read literature input", relative.display()))?;
        if let Some(snapshot) = &mut self.snapshot {
            snapshot
                .files
                .insert((relative.into(), header), digest(&text));
        }
        Ok(text)
    }

    fn read_file(&mut self, relative: &Path, header: bool) -> Result<String> {
        let name = relative.display();
        let file = open_file(&self.root.join(relative))?;
        let remaining = TOTAL_LIMIT - self.bytes;
        if header {
            // Read only the opening delimiter and the bounded header. Body-only
            // edits in an imported card leave the snapshot unchanged.
            let limit = HEADER_LIMIT.min(remaining);
            let mut reader = BufReader::new(file.take(limit as u64 + 1));
            let mut line = Vec::new();
            (&mut reader).take(8).read_until(b'\n', &mut line)?;
            let opening = line.len();
            ensure!(
                opening <= limit,
                "evidence input exceeds the aggregate limit"
            );
            if trim_line(&line)
                .strip_prefix(b"\xef\xbb\xbf")
                .unwrap_or(trim_line(&line))
                != b"---"
            {
                self.bytes += opening;
                return Ok(String::new());
            }
            let mut raw = Vec::new();
            loop {
                line.clear();
                let read = reader.read_until(b'\n', &mut line)?;
                ensure!(
                    read > 0 && opening + raw.len() + read <= limit,
                    "incomplete or oversized front matter"
                );
                if matches!(trim_line(&line), b"---" | b"...") {
                    self.bytes += opening + raw.len() + read;
                    return Ok(String::from_utf8(raw)?);
                }
                raw.extend_from_slice(&line);
            }
        }
        let limit = FILE_LIMIT.min(remaining);
        ensure!(
            file.metadata()?.len() <= limit as u64,
            "{name}: input exceeds the byte budget ({limit} remaining for this file)"
        );
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("{name}: cannot read file"))?;
        ensure!(
            bytes.len() <= limit,
            "{name}: input exceeds the byte budget ({limit} remaining for this file)"
        );
        self.bytes += bytes.len();
        String::from_utf8(bytes).with_context(|| format!("{name}: expected UTF-8"))
    }
}

fn trim_line(mut line: &[u8]) -> &[u8] {
    while line.last().is_some_and(u8::is_ascii_whitespace) {
        line = &line[..line.len() - 1];
    }
    line
}

pub(super) fn open_file(path: &Path) -> Result<File> {
    let file = open_path(path, false)?;
    ensure!(file.metadata()?.is_file(), "expected a regular file");
    Ok(file)
}

pub(super) fn open_directory(path: &Path) -> Result<File> {
    open_path(path, true)
}

#[cfg(unix)]
fn open_path(path: &Path, directory: bool) -> Result<File> {
    use rustix::fs::{open, openat, Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let mut fd = open(
        if path.is_absolute() { "/" } else { "." },
        flags | OFlags::DIRECTORY,
        Mode::empty(),
    )?;
    let mut parts = path
        .components()
        .filter(|part| !matches!(part, Component::RootDir | Component::CurDir))
        .peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            anyhow::bail!("expected an ordinary path")
        };
        let flags = if directory || parts.peek().is_some() {
            flags | OFlags::DIRECTORY
        } else {
            flags
        };
        fd = openat(&fd, name, flags, Mode::empty())?;
    }
    Ok(fd.into())
}

#[cfg(not(unix))]
fn open_path(path: &Path, directory: bool) -> Result<File> {
    use std::fs::OpenOptions;
    #[cfg(windows)]
    use std::os::windows::fs::OpenOptionsExt;
    for part in path.ancestors().filter(|part| !part.as_os_str().is_empty()) {
        let metadata = fs::symlink_metadata(part)?;
        ensure!(!metadata.is_symlink(), "symbolic links are unsupported");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                metadata.file_attributes() & 0x400 == 0,
                "reparse points are unsupported"
            );
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    options.custom_flags(0x00200000 | if directory { 0x02000000 } else { 0 });
    let file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            file.metadata()?.file_attributes() & 0x400 == 0,
            "reparse points are unsupported"
        );
    }
    ensure!(
        file.metadata()?.is_dir() == directory,
        "unexpected file type"
    );
    Ok(file)
}

pub(super) fn checked_metadata(base: &Path, relative: &Path) -> Result<Option<Metadata>> {
    ensure!(
        !relative.as_os_str().is_empty()
            && relative.components().all(|c| match c {
                Component::CurDir => true,
                Component::Normal(name) => name.to_str().is_some_and(|s| {
                    !s.contains(['\\', ':'])
                        && !s.chars().any(char::is_control)
                        && !(cfg!(windows) && s.ends_with([' ', '.']))
                }),
                _ => false,
            }),
        "{}: expected a scoped relative path",
        relative.display()
    );
    let mut full = base.to_owned();
    let mut metadata = None;
    for component in relative.components() {
        full.push(component);
        let current = match fs::symlink_metadata(&full) {
            Ok(current) => current,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("{}: cannot inspect path", relative.display()));
            }
        };
        ensure!(
            !current.is_symlink(),
            "{}: symbolic links are unsupported",
            relative.display()
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                current.file_attributes() & 0x400 == 0, // FILE_ATTRIBUTE_REPARSE_POINT
                "{}: reparse points are unsupported",
                relative.display()
            );
        }
        metadata = Some(current);
    }
    Ok(metadata)
}
