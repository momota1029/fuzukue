//! A client-local catalog. Only an explicit action contacts GitHub. Git trees
//! are never checked out, and stored names are keys, never filesystem paths.
use anyhow::{bail, ensure, Context, Result};
use fuzukue_v3::stamp;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

pub(super) const MAX_APP: usize = 256 * 1024;
pub(super) const MAX_CATALOG: usize = 8 * 1024 * 1024;
pub(super) const MAX_APPS: usize = 128;

#[derive(Serialize, Deserialize)]
struct Snapshot {
    branch: String,
    commit: String,
    entries: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub slug: String,
    pub file: String,
    pub branch: String,
    pub commit: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<Fork>,
}

/// A verified personal fork, pinned independently of repository names.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Fork {
    pub slug: String,
    pub id: u64,
    pub owner_id: u64,
    pub parent_id: u64,
}

impl Origin {
    pub(super) fn validate(&self) -> Result<()> {
        validate_slug(&self.slug)?;
        if let Some(fork) = &self.fork {
            validate_slug(&fork.slug)?;
            ensure!(
                !self.slug.eq_ignore_ascii_case(&fork.slug)
                    && fork.id != fork.parent_id
                    && fork.id > 0
                    && fork.owner_id > 0
                    && fork.parent_id > 0,
                "Invalid personal fork"
            );
        }
        ensure!(
            app_path(&self.file)
                || (self.slug == super::starter::UPSTREAM
                    && fuzukue_v3::skills::Skill::by_path(&self.file).is_some()),
            "Invalid repository app path"
        );
        validate_revision(&self.branch, &self.commit)?;
        ensure!(
            self.digest.len() == 64 && hex(&self.digest),
            "Invalid base app digest"
        );
        Ok(())
    }

    fn stem(&self) -> String {
        let name = self
            .file
            .rsplit('/')
            .next()
            .unwrap()
            .trim_end_matches(".yu");
        let id = stamp(format!(
            "{}\0{}\0{}\0{}\0{}",
            self.slug.to_ascii_lowercase(),
            self.file,
            self.branch,
            self.commit,
            self.digest
        ));
        let stem = format!("gh-{}-{}", label(name), &id[..16]);
        match &self.fork {
            None => stem,
            Some(fork) => {
                let key = stamp(format!(
                    "{}:{}:{}:{}",
                    fork.owner_id, fork.id, fork.parent_id, fork.slug
                ));
                format!("{stem}-fork-{}", &key[..16])
            }
        }
    }
}

fn hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn validate_revision(branch: &str, commit: &str) -> Result<()> {
    ensure!(
        matches!(commit.len(), 40 | 64) && hex(commit),
        "Invalid Git commit"
    );
    ensure!(
        branch.len() <= 1024
            && !matches!(branch, "HEAD" | "@")
            && !branch.starts_with('-')
            && !branch.ends_with('.')
            && !branch.contains("..")
            && !branch.contains("@{")
            && !branch.contains(['~', '^', ':', '?', '*', '[', '\\'])
            && !branch.chars().any(|c| c.is_control() || c.is_whitespace())
            && branch
                .split('/')
                .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock")),
        "Invalid default branch"
    );
    Ok(())
}

