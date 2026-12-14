//! Classify working entries without dereferencing links. Only create links after
//! all ordinary files have been written into the private destination.
use super::{excluded_input, relative};
use crate::{Error, ExcludedInput, InputKind, RunSettings};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

pub(crate) fn refused(path: &Path, kind: InputKind) -> Error {
    Error::InputRefused {
        path: path.to_string_lossy().into_owned(),
        kind,
    }
}

pub(super) enum Entry<T> {
    File(T),
    Link(Link),
    BehindLink(PathBuf),
    Other,
    Missing,
}

pub(crate) struct Link {
    pub(crate) target: PathBuf,
    #[cfg(windows)]
    pub(crate) directory: bool,
}

impl Link {
    pub(crate) fn create(&self, path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(&self.target, path);
        #[cfg(windows)]
        if self.directory {
            std::os::windows::fs::symlink_dir(&self.target, path)
        } else {
            std::os::windows::fs::symlink_file(&self.target, path)
        }
    }

    pub(crate) fn read(path: &Path, _kind: fs::FileType) -> io::Result<Self> {
        #[cfg(windows)]
        use std::os::windows::fs::FileTypeExt;
        Ok(Self {
            target: fs::read_link(path)?,
            #[cfg(windows)]
            directory: _kind.is_symlink_dir(),
        })
    }
}

#[derive(Default)]
pub(crate) struct SpecialInputs {
    pub(crate) excluded: BTreeMap<PathBuf, InputKind>,
    pub(crate) links: BTreeMap<PathBuf, Link>,
    pub(crate) directories: BTreeSet<PathBuf>,
}

impl SpecialInputs {
    pub(crate) fn record_parents(&mut self, path: &Path) {
        for parent in path.ancestors().skip(1) {
            if self.directories.contains(parent) {
                break;
            }
            self.directories.insert(parent.to_owned());
        }
    }

    pub(super) fn take<T>(&mut self, path: &Path, entry: Entry<T>) -> Option<T> {
        match entry {
            Entry::File(file) => {
                self.record_parents(path);
                return Some(file);
            }
            Entry::BehindLink(parent) => {
                // A tracked directory was replaced by a link. Git can still list
                // its old children. The parent, if eligible, sorts before them.
                if !self.links.contains_key(&parent) {
                    self.excluded.insert(parent, InputKind::Symlink);
                }
            }
            Entry::Link(link) => {
                self.links.insert(path.to_owned(), link);
            }
            Entry::Other => {
                self.excluded.insert(path.to_owned(), InputKind::Other);
            }
            Entry::Missing => {}
        }
        None
    }

    pub(crate) fn exclusions(&self) -> Vec<ExcludedInput> {
        self.excluded
            .iter()
            .map(|(path, &kind)| ExcludedInput {
                path: path.clone(),
                kind,
            })
            .collect()
    }

    // Resolve only the recorded target text. In particular, `dir/up/../x`
    // can leave the copy when `dir/up` is itself a link to `..`.
    fn resolve(&self, path: &Path, settings: &RunSettings) -> Option<PathBuf> {
        let mut resolved = path.parent().unwrap().to_owned();
        let mut pending = vec![self.links[path].target.components()];
        let mut expansions = 1;
        while let Some(parts) = pending.last_mut() {
            match parts.next() {
                None => {
                    pending.pop();
                }
                Some(Component::CurDir) => {}
                Some(Component::ParentDir) => {
                    // Never count an unknown spelling as a real directory. On a
                    // case-insensitive volume it might be an alias for a link.
                    if !self.directories.contains(&resolved) || !resolved.pop() {
                        return None;
                    }
                }
                Some(Component::Normal(name)) => {
                    resolved.push(name);
                    if !relative(&resolved)
                        || excluded_input(settings, &resolved)
                        || crate::build_copies::generated(&resolved)
                        || self.excluded.contains_key(&resolved)
                    {
                        return None;
                    }
                    if let Some(link) = self.links.get(&resolved) {
                        expansions += 1;
                        if expansions > 40 {
                            return None;
                        }
                        resolved.pop();
                        pending.push(link.target.components());
                    }
                }
                // Absolute targets would still address the original host after copying.
                _ => return None,
            }
        }
        Some(resolved)
    }

    pub(crate) fn filter(&mut self, settings: &RunSettings) {
        let paths: Vec<_> = self.links.keys().cloned().collect();
        for path in &paths {
            self.record_parents(path);
        }
        for path in paths {
            let Some(_target) = self.resolve(&path, settings) else {
                self.links.remove(&path);
                self.excluded.insert(path, InputKind::Symlink);
                continue;
            };
            // Git commits store target text but no directory bit.
            #[cfg(windows)]
            if self.directories.contains(&_target) {
                self.links.get_mut(&path).unwrap().directory = true;
            }
        }
    }

