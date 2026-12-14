use crate::paths::{git_path, relative};
use crate::{CommitId, Error, ExcludedInput, InputKind, RunSettings};

mod inputs;
use inputs::{inspect, Entry};
pub(crate) use inputs::{refused, Link, SpecialInputs};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Identity {
    #[serde(with = "crate::paths")]
    pub(crate) common: PathBuf,
    root_key: EntryKey,
    common_key: EntryKey,
    #[serde(default)]
    pub(crate) plain_directory: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct EntryKey {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(windows)]
    created: Option<std::time::SystemTime>,
}

impl EntryKey {
    fn of(metadata: Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            }
        }
        #[cfg(windows)]
        Self {
            created: metadata.created().ok(),
        }
    }
}

impl Identity {
    pub(crate) fn shares_repository(&self, other: &Self) -> bool {
        if self.common == other.common {
            return true;
        }
        #[cfg(unix)]
        return self.common_key == other.common_key;
        #[cfg(windows)]
        false
    }
}

pub(crate) fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub(crate) fn identify(input: &Path) -> Result<(PathBuf, Identity), Error> {
    identify_inner(input).map_err(|_| Error::InvalidRoot)
}

fn identify_inner(input: &Path) -> Result<(PathBuf, Identity), Error> {
    if !input.is_absolute() {
        return Err(Error::InvalidRoot);
    }
    let input: PathBuf = input.components().collect();
    if !fs::symlink_metadata(&input)?.file_type().is_dir() {
        return Err(Error::InvalidRoot);
    }
    let root = input.canonicalize()?;
    let top = git_line(
        &root,
        &["rev-parse", "--path-format=absolute", "--show-toplevel"],
    )?;
    if git_path(top)?.canonicalize()? != root {
        return Err(Error::InvalidRoot);
    }
    let common = git_line(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = git_path(common)?.canonicalize()?;
    let identity = Identity {
        root_key: EntryKey::of(fs::metadata(&root)?),
        common_key: EntryKey::of(fs::metadata(&common)?),
        common,
        plain_directory: false,
    };
    Ok((root, identity))
}

pub(crate) fn identify_directory(input: &Path) -> Result<(PathBuf, Identity), Error> {
    if !input.is_absolute() { return Err(Error::InvalidRoot); }
    let root = input.canonicalize()?;
    if let Ok(identity) = identify(&root) {
        return Ok(identity);
    }
    if root.join(".git").symlink_metadata().is_ok() {
        return Err(Error::InvalidRoot);
    }
    plain_identity(root)
}

fn plain_identity(root: PathBuf) -> Result<(PathBuf, Identity), Error> {
    let metadata = fs::metadata(&root)?;
    if !metadata.is_dir() { return Err(Error::InvalidRoot); }
    let key = EntryKey::of(metadata);
    let identity = Identity {
        common: root.clone(), root_key: key.clone(), common_key: key, plain_directory: true,
    };
    Ok((root, identity))
}

pub(crate) fn verify(root: &Path, expected: &Identity) -> Result<(), Error> {
    let (actual_root, actual) = if expected.plain_directory {
        plain_identity(root.canonicalize()?)?
    } else {
        identify(root)?
    };
    if root != actual_root || expected != &actual {
        return Err(Error::InvalidRoot);
    }
    Ok(())
}

pub(crate) fn has_unmerged(root: &Path) -> Result<bool, Error> {
    Ok(!git_bytes(root, &["ls-files", "--unmerged", "-z"])?.is_empty())
}

pub(crate) fn command_path(path: &Path) -> Cow<'_, OsStr> {
    // Git for Windows expects ordinary drive paths in repository overrides.
    #[cfg(windows)]
    return Cow::Owned(crate::windows::native_path(path).into_os_string());
    #[cfg(not(windows))]
    Cow::Borrowed(path.as_os_str())
}

pub(crate) fn command_with_index(work: &Path, git_dir: &Path, index: &Path) -> Command {
    let mut git = command(work);
    git.env("GIT_DIR", command_path(git_dir))
        .env("GIT_WORK_TREE", command_path(work))
        .env("GIT_INDEX_FILE", command_path(index));
    git
}

pub(crate) fn command(root: &Path) -> Command {
    let mut command = Command::new("git");
    #[cfg(windows)]
    let hooks_path = "core.hooksPath=%(prefix)//dev/null";
    #[cfg(not(windows))]
    let hooks_path = "core.hooksPath=/dev/null";
    command.current_dir(root).stdin(Stdio::null()).args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        hooks_path,
        "--literal-pathspecs",
    ]);
    #[cfg(windows)]
    command.args(["-c", "core.longpaths=true"]);
    for (name, _) in
        std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_"))
    {
        command.env_remove(name);
    }
    command.env("GIT_OPTIONAL_LOCKS", "0");
    command
}

