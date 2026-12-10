//! Persistent Cargo targets and their maintenance locks.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub fn worker_root(state: &Path, workspace: &Path) -> PathBuf {
    let key = Sha256::digest(workspace.as_os_str().as_encoded_bytes());
    state.join("build-cache").join(format!("repo-{key:x}"))
}

pub fn release_target(state: &Path) -> PathBuf {
    let root = state.parent().unwrap_or(state);
    #[cfg(windows)]
    let root = if root.ends_with("windows") {
        root.parent().unwrap_or(root)
    } else {
        root
    };
    root.join("release-work/cargo-target")
}

fn cap(release: bool) -> u64 {
    let (name, default) = if release {
        ("TORYO_RELEASE_CACHE_GIB", 20)
    } else {
        ("TORYO_WORKER_CACHE_GIB", 30)
    };
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default)
        .saturating_mul(1 << 30)
}

// The lease lives outside the sandbox mount and covers everything that uses
// artifacts after Cargo exits (notably test executables and release packaging).
pub(crate) struct Use {
    lease: Option<File>,
    target: PathBuf,
    release: bool,
}

impl Use {
    pub(crate) fn open(target: &Path, release: bool) -> io::Result<Self> {
        let lease = open_lease(target)?;
        if release {
            if target.canonicalize()? != target {
                return Err(io::Error::other(
                    "release target path must not contain links",
                ));
            }
            // Release sessions share top-level executables as well as dependencies.
            lease.lock()?;
            maintain_locked(target, cap(true), false)?;
        } else {
            try_maintain(&lease, target, cap(false))?;
            lease.lock_shared()?;
        }
        Ok(Self {
            lease: Some(lease),
            target: target.into(),
            release,
        })
    }
}

impl Drop for Use {
    fn drop(&mut self) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        let result = if self.release {
            maintain_locked(&self.target, cap(true), false)
        } else {
            lease
                .unlock()
                .and_then(|()| try_maintain(&lease, &self.target, cap(false)))
        };
        if let Err(error) = result {
            eprintln!(
                "Cargo cache maintenance for {}: {error}",
                self.target.display()
            );
        }
    }
}

fn open_lease(target: &Path) -> io::Result<File> {
    fs::create_dir_all(target)?;
    if !real_dir(&fs::symlink_metadata(target)?) {
        return Err(io::Error::other("Cargo target must be a real directory"));
    }
    lock_file(&target.with_extension("toryo-lock"))
}

fn lock_file(path: &Path) -> io::Result<File> {
    if fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_file() || is_link(&metadata)) {
        return Err(io::Error::other("Cargo lock must be a regular file"));
    }
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