/// A public GitHub repository's default branch. A failed refresh leaves the
/// previous cache and every enabled copy in place.
pub fn fetch(profile: &Path, slug: &str) -> Result<Vec<String>> {
    let cache = cache_path(profile, slug)?;
    let staging = tempfile::tempdir_in(cache.parent().unwrap())?;
    let dir = staging.path();
    let mut clone = bare_clone(dir)
        .arg(format!("https://github.com/{slug}.git"))
        .arg("objects.git")
        .stdout(Stdio::null())
        .spawn()
        .context("Start Git to fetch the public app repository")?;
    let start = Instant::now();
    loop {
        if let Some(status) = clone.try_wait()? {
            ensure!(
                status.success(),
                "Cannot fetch the public GitHub repository {slug}"
            );
            break;
        }
        if start.elapsed() >= Duration::from_secs(90) {
            let _ = clone.kill();
            let _ = clone.wait();
            bail!("GitHub app fetch timed out");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    cache_tree(dir, &cache)
}

/// Enable only the selected definition. Re-selecting an unchanged copy is
/// idempotent. A modified local copy is never overwritten.
pub fn enable(profile: &Path, slug: &str, path: &str) -> Result<PathBuf> {
    preview(profile, slug, path)?.enable(profile)
}

/// A copy of the exact definition the user is reviewing. A concurrent refresh
/// of the disk cache must not change what the confirmation button installs.
pub(super) struct Selection {
    pub origin: Origin,
    pub source: String,
}

pub(super) fn preview(profile: &Path, slug: &str, path: &str) -> Result<Selection> {
    let cache = cache_path(profile, slug)?;
    ensure!(
        app_path(path),
        "Select a relative .yu file from the catalog"
    );
    let mut snapshot: Snapshot = serde_json::from_slice(
        &read_regular(&cache, MAX_CATALOG)
            .context("Fetch this repository before selecting an app")?,
    )
    .context("Fetch this repository again to record the source revision")?;
    let source = snapshot
        .entries
        .remove(path)
        .context("This app is not in the fetched repository")?;
    let base = Origin {
        slug: slug.to_owned(),
        file: path.to_owned(),
        branch: snapshot.branch,
        commit: snapshot.commit,
        digest: stamp(&source),
        fork: None,
    };
    base.validate()?;
    Ok(Selection {
        origin: base,
        source,
    })
}

impl Selection {
    pub(super) fn enable(&self, profile: &Path) -> Result<PathBuf> {
        let base = &self.origin;
        base.validate()?;
        ensure!(
            stamp(&self.source) == base.digest,
            tr!("v3-revision-mismatch")
        );
        let enabled = save(profile, &base.stem(), &self.source, true)?;
        let sidecar = enabled.with_extension("origin.json");
        let mut tmp = NamedTempFile::new_in(enabled.parent().unwrap())?;
        tmp.write_all(&serde_json::to_vec(base)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(sidecar)?;
        Ok(enabled)
    }
}

/// The original base, independent of subsequent fetches or local edits.
/// A local proposal or a file outside this profile has no GitHub destination.
pub fn origin(profile: &Path, enabled_path: &Path) -> Result<Option<Origin>> {
    let Some(stem) = enabled_path.file_stem().and_then(|s| s.to_str()) else {
        return Ok(None);
    };
    if !stem.starts_with("gh-")
        || enabled_path.extension().is_none_or(|s| s != "yu")
        || !enabled_path.try_exists()?
        || !enabled_path.symlink_metadata()?.is_file()
        || enabled_path.canonicalize()?.parent() != Some(folder(profile, "enabled")?.as_path())
    {
        return Ok(None);
    }
    let path = enabled_path.with_extension("origin.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    let base: Origin = serde_json::from_slice(&read_regular(&path, 16 * 1024)?)?;
    base.validate()?;
    ensure!(app_path(&base.file), "Expected .yu app");
    let expected = base.stem();
    ensure!(
        stem == expected
            || stem
                .strip_prefix(&expected)
                .and_then(|s| s.strip_prefix('-'))
                .is_some_and(|s| s.parse::<u16>().is_ok()),
        "App origin does not match enabled file"
    );
    Ok(Some(base))
}

/// Save a chat proposal as a new, independent local version.
pub fn install(profile: &Path, name: &str, source: &str) -> Result<PathBuf> {
    save(profile, &label(name.trim_end_matches(".yu")), source, false)
}

pub fn list(profile: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(folder(profile, "enabled")?)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|ext| ext == "yu") {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn folder(profile: &Path, name: &str) -> Result<PathBuf> {
    fs::create_dir_all(profile)?;
    let root = profile.canonicalize()?;
    let path = root.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    ensure!(
        path.symlink_metadata()?.is_dir() && path.canonicalize()? == path,
        "App directories must be regular directories in the client profile"
    );
    Ok(path)
}

pub(super) fn validate_slug(slug: &str) -> Result<()> {
    let (owner, name) = slug.split_once('/').context("Expected GitHub owner/repo")?;
    ensure!(
        !owner.is_empty()
            && owner.len() <= 39
            && !owner.starts_with('-')
            && !owner.ends_with('-')
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !matches!(name, "" | "." | "..")
            && name.len() <= 100
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !name.to_ascii_lowercase().ends_with(".git"),
        "Expected GitHub owner/repo without a URL, branch or .git suffix"
    );
    Ok(())
}

fn cache_path(profile: &Path, slug: &str) -> Result<PathBuf> {
    validate_slug(slug)?;
    Ok(folder(profile, "catalog")?.join(format!("{}.json", stamp(slug.to_ascii_lowercase()))))
}

pub(super) fn app_path(path: &str) -> bool {
    path.ends_with(".yu")
        && path.len() <= 1024
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|p| !matches!(p, "" | "." | "..") && !p.eq_ignore_ascii_case(".git"))
}

fn label(name: &str) -> String {
    let stem: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    if stem.is_empty() {
        "app".into()
    } else {
        format!("app-{stem}")
    }
}

fn save(profile: &Path, stem: &str, source: &str, reuse: bool) -> Result<PathBuf> {
    ensure!(
        !source.trim().is_empty() && !source.contains('\0') && source.len() <= MAX_APP,
        "Expected a nonempty .yu source up to 256 KiB"
    );
    let enabled = folder(profile, "enabled")?;
    let mut file = NamedTempFile::new_in(&enabled)?;
    file.write_all(source.as_bytes())?;
    file.as_file().sync_all()?;
    for n in 1..=10_000 {
        let name = if n == 1 {
            format!("{stem}.yu")
        } else {
            format!("{stem}-{n}.yu")
        };
        let path = enabled.join(name);
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                if reuse
                    && read_regular(&path, MAX_APP).is_ok_and(|bytes| bytes == source.as_bytes())
                {
                    return Ok(path);
                }
                file = e.file;
            }
            Err(e) => return Err(e.error.into()),
        }
    }
    bail!("Too many versions of this app")
}

fn read_regular(path: &Path, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected a regular file"
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "App data exceeds the local size limit"
    );
    Ok(bytes)
}

fn bare_clone(dir: &Path) -> Command {
    let mut git = isolated_git(dir, true);
    git.args([
        "clone",
        "--bare",
        "--quiet",
        "--depth=1",
        "--single-branch",
        "--no-tags",
        "--no-local",
        "--no-recurse-submodules",
        "--template=",
        "--",
    ]);
    git
}

fn isolated_git(dir: &Path, fetch: bool) -> Command {
    let mut git = Command::new("git");
    let mut hooks = OsString::from("core.hooksPath=");
    hooks.push(dir.join("no-hooks"));
    git.current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-config"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", if fetch { "https" } else { "" })
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .args(["--no-pager", "-c"])
        .arg(hooks)
        .args([
            "-c",
            "credential.helper=",
            "-c",
            "http.followRedirects=false",
            "-c",
            "http.sslVerify=true",
            "-c",
            "fetch.fsckObjects=true",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "gc.auto=0",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        git.creation_flags(0x08000000);
        for key in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(value) = std::env::var_os(key) {
                git.env(key, value);
            }
        }
        git.env("USERPROFILE", dir).env("TEMP", dir).env("TMP", dir);
    }
    git
}