    pub(crate) fn write_links(&self, destination: &Path) -> Result<(), Error> {
        // Make every parent first so no directory operation can walk a new link.
        for path in self.links.keys() {
            fs::create_dir_all(destination.join(path.parent().unwrap()))
                .map_err(|_| refused(path, InputKind::Symlink))?;
        }
        for (path, link) in &self.links {
            link.create(&destination.join(path))
                .map_err(|_| refused(path, InputKind::Symlink))?;
        }
        Ok(())
    }

    pub(super) fn finish(
        mut self,
        settings: &RunSettings,
        destination: Option<&Path>,
        digest: &mut Sha256,
    ) -> Result<Vec<ExcludedInput>, Error> {
        self.filter(settings);
        for (path, link) in &self.links {
            digest.update(b"symlink\0");
            for value in [path, &link.target] {
                let bytes = value.as_os_str().as_encoded_bytes();
                digest.update((bytes.len() as u64).to_le_bytes());
                digest.update(bytes);
            }
            #[cfg(windows)]
            digest.update([link.directory as u8]);
        }
        if let Some(destination) = destination {
            self.write_links(destination)?;
        }
        Ok(self.exclusions())
    }
}

#[cfg(unix)]
pub(super) fn inspect(root: &Path, path: &Path) -> Result<Entry<File>, Error> {
    use rustix::fs::{open, openat, readlinkat, statat, AtFlags, FileType, Mode, OFlags};
    use rustix::io::Errno;
    use std::os::unix::ffi::OsStringExt;

    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut directory =
        open(root, flags | OFlags::DIRECTORY, Mode::empty()).map_err(io::Error::from)?;
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(name)) = parts.next() {
        if parts.peek().is_some() {
            // Pin each parent so a concurrent rename cannot redirect a later operation.
            directory = match openat(&directory, name, flags | OFlags::DIRECTORY, Mode::empty()) {
                Ok(fd) => fd,
                Err(Errno::NOENT) => return Ok(Entry::Missing),
                Err(Errno::LOOP | Errno::NOTDIR) => {
                    let stat = statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)
                        .map_err(|_| Error::StaleVersion)?;
                    if FileType::from_raw_mode(stat.st_mode).is_symlink() {
                        let parent = path.ancestors().nth(parts.count()).unwrap();
                        return Ok(Entry::BehindLink(parent.to_owned()));
                    }
                    return Err(Error::OutsideWorkspace);
                }
                Err(error) => return Err(io::Error::from(error).into()),
            };
            continue;
        }
        let stat = match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(Entry::Missing),
            Err(error) => return Err(io::Error::from(error).into()),
        };
        let kind = FileType::from_raw_mode(stat.st_mode);
        if kind.is_symlink() {
            let text = readlinkat(&directory, name, Vec::new()).map_err(|error| match error {
                Errno::NOENT | Errno::INVAL => Error::StaleVersion,
                _ => refused(path, InputKind::Symlink),
            })?;
            let target = std::ffi::OsString::from_vec(text.into_bytes()).into();
            return Ok(Entry::Link(Link { target }));
        }
        if !kind.is_file() {
            return Ok(Entry::Other);
        }
        let file = match openat(
            &directory,
            name,
            flags | OFlags::NONBLOCK | OFlags::NOCTTY,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(Errno::NOENT | Errno::LOOP) => return Err(Error::StaleVersion),
            Err(error) => return Err(io::Error::from(error).into()),
        };
        if !file.metadata()?.is_file() {
            return Err(Error::StaleVersion);
        }
        return Ok(Entry::File(file));
    }
    Err(Error::OutsideWorkspace)
}

#[cfg(windows)]
pub(super) fn inspect(root: &Path, path: &Path) -> Result<Entry<File>, Error> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let mut current = root.to_owned();
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(name)) = parts.next() {
        current.push(name);
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Entry::Missing),
            Err(error) => return Err(error.into()),
        };
        let reparse = metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        if parts.peek().is_some() {
            if metadata.is_symlink() {
                return Ok(Entry::BehindLink(
                    current.strip_prefix(root).unwrap().to_owned(),
                ));
            }
            if !metadata.is_dir() || reparse {
                return Err(Error::OutsideWorkspace);
            }
            continue;
        }
        if metadata.is_symlink() {
            return Link::read(&current, metadata.file_type())
                .map(Entry::Link)
                .map_err(|_| refused(path, InputKind::Symlink));
        }
        if reparse || !metadata.is_file() {
            return Ok(Entry::Other);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&current)?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Error::StaleVersion);
        }
        return Ok(Entry::File(file));
    }
    Err(Error::OutsideWorkspace)
}