fn try_maintain(lease: &File, target: &Path, limit: u64) -> io::Result<()> {
    match lease.try_lock() {
        Ok(()) => {
            let result = maintain_locked(target, limit, false);
            lease.unlock()?;
            result
        }
        Err(TryLockError::WouldBlock) => Ok(()),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub fn clear(target: &Path) -> io::Result<()> {
    let lease = open_lease(target)?;
    match lease.try_lock() {
        Ok(()) => maintain_locked(target, 0, true),
        Err(TryLockError::WouldBlock) => Err(io::Error::other("Toryo is using this cache")),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub fn maintain(target: &Path, release: bool) -> io::Result<()> {
    let lease = open_lease(target)?;
    try_maintain(&lease, target, cap(release))
}

const CARGO_LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn real_dir(metadata: &Metadata) -> bool {
    metadata.is_dir() && !is_link(metadata)
}

fn is_lock(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| CARGO_LOCKS.contains(&name))
}

#[derive(Default)]
struct Inventory {
    bytes: u64,
    incremental: Vec<(PathBuf, u64)>,
    profiles: Vec<PathBuf>,
}

impl Inventory {
    fn scan(&mut self, path: &Path, metadata: &Metadata) -> io::Result<u64> {
        let mut bytes = 0;
        if real_dir(metadata) {
            if fs::symlink_metadata(path.join(".fingerprint")).is_ok_and(|entry| real_dir(&entry))
                || path.join(".cargo-lock").is_file() && path.parent().is_some()
            {
                self.profiles.push(path.to_owned());
            }
            for child in fs::read_dir(path)? {
                let child = child?.path();
                bytes += self.scan(&child, &fs::symlink_metadata(&child)?)?;
            }
            if path.file_name().is_some_and(|name| name == "incremental")
                && !path
                    .ancestors()
                    .skip(1)
                    .any(|parent| parent.file_name().is_some_and(|name| name == "incremental"))
            {
                self.incremental.push((path.to_owned(), bytes));
            }
        } else if metadata.is_file() && !is_link(metadata) && !is_lock(path) {
            bytes = metadata.len();
            self.bytes += bytes;
        }
        Ok(bytes)
    }
}

fn remove(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return crate::windows::retry_cleanup(|| remove_entry(path));
    #[cfg(not(windows))]
    remove_entry(path)
}

fn remove_entry(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if real_dir(&metadata) {
        fs::remove_dir_all(path)
    } else {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
            if metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
                return fs::remove_dir(path);
            }
        }
        fs::remove_file(path)
    }
}

// Explicitly unlock before closing: a concurrent fork can temporarily retain
// the same open-file description and otherwise keep its flock alive after drop.
struct CargoLock(File);

impl Drop for CargoLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn maintain_locked(target: &Path, limit: u64, clear: bool) -> io::Result<()> {
    // Current Cargo locks the build and artifact directories. Keep their lock
    // files in place across pruning so waiting processes keep the same inode.
    let mut locks = Vec::new();
    for name in CARGO_LOCKS {
        let file = lock_file(&target.join(name))?;
        match file.try_lock() {
            Ok(()) => locks.push(CargoLock(file)),
            Err(TryLockError::WouldBlock) if !clear => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::other("Cargo is using this cache"))
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    let mut data = Inventory::default();
    data.scan(target, &fs::symlink_metadata(target)?)?;
    data.profiles.retain(|profile| profile != target);
    // Older Cargo locks each profile. Also preserve those files during a wipe.
    for profile in &data.profiles {
        let file = lock_file(&profile.join(".cargo-lock"))?;
        match file.try_lock() {
            Ok(()) => locks.push(CargoLock(file)),
            Err(TryLockError::WouldBlock) if !clear => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::other("Cargo is using this cache"))
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    if !clear {
        if data.bytes <= limit {
            return Ok(());
        }
        for (path, bytes) in data.incremental {
            remove(&path)?;
            data.bytes -= bytes;
        }
        if data.bytes > limit {
            prune_units(&data.profiles, &mut data.bytes, limit)?;
        }
        if data.bytes <= limit {
            return Ok(());
        }
    }
    wipe(target, &data.profiles)
}

fn wipe(directory: &Path, profiles: &[PathBuf]) -> io::Result<()> {
    for item in fs::read_dir(directory)? {
        let path = item?.path();
        if is_lock(&path) {
            continue;
        }
        if profiles.iter().any(|profile| profile.starts_with(&path)) {
            wipe(&path, profiles)?;
        } else {
            remove(&path)?;
        }
    }
    Ok(())
}

struct Unit {
    fingerprint: PathBuf,
    modified: SystemTime,
    toolchain: Option<u64>,
    files: Vec<PathBuf>,
}

fn prune_units(profiles: &[PathBuf], bytes: &mut u64, limit: u64) -> io::Result<()> {
    let mut units = Vec::new();
    for profile in profiles {
        let mut profile_units = std::collections::HashMap::new();
        let fingerprints = profile.join(".fingerprint");
        if !fs::symlink_metadata(&fingerprints).is_ok_and(|entry| real_dir(&entry)) {
            continue;
        }
        for entry in fs::read_dir(fingerprints)? {
            let entry = entry?;
            if !real_dir(&fs::symlink_metadata(entry.path())?) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((_, hash)) = name.rsplit_once('-') else {
                continue;
            };
            let mut unit = Unit {
                fingerprint: entry.path(),
                modified: SystemTime::UNIX_EPOCH,
                toolchain: None,
                files: Vec::new(),
            };
            for file in fs::read_dir(entry.path())? {
                let file = file?;
                let metadata = fs::symlink_metadata(file.path())?;
                if !metadata.is_file() || is_link(&metadata) {
                    continue;
                }
                if let Ok(modified) = metadata.modified() {
                    unit.modified = unit.modified.max(modified);
                }
                if file.path().extension().is_some_and(|ext| ext == "json")
                    && metadata.len() < 1 << 20
                {
                    if let Ok(value) =
                        serde_json::from_slice::<serde_json::Value>(&fs::read(file.path())?)
                    {
                        unit.toolchain = value["rustc"].as_u64().or(unit.toolchain);
                    }
                }
            }
            profile_units.insert(hash.to_owned(), unit);
        }

        for directory in ["deps", "build"] {
            let directory = profile.join(directory);
            match fs::symlink_metadata(&directory) {
                Ok(metadata) if !real_dir(&metadata) => continue,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
            for item in fs::read_dir(directory)? {
                let item = item?;
                let name = item.file_name();
                let name = name.to_string_lossy();
                let stem = name.split('.').next().unwrap_or_default();
                if let Some((_, hash)) = stem.rsplit_once('-') {
                    if let Some(unit) = profile_units.get_mut(hash) {
                        unit.files.push(item.path());
                    }
                }
            }
        }
        units.extend(profile_units.into_values());
    }
    let recent_toolchain = units
        .iter()
        .filter(|unit| unit.toolchain.is_some())
        .max_by_key(|unit| unit.modified)
        .and_then(|unit| unit.toolchain);
    units.sort_by(|a, b| {
        (a.toolchain == recent_toolchain, a.modified, &a.fingerprint).cmp(&(
            b.toolchain == recent_toolchain,
            b.modified,
            &b.fingerprint,
        ))
    });
    for unit in units {
        if *bytes <= limit {
            break;
        }
        for path in std::iter::once(unit.fingerprint).chain(unit.files) {
            let size = Inventory::default().scan(&path, &fs::symlink_metadata(&path)?)?;
            remove(&path)?;
            *bytes -= size;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn chooses_one_worker_target_per_workspace_and_a_separate_release_target() {
        let state = Path::new("state/toryo");
        let first = worker_root(state, Path::new("workspace/a")).join("target");
        assert!(first.starts_with(state.join("build-cache")));
        assert_eq!(
            first,
            worker_root(state, Path::new("workspace/a")).join("target")
        );
        assert_ne!(
            first,
            worker_root(state, Path::new("workspace/b")).join("target")
        );
        assert_eq!(
            release_target(state),
            Path::new("state/release-work/cargo-target")
        );
    }

    fn write(path: &Path, contents: &[u8], age: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(age))
            .unwrap();
    }

    #[test]
    fn prunes_incremental_then_other_toolchains_then_oldest_units_then_wipes() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path();
        let profile = target.join("debug");
        let size = br#"{"rustc":1}"#.len() as u64 + 20;
        for (name, hash, compiler, time) in [
            ("new", "111", 1, 40),
            ("old", "222", 1, 10),
            ("other", "333", 2, 30),
        ] {
            write(
                &profile.join(format!(".fingerprint/{name}-{hash}/lib.json")),
                format!(r#"{{"rustc":{compiler}}}"#).as_bytes(),
                time,
            );
            write(
                &profile.join(format!("deps/lib{name}-{hash}.rlib")),
                &[0; 20],
                time,
            );
        }
        let incremental = profile.join("incremental");
        write(&incremental.join("data"), &[0; 100], 50);
        write(&target.join("unclassified"), &[0; 15], 5);
        let limit = size * 3 + 15;
        maintain_locked(target, limit, false).unwrap();
        assert!(!incremental.exists());
        assert!(profile.join("deps/libother-333.rlib").exists());
        maintain_locked(target, limit - 1, false).unwrap();
        assert!(!profile.join("deps/libother-333.rlib").exists());
        assert!(!profile.join(".fingerprint/other-333").exists());
        assert!(profile.join("deps/libold-222.rlib").exists());
        maintain_locked(target, limit - size - 1, false).unwrap();
        assert!(!profile.join("deps/libold-222.rlib").exists());
        assert!(profile.join("deps/libnew-111.rlib").exists());
        maintain_locked(target, 1, false).unwrap();
        assert!(!target.join("unclassified").exists());
        assert!(target.join(".cargo-build-lock").exists());
    }

    #[test]
    fn stable_dependency_is_fresh_across_job_paths() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let dependency = root.join("dependency");
        fs::create_dir_all(dependency.join("src")).unwrap();
        fs::write(dependency.join("Cargo.toml"),
            "[package]\nname = \"cache-probe-dependency\"\nversion = \"0.0.0\"\nedition = \"2021\"\n").unwrap();
        fs::write(dependency.join("src/lib.rs"), "pub const VALUE: u8 = 7;").unwrap();

        for (copy, expected) in [
            ("job-first", "Checking cache-probe-dependency"),
            ("job-second", "Fresh cache-probe-dependency"),
        ] {
            let work = root.join(copy).join("work");
            fs::create_dir_all(work.join("src")).unwrap();
            fs::write(
                work.join("Cargo.toml"),
                r#"
[package]
name = "cache-probe"
version = "0.0.0"
edition = "2021"

[dependencies]
cache-probe-dependency = { path = "../../dependency" }
"#,
            )
            .unwrap();
            fs::write(
                work.join("src/lib.rs"),
                "pub use cache_probe_dependency::VALUE;",
            )
            .unwrap();
            let target = root.join("shared-target");
            let start = std::time::Instant::now();
            let result = std::process::Command::new(env!("CARGO"))
                .args(["check", "--offline", "--verbose"])
                .env("CARGO_HOME", root.join("cargo-home"))
                .envs(crate::build_copies::build_env(&target, &work.join("latex")))
                .env("CARGO_TERM_COLOR", "never")
                .current_dir(&work)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{stderr}");
            assert!(stderr.contains(expected), "{stderr}");
            eprintln!("{copy} dependency check: {:?}", start.elapsed());
        }
    }

    #[test]
    fn gc_skips_an_active_cargo_lock() {
        let directory = tempfile::tempdir().unwrap();
        let target = &directory.path().join("target");
        write(&target.join("data"), b"artifact", 1);
        let lock = lock_file(&target.join(".cargo-build-lock")).unwrap();
        lock.lock().unwrap();
        maintain_locked(target, 0, false).unwrap();
        assert!(target.join("data").exists());
        lock.unlock().unwrap();
        clear(target).unwrap();
        assert!(!target.join("data").exists());
    }

    #[cfg(unix)]
    #[test]
    fn cargo_lock_drop_unlocks_inherited_descriptor() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("lock");
        let file = lock_file(&path).unwrap();
        file.lock().unwrap();
        // A duplicated descriptor shares the open-file description, as it
        // would in a child between fork and exec.
        let inherited = file.try_clone().unwrap();
        drop(CargoLock(file));
        let other = lock_file(&path).unwrap();
        other.try_lock().unwrap();
        other.unlock().unwrap();
        drop(inherited);
    }
}