pub(crate) fn read_command(root: &Path) -> Command {
    let mut git = command(root);
    git.arg("--no-pager").envs([
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_ALLOW_PROTOCOL", ""),
        ("GIT_TERMINAL_PROMPT", "0"),
    ]);
    git
}

fn git(root: &Path, args: &[&str], paths: &[PathBuf]) -> io::Result<Output> {
    command(root).args(args).args(paths).output()
}

fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let output = git(root, args, &[])?;
    if !output.status.success() {
        return Err(Error::InvalidRoot);
    }
    Ok(output.stdout)
}

fn git_line(root: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let mut bytes = git_bytes(root, args)?;
    if bytes.pop() != Some(b'\n') {
        return Err(Error::InvalidRoot);
    }
    #[cfg(windows)]
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(bytes)
}

fn base_commit(root: &Path) -> Result<Option<CommitId>, Error> {
    let output = git(root, &["rev-parse", "--verify", "--quiet", "HEAD"], &[])?;
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(Error::InvalidRoot);
    }
    let hash = String::from_utf8(output.stdout).map_err(|_| Error::InvalidRoot)?;
    Ok(Some(CommitId(hash.trim_end().to_owned())))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Fingerprint {
    pub(crate) base: Option<CommitId>,
    digest: [u8; 32],
}

#[derive(Eq, PartialEq)]
pub(crate) struct Capture {
    pub(crate) fingerprint: Fingerprint,
    pub(crate) excluded_inputs: Vec<ExcludedInput>,
    pub(crate) document_limits: crate::DocumentPreflight,
    files: Vec<FileStamp>,
}

#[derive(Eq, PartialEq)]
pub(crate) struct FileStamp {
    entry: EntryKey,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    changed: (i64, i64),
    len: u64,
}

impl FileStamp {
    pub(crate) fn of(metadata: Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            len: metadata.len(),
            entry: EntryKey::of(metadata),
        }
    }
}

#[cfg(test)]
type CaptureHook = Box<dyn FnMut(&Path)>;

#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_CAPTURE_FILE: std::cell::RefCell<Option<CaptureHook>> =
        const { std::cell::RefCell::new(None) };
}

/// Capture Git's tracked and eligible untracked working files, without its metadata.
pub(crate) fn capture(
    root: &Path,
    settings: &RunSettings,
    destination: &Path,
) -> Result<Capture, Error> {
    capture_inner(root, settings, Some(destination), false)
}

/// Fingerprint the same eligible files without creating a temporary copy.
#[cfg(any(windows, test))]
pub(crate) fn fingerprint(root: &Path, settings: &RunSettings) -> Result<Capture, Error> {
    capture_inner(root, settings, None, false)
}

pub(crate) fn capture_directory(root: &Path, settings: &RunSettings, destination: Option<&Path>) -> Result<Capture, Error> {
    capture_inner(root, settings, destination, true)
}

fn capture_inner(
    root: &Path,
    settings: &RunSettings,
    destination: Option<&Path>,
    plain_directory: bool,
) -> Result<Capture, Error> {
    let mut files = BTreeSet::new();
    let mut special = SpecialInputs::default();
    let mut subdirectories = BTreeSet::new();
    let base = if plain_directory {
        let mut directories = vec![PathBuf::new()];
        while let Some(directory) = directories.pop() {
            for entry in fs::read_dir(root.join(directory))? {
                let entry = entry?;
                let path = entry.path().strip_prefix(root).map_err(|_| Error::OutsideWorkspace)?.to_owned();
                if !relative(&path) || excluded_input(settings, &path) || crate::build_copies::generated(&path) {
                    continue;
                }
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    subdirectories.insert(path.clone());
                    directories.push(path);
                } else {
                    files.insert((path.as_os_str().as_encoded_bytes().to_vec(), path));
                }
            }
        }
        None
    } else {
        git_capture_files(root, settings, &mut files, &mut special)?
    };
    files.retain(|(_, path)| {
        !excluded_input(settings, path)
            && !crate::build_copies::generated(path)
            && !path
                .ancestors()
                .any(|part| special.excluded.contains_key(part))
    });
    #[cfg(windows)]
    if let Some(destination) = destination.filter(|_| !plain_directory) {
        return capture_parallel(root, settings, destination, base, files, special);
    }

    let mut digest = Sha256::new();
    for directory in subdirectories {
        special.directories.insert(directory.clone());
        let name = directory.as_os_str().as_encoded_bytes();
        digest.update(b"directory\0");
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name);
        if let Some(destination) = destination { fs::create_dir_all(destination.join(directory))?; }
    }
    let mut document_limits = crate::DocumentPreflight::default();
    let mut stamps = Vec::new();
    for (name, path) in files {
        let Some(mut source) = special.take(&path, capture_entry(root, &path)?) else {
            continue;
        };
        let metadata = source.metadata()?;
        let mode = file_mode(&metadata);
        let stamp = FileStamp::of(metadata);
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name);
        digest.update(mode.to_le_bytes());
        digest.update(stamp.len.to_le_bytes());
        let copied = if let Some(destination) = destination {
            let target = destination.join(&path);
            fs::create_dir_all(target.parent().ok_or(Error::OutsideWorkspace)?)?;
            let copied = io::copy(&mut source, &mut File::create_new(&target)?)?;
            io::copy(&mut File::open(&target)?, &mut digest)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777))?;
            }
            copied
        } else {
            io::copy(&mut source, &mut digest)?
        };
        if copied != stamp.len || FileStamp::of(source.metadata()?) != stamp {
            return Err(Error::StaleVersion);
        }
        document_limits.record(&path, stamp.len);
        stamps.push(stamp);
        #[cfg(test)]
        AFTER_CAPTURE_FILE.with_borrow_mut(|hook| {
            if let Some(hook) = hook {
                hook(&path);
            }
        });
    }

    if !plain_directory && base != base_commit(root)? {
        return Err(Error::StaleVersion);
    }
    Ok(Capture {
        excluded_inputs: special.finish(settings, destination, &mut digest)?,
        fingerprint: Fingerprint {
            base,
            digest: digest.finalize().into(),
        },
        document_limits,
        files: stamps,
    })
}