fn read_git(dir: &Path, args: &[&str], limit: usize) -> Result<Vec<u8>> {
    let mut child = isolated_git(dir, false)
        .arg("--git-dir=objects.git")
        .args(args)
        .stdout(Stdio::piped())
        .spawn()
        .context("Read the app repository with Git")?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > limit {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    ensure!(
        bytes.len() <= limit,
        "Git object or tree exceeds the app catalog limit"
    );
    ensure!(status.success(), "Could not read the fetched repository");
    Ok(bytes)
}

fn cache_tree(dir: &Path, cache: &Path) -> Result<Vec<String>> {
    let head = String::from_utf8(read_git(dir, &["symbolic-ref", "HEAD"], 2048)?)?;
    let branch = head
        .trim_end_matches('\n')
        .strip_prefix("refs/heads/")
        .context("GitHub app repository needs a default branch")?
        .to_owned();
    let commit = String::from_utf8(read_git(
        dir,
        &["rev-parse", "--verify", "HEAD^{commit}"],
        128,
    )?)?
    .trim_end_matches('\n')
    .to_owned();
    validate_revision(&branch, &commit)?;
    let tree = read_git(dir, &["ls-tree", "-rzl", &commit], MAX_CATALOG)?;
    let mut entries = BTreeMap::new();
    let mut total = 0;
    for row in tree.split(|b| *b == 0).filter(|row| !row.is_empty()) {
        let Some(tab) = row.iter().position(|b| *b == b'\t') else {
            bail!("Invalid Git tree entry")
        };
        let Ok(path) = std::str::from_utf8(&row[tab + 1..]) else {
            continue;
        };
        if !app_path(path) {
            continue;
        }
        let mut fields = std::str::from_utf8(&row[..tab])?.split_ascii_whitespace();
        if !matches!(fields.next(), Some("100644" | "100755")) || fields.next() != Some("blob") {
            continue; // Symlinks and submodules are never materialized.
        }
        let oid = fields.next().context("Missing Git object ID")?;
        ensure!(
            matches!(oid.len(), 40 | 64) && oid.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid Git object ID"
        );
        let size: usize = fields.next().context("Missing Git object size")?.parse()?;
        ensure!(size <= MAX_APP, "App exceeds 256 KiB: {path}");
        total += size;
        ensure!(
            entries.len() < MAX_APPS && total <= MAX_CATALOG,
            "App catalog is too large"
        );
        let source = String::from_utf8(read_git(dir, &["cat-file", "blob", oid], size)?)
            .with_context(|| format!("Expected UTF-8 in {path}"))?;
        ensure!(
            source.len() == size && !source.contains('\0'),
            "Invalid app source: {path}"
        );
        entries.insert(path.to_owned(), source);
    }
    let snapshot = Snapshot {
        branch,
        commit,
        entries,
    };
    let bytes = serde_json::to_vec(&snapshot)?;
    ensure!(bytes.len() <= MAX_CATALOG, "App catalog exceeds 8 MiB");
    let mut tmp = NamedTempFile::new_in(cache.parent().unwrap())?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(cache)?;
    Ok(snapshot.entries.into_keys().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_repository_names_and_relative_app_keys() -> Result<()> {
        let profile = tempfile::tempdir()?;
        for slug in [
            "https://github.com/owner/repo",
            "owner/repo/tree/head",
            "owner@server/repo",
            "--upload-pack/repo",
            "owner/repo.git",
            "owner/..",
            "owner/file?branch=test",
            "owner/repo\n",
        ] {
            assert!(cache_path(profile.path(), slug).is_err(), "{slug:?}");
        }
        for key in [
            "/outside.yu",
            "../outside.yu",
            "folder//file.yu",
            ".git/file.yu",
            "windows\\file.yu",
            "c:file.yu",
            "script.sh",
            "fake\nname.yu",
        ] {
            assert!(!app_path(key), "{key:?}");
        }
        assert!(app_path("見本/読み物.yu"));
        Ok(())
    }

    #[test]
    fn only_the_selected_blob_is_enabled_and_local_changes_survive() -> Result<()> {
        // Build a real Git tree offline. No checkout, network, account or host config.
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let profile = dir.join("profile");
        let repo = dir.join("repo");
        let git = |args: &[&str]| -> Result<()> {
            let status = isolated_git(dir, false).args(args).status()?;
            ensure!(status.success(), "fixture git {args:?}");
            Ok(())
        };
        git(&[
            "init",
            "-q",
            "--template=",
            "--initial-branch=version/one",
            "repo",
        ])?;
        fs::create_dir(repo.join("tools"))?;
        fs::write(repo.join("readme.md"), "ignored")?;
        fs::write(repo.join("app.yu"), "other")?;
        fs::write(repo.join("tools/app.yu"), "selected")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink("tools/app.yu", repo.join("link.yu"))?;
        git(&["-C", "repo", "add", "--all"])?;
        git(&[
            "-C",
            "repo",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "fixture",
        ])?;
        // Put the test object database where fetch() would leave it,
        // without starting a Git transport.
        fs::rename(repo.join(".git"), dir.join("objects.git"))?;
        let slug = "Test-Owner/Apps";
        let cache = cache_path(&profile, slug)?;
        assert_eq!(cache_tree(dir, &cache)?, ["app.yu", "tools/app.yu"]);
        assert!(list(&profile)?.is_empty());
        assert!(enable(&profile, slug, "missing.yu").is_err());
        assert!(enable(&profile, slug, "link.yu").is_err());
        let path = enable(&profile, slug, "tools/app.yu")?;
        assert_eq!(fs::read_to_string(&path)?, "selected");
        assert_eq!(list(&profile)?, [path.clone()]);
        let base = origin(&profile, &path)?.unwrap();
        assert_eq!(base.slug, slug);
        assert_eq!(base.branch, "version/one");
        assert_eq!(base.file, "tools/app.yu");
        assert_eq!(base.digest, stamp("selected"));
        assert_eq!(
            base.commit,
            String::from_utf8(read_git(dir, &["rev-parse", "HEAD"], 128)?)?.trim()
        );
        fs::remove_dir_all(dir.join("objects.git"))?;
        assert!(cache_tree(dir, &cache).is_err());
        assert_eq!(enable(&profile, "test-owner/apps", "tools/app.yu")?, path);
        fs::write(&path, "edited")?;
        assert_eq!(origin(&profile, &path)?.unwrap().digest, base.digest);
        let other = enable(&profile, slug, "tools/app.yu")?;
        assert_ne!(path, other);
        assert_eq!(fs::read_to_string(&path)?, "edited");
        assert_eq!(fs::read_to_string(other)?, "selected");
        assert_eq!(fs::read_to_string(repo.join("tools/app.yu"))?, "selected");
        Ok(())
    }

    #[test]
    fn origins_are_pinned_to_an_enabled_copy_and_validated_on_read() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let slug = "owner/repo";
        let file = "tools/app.yu";
        let save_snapshot = |branch: &str, commit: &str| -> Result<()> {
            let snapshot = Snapshot {
                branch: branch.into(),
                commit: commit.into(),
                entries: BTreeMap::from([(file.into(), "source".into())]),
            };
            fs::write(cache_path(profile, slug)?, serde_json::to_vec(&snapshot)?)?;
            Ok(())
        };
        save_snapshot("release/one", &"a".repeat(40))?;
        let selected = preview(profile, slug, file)?;
        assert_eq!(selected.source, "source");
        assert!(list(profile)?.is_empty());
        save_snapshot("main", &"b".repeat(40))?;
        let one = selected.enable(profile)?;
        fs::write(&one, "changed")?;
        let two = enable(profile, slug, file)?;
        assert_ne!(one, two);
        let mut base = origin(profile, &one)?.unwrap();
        assert_eq!(base.branch, "release/one");
        assert_eq!(base.digest, stamp("source"));
        assert_eq!(origin(profile, &two)?.unwrap().commit, "b".repeat(40));
        let external = profile.join(one.file_name().unwrap());
        fs::copy(&one, &external)?;
        assert!(origin(profile, &external)?.is_none());
        base.branch = "fake\nname".into();
        fs::write(
            one.with_extension("origin.json"),
            serde_json::to_vec(&base)?,
        )?;
        assert!(origin(profile, &one).is_err());
        save_snapshot("main", "bad")?;
        assert!(enable(profile, slug, file).is_err());
        Ok(())
    }

    #[test]
    fn proposals_are_separate_versions_in_the_local_profile() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let one = install(profile, "../手帳.yu", "first")?;
        let two = install(profile, "../手帳.yu", "second")?;
        assert_ne!(one, two);
        assert_eq!(origin(profile, &one)?, None);
        assert_eq!(one.parent(), Some(folder(profile, "enabled")?.as_path()));
        assert_eq!(fs::read_to_string(one)?, "first");
        assert_eq!(fs::read_to_string(two)?, "second");
        assert!(install(profile, "bad", " \n").is_err());
        assert!(install(profile, "bad", "a\0b").is_err());
        assert!(install(profile, "bad", &"a".repeat(MAX_APP + 1)).is_err());
        assert_eq!(list(profile)?.len(), 2);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_redirected_directories_and_skips_symlinked_apps() -> Result<()> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let profile = temp.path();
        symlink(outside.path(), profile.join("enabled"))?;
        assert!(install(profile, "name", "source").is_err());
        assert!(fs::read_dir(outside.path())?.next().is_none());
        fs::remove_file(profile.join("enabled"))?;
        let enabled = folder(profile, "enabled")?;
        let external = outside.path().join("file.yu");
        fs::write(&external, "other")?;
        symlink(&external, enabled.join("app-name.yu"))?;
        assert!(list(profile)?.is_empty());
        let local = install(profile, "name", "local")?;
        assert_eq!(list(profile)?, [local]);
        assert_eq!(fs::read_to_string(external)?, "other");
        Ok(())
    }
}