fn git_capture_files(
    root: &Path,
    settings: &RunSettings,
    files: &mut BTreeSet<(Vec<u8>, PathBuf)>,
    special: &mut SpecialInputs,
) -> Result<Option<CommitId>, Error> {
    let base = base_commit(root)?;
    // Untracked names can themselves look like stage records. Keep them separate.
    let tracked = git_bytes(root, &["ls-files", "--stage", "-z"])?;
    for record in tracked.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let (header, name) = split_record(record)?;
        let path = git_path(name.to_vec())?;
        let kind = input_kind(header);
        if !relative(&path) {
            return Err(refused(&path, kind));
        }
        if kind == InputKind::Gitlink {
            // Even an uninitialized submodule (no directory) is a gitlink.
            special.excluded.insert(path, InputKind::Gitlink);
        } else {
            files.insert((name.to_vec(), path));
        }
    }
    let listed = git_bytes(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    add_paths(files, &listed)?;
    if !settings.allowed_ignored_inputs.is_empty() {
        let ignored = git(
            root, &["ls-files", "--others", "--ignored", "--exclude-standard", "-z", "--"],
            &settings.allowed_ignored_inputs,
        )?;
        if !ignored.status.success() { return Err(Error::InvalidRoot); }
        add_paths(files, &ignored.stdout)?;
    }
    Ok(base)
}

pub(crate) fn input_kind(header: &[u8]) -> InputKind {
    if header.starts_with(b"160000 ") {
        InputKind::Gitlink
    } else if header.starts_with(b"120000 ") {
        InputKind::Symlink
    } else {
        InputKind::Other
    }
}

pub(crate) fn split_record(record: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    let tab = record
        .iter()
        .position(|b| *b == b'\t')
        .ok_or(Error::InvalidRoot)?;
    Ok((&record[..tab], &record[tab + 1..]))
}

fn capture_entry(root: &Path, path: &Path) -> Result<Entry<File>, Error> {
    inspect(root, path).map_err(|error| match error {
        Error::OutsideWorkspace | Error::Unavailable => refused(path, InputKind::Other),
        other => other,
    })
}

// Copy independent files concurrently, then hash the actual copies in Git path order.
// Workers never expose their files to a job, and the caller compares this capture
// with a separate fingerprint before accepting it.
#[cfg(windows)]
fn capture_parallel(
    root: &Path,
    settings: &RunSettings,
    destination: &Path,
    base: Option<CommitId>,
    files: BTreeSet<(Vec<u8>, PathBuf)>,
    mut special: SpecialInputs,
) -> Result<Capture, Error> {
    let files: Vec<_> = files.into_iter().collect();
    let chunk_size = files.len().div_ceil(8).max(1);
    let copied = std::thread::scope(|scope| -> Result<Vec<_>, Error> {
        let workers: Vec<_> = files
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|(_, path)| {
                            let mut source = match capture_entry(root, path)? {
                                Entry::File(file) => file,
                                Entry::Missing => return Ok(Entry::Missing),
                                Entry::Other => return Ok(Entry::Other),
                                Entry::Link(link) => return Ok(Entry::Link(link)),
                                Entry::BehindLink(path) => return Ok(Entry::BehindLink(path)),
                            };
                            let metadata = source.metadata()?;
                            let mode = file_mode(&metadata);
                            let stamp = FileStamp::of(metadata);
                            let target = destination.join(path);
                            fs::create_dir_all(target.parent().ok_or(Error::OutsideWorkspace)?)?;
                            let count = io::copy(&mut source, &mut File::create_new(target)?)?;
                            if count != stamp.len || FileStamp::of(source.metadata()?) != stamp {
                                return Err(Error::StaleVersion);
                            }
                            Ok(Entry::File((stamp, mode)))
                        })
                        .collect::<Result<Vec<_>, Error>>()
                })
            })
            .collect();
        let mut copied = Vec::with_capacity(files.len());
        for worker in workers {
            copied.extend(worker.join().map_err(|_| Error::Unavailable)??);
        }
        Ok(copied)
    })?;
    let mut digest = Sha256::new();
    let mut document_limits = crate::DocumentPreflight::default();
    let mut stamps = Vec::new();
    for ((name, path), copied) in files.into_iter().zip(copied) {
        let Some((stamp, mode)) = special.take(&path, copied) else {
            continue;
        };
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name);
        digest.update(mode.to_le_bytes());
        digest.update(stamp.len.to_le_bytes());
        io::copy(&mut File::open(destination.join(&path))?, &mut digest)?;
        document_limits.record(&path, stamp.len);
        stamps.push(stamp);
        #[cfg(test)]
        AFTER_CAPTURE_FILE.with_borrow_mut(|hook| {
            if let Some(hook) = hook {
                hook(&path);
            }
        });
    }
    if base != base_commit(root)? {
        return Err(Error::StaleVersion);
    }
    Ok(Capture {
        excluded_inputs: special.finish(settings, Some(destination), &mut digest)?,
        fingerprint: Fingerprint {
            base,
            digest: digest.finalize().into(),
        },
        document_limits,
        files: stamps,
    })
}

// Increment when a change to the exclusion rules needs to be checked against older pins.
pub(crate) const INPUT_POLICY: u32 = 2;

pub(crate) fn excluded_input(settings: &RunSettings, path: &Path) -> bool {
    settings
        .excluded_inputs
        .iter()
        .any(|excluded| path.starts_with(excluded))
        || sensitive(path)
}

pub(crate) fn verify_pinned_inputs(
    root: &Path,
    directory: &Path,
    settings: &RunSettings,
) -> Result<(), Error> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .map_err(|_| Error::OutsideWorkspace)?;
        if excluded_input(settings, relative) {
            return Err(Error::OutsideWorkspace);
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            verify_pinned_inputs(root, &path, settings)?;
        } else if !kind.is_file() {
            return Err(Error::OutsideWorkspace);
        }
    }
    Ok(())
}

// Exclude common credential locations even when Git or an ignored-input rule includes them.
fn sensitive(path: &Path) -> bool {
    let mut components = path
        .iter()
        .map(|component| component.to_string_lossy().to_ascii_lowercase());
    while let Some(name) = components.next() {
        match name.as_str() {
            ".env" | ".gitconfig" | ".git-credentials" | ".netrc" | "_netrc" | ".npmrc"
            | ".pypirc" | ".ssh" | ".gnupg" | ".aws" | ".azure" | ".kube" => return true,
            ".codex" | ".claude" | ".docker" => {
                if components.clone().next().is_some_and(|child| {
                    matches!(
                        child.as_str(),
                        "auth.json" | "credentials.json" | ".credentials.json" | "config.json"
                    )
                }) {
                    return true;
                }
            }
            _ if name.starts_with(".env.") => return true,
            _ => {}
        }
    }
    false
}

fn add_paths(files: &mut BTreeSet<(Vec<u8>, PathBuf)>, bytes: &[u8]) -> Result<(), Error> {
    for name in bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        let path = git_path(name.to_vec())?;
        if !relative(&path) {
            return Err(refused(&path, InputKind::Other));
        }
        files.insert((name.to_vec(), path));
    }
    Ok(())
}

// Artifact, document and log reads must still reject every non-regular entry.
pub(crate) fn open_regular(root: &Path, path: &Path) -> Result<Option<File>, Error> {
    match inspect(root, path)? {
        Entry::File(file) => Ok(Some(file)),
        Entry::Missing => Ok(None),
        Entry::Link(_) | Entry::BehindLink(_) | Entry::Other => Err(Error::OutsideWorkspace),
    }
}

fn file_mode(metadata: &Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode()
    }
    #[cfg(windows)]
    u32::from(metadata.permissions().readonly())
}

pub(crate) fn hash_file(file: &mut File) -> io::Result<(u64, [u8; 32])> {
    let mut digest = Sha256::new();
    let size = io::copy(file, &mut digest)?;
    Ok((size, digest.finalize().into()))
}
