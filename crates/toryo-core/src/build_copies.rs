use crate::{StopToken, now, store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, mpsc};
use std::time::Duration;

const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const GIB: u64 = 1024 * 1024 * 1024;
pub(crate) const LATEX: &str = ".toryo-latex";

/// Settings in `build-copies.toml` in the server management directory.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    max_output_dirs: usize,
    max_parallel_builds: usize,
    free_space_percent: u64,
    large_output_percent: u64,
    estimated_output_bytes: u64,
    ttl_seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_output_dirs: 6,
            max_parallel_builds: 2,
            free_space_percent: 25,
            large_output_percent: 25,
            estimated_output_bytes: 8 * GIB,
            ttl_seconds: 3 * 24 * 60 * 60,
        }
    }
}

impl Settings {
    fn output_dirs(&self, available: u64) -> usize {
        let budget = u128::from(available) * u128::from(self.free_space_percent) / 100;
        (budget / u128::from(self.estimated_output_bytes)).min(self.max_output_dirs as u128)
            as usize
    }

    fn parallelism(&self, available: u64) -> usize {
        let large = u128::from(self.estimated_output_bytes) * 100
            > u128::from(available) * u128::from(self.large_output_percent);
        if large {
            1
        } else {
            self.output_dirs(available)
                .clamp(1, self.max_parallel_builds)
        }
    }
}

#[derive(Default)]
struct Admissions {
    active: BTreeMap<PathBuf, usize>,
    waiting: VecDeque<u64>,
    next: u64,
}

pub(crate) struct BuildCopies {
    root: PathBuf,
    settings: Settings,
    admissions: Mutex<Admissions>,
    ready: Condvar,
    reap: mpsc::SyncSender<()>,
}

impl BuildCopies {
    pub(crate) fn open(management: &Path) -> io::Result<Self> {
        let config = management.join("build-copies.toml");
        let settings: Settings = match fs::read_to_string(&config) {
            Ok(text) => toml::from_str(&text).map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
            Err(error) => return Err(error),
        };
        if !(1..=6).contains(&settings.max_output_dirs)
            || !(1..=2).contains(&settings.max_parallel_builds)
            || !(1..=100).contains(&settings.free_space_percent)
            || !(1..=100).contains(&settings.large_output_percent)
            || settings.estimated_output_bytes == 0
            || settings.ttl_seconds == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid build-copies.toml settings",
            ));
        }
        let root = management.join("build-copies");
        fs::create_dir_all(&root)?;
        if !fs::symlink_metadata(&root)?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a build-copies directory",
            ));
        }
        // A previous supervisor may have stopped while gathering generated files.
        for entry in fs::read_dir(&root)?.flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".retiring-")
            {
                let path = entry.path();
                if let Err(error) = retire_copy(&path) {
                    warn_once(
                        &path,
                        &format!("Could not recover pending build cleanup: {error}"),
                    );
                }
            }
        }
        let (reap, work) = mpsc::sync_channel(1);
        let trash_root = root.clone();
        std::thread::Builder::new()
            .name("toryo-build-reaper".into())
            .spawn(move || {
                loop {
                    reap_trash(&trash_root);
                    if work.recv().is_err() {
                        reap_trash(&trash_root);
                        break;
                    }
                }
            })?;
        Ok(Self {
            root,
            settings,
            admissions: Mutex::new(Admissions::default()),
            ready: Condvar::new(),
            reap,
        })
    }

    pub(crate) fn interval() -> Duration {
        SWEEP_INTERVAL
    }

    pub(crate) fn ttl_ms(&self) -> u64 {
        self.settings.ttl_seconds.saturating_mul(1000)
    }

    pub(crate) fn capacity(&self) -> usize {
        self.settings
            .parallelism(available_space(&self.root).unwrap_or(0))
    }

    pub(crate) fn acquire(
        &self,
        stop: &StopToken,
        log: &Path,
    ) -> io::Result<Option<BuildCopy<'_>>> {
        let mut state = self
            .admissions
            .lock()
            .map_err(|_| io::Error::other("build admission lock poisoned"))?;
        let ticket = state.next;
        state.next += 1;
        state.waiting.push_back(ticket);
        let mut logged = false;
        loop {
            let available = available_space(&self.root).unwrap_or(0);
            let parallelism = self.settings.parallelism(available);
            if stop.reason().is_some() {
                state.waiting.retain(|id| *id != ticket);
                self.ready.notify_all();
                return Ok(None);
            }
            if state.waiting.front() == Some(&ticket) && state.active.len() < parallelism {
                state.waiting.pop_front();
                let copy = tempfile::Builder::new()
                    .prefix("copy-")
                    .tempdir_in(&self.root);
                self.ready.notify_all();
                let path = copy?.keep();
                // A slot stays reserved through test execution, including rustdoc.
                // Reuse idle slots so identical runs can reuse Cargo artifacts.
                let slot = (0..parallelism)
                    .find(|slot| !state.active.values().any(|used| used == slot))
                    .expect("admitted build has a free slot");
                state.active.insert(path.clone(), slot);
                return Ok(Some(BuildCopy {
                    pool: self,
                    path,
                    slot,
                    keep: false,
                }));
            }
            if !logged {
                wait_log(log, self.settings.output_dirs(available), parallelism);
                logged = true;
            }
            let (next, _) = self
                .ready
                .wait_timeout(state, Duration::from_millis(200))
                .map_err(|_| io::Error::other("build admission lock poisoned"))?;
            state = next;
        }
    }

    pub(crate) fn detach_outputs(&self, work: &Path) -> io::Result<()> {
        let trash = tempfile::Builder::new()
            .prefix(".retiring-")
            .tempdir_in(&self.root)?
            .keep();
        let result = strip_generated(work, &trash, &mut 0);
        self.retire(&trash);
        result
    }

    pub(crate) fn retire_from(&self, directory: &Path) -> io::Result<()> {
        let staging = tempfile::Builder::new()
            .prefix(".retiring-")
            .tempdir_in(&self.root)?;
        fs::rename(directory, staging.path().join("work"))?;
        self.retire(&staging.keep());
        Ok(())
    }

    pub(crate) fn record_dispatch_wait(&self, directory: &Path) {
        let available = available_space(&self.root).unwrap_or(0);
        wait_log(
            &directory.join("build-wait.log"),
            self.settings.output_dirs(available),
            self.settings.parallelism(available),
        );
    }

    pub(crate) fn sweep(&self) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        let entries: Vec<_> = entries.flatten().collect();
        let Ok(state) = self.admissions.lock() else {
            return;
        };
        let active = state.active.clone();
        drop(state);
        for entry in entries {
            let path = entry.path();
            if !entry.file_name().to_string_lossy().starts_with("copy-")
                || !entry.file_type().is_ok_and(|kind| kind.is_dir())
                || active.contains_key(&path)
                || !expired(&path, self.ttl_ms())
            {
                continue;
            }
            if !missing(&path.join("keep")) {
                warn_once(
                    &path,
                    "Expired build copy kept because process termination could not be verified.",
                );
                continue;
            }
            match fs::read(path.join("baseline.json")) {
                Ok(bytes)
                    if serde_json::from_slice::<Baseline>(&bytes).is_ok_and(|baseline| {
                        source_digest(&path.join("work"))
                            .is_ok_and(|digest| digest == baseline.digest)
                    }) =>
                {
                    self.retire(&path)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => self.retire(&path),
                _ => warn_once(
                    &path,
                    "Expired build copy kept because it contains uncommitted changes or cannot be verified.",
                ),
            }
        }
        let _ = self.reap.try_send(());
    }

    fn retire(&self, path: &Path) {
        if let Err(error) = retire_copy(path) {
            warn_once(path, &format!("Could not retire build copy: {error}"));
        }
        let _ = self.reap.try_send(());
    }
}

pub(crate) struct BuildCopy<'a> {
    pool: &'a BuildCopies,
    pub(crate) path: PathBuf,
    slot: usize,
    keep: bool,
}

impl BuildCopy<'_> {
    pub(crate) fn record_source(&self, work: &Path) -> Result<(), crate::Error> {
        let baseline = Baseline {
            digest: source_digest(work)?,
            slot: self.slot,
        };
        store::write_json(&self.path.join("baseline.json"), &baseline)
    }

    pub(crate) fn keep(&mut self) {
        self.keep = true;
        if let Err(error) = File::create(self.path.join("keep")).and_then(|file| file.sync_all()) {
            warn_once(
                &self.path,
                &format!("Could not mark build copy for recovery: {error}"),
            );
        }
    }
}

impl Drop for BuildCopy<'_> {
    fn drop(&mut self) {
        if !self.keep {
            self.pool.retire(&self.path);
        }
        if let Ok(mut state) = self.pool.admissions.lock() {
            state.active.remove(&self.path);
            self.pool.ready.notify_all();
        }
    }
}

fn wait_log(path: &Path, output_dirs: usize, parallelism: usize) {
    if let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(path) {
        let message = format!(
            "Waiting for a shared build slot (disk budget: {output_dirs} output directories, execution limit: {parallelism})."
        );
        let _ = writeln!(file, "{message}");
        eprintln!("Toryo: {message} {}", path.display());
    }
}

pub(crate) fn warn_once(path: &Path, message: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path.join("cleanup-warning.log"))
    {
        let _ = writeln!(file, "{message}");
        eprintln!("Toryo: {message} {}", path.display());
    }
}

pub(crate) fn expired(path: &Path, ttl_ms: u64) -> bool {
    fs::symlink_metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|modified| u128::from(now().0) >= modified.as_millis() + u128::from(ttl_ms))
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

fn retire_copy(path: &Path) -> io::Result<()> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let mut trash = std::ffi::OsString::from(".trash-copy-");
    trash.push(name);
    match fs::rename(path, path.with_file_name(trash)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn reap_trash(root: &Path) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".trash-copy-")
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Baseline {
    digest: [u8; 32],
    #[serde(default)]
    slot: usize,
}

#[cfg(target_os = "linux")]
pub(crate) fn test_source_key(output: &Path, work: &Path) -> io::Result<String> {
    // test_tree has already hashed the private copy. Direct runner calls may
    // have no assigned slot, so distinguish their private output directories.
    let baseline = match fs::read(output.with_file_name("baseline.json")) {
        Ok(bytes) => serde_json::from_slice::<Baseline>(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let key = Sha256::new()
                .chain_update(source_digest(work)?)
                .chain_update(output.as_os_str().as_encoded_bytes())
                .finalize();
            return Ok(format!("direct-{key:x}"));
        }
        Err(error) => return Err(error),
    };
    let digest = sha2::digest::Output::<Sha256>::from(baseline.digest);
    Ok(format!("{}-{digest:x}", baseline.slot))
}

fn source_digest(path: &Path) -> io::Result<[u8; 32]> {
    fn visit(path: &Path, digest: &mut Sha256) -> io::Result<()> {
        let mut entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_unstable_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            if generated(Path::new(&name)) {
                continue;
            }
            let kind = entry.file_type()?;
            let name = name.as_encoded_bytes();
            digest.update(name.len().to_le_bytes());
            digest.update(name);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                digest.update(entry.metadata()?.permissions().mode().to_le_bytes());
            }
            if kind.is_dir() {
                digest.update(b"D");
                visit(&entry.path(), digest)?;
                digest.update(b"E");
            } else if kind.is_file() {
                digest.update(b"F");
                let (size, hash) = crate::git::hash_file(&mut File::open(entry.path())?)?;
                digest.update(size.to_le_bytes());
                digest.update(hash);
            } else if kind.is_symlink() {
                let target = fs::read_link(entry.path())?;
                let bytes = target.as_os_str().as_encoded_bytes();
                digest.update(b"L");
                digest.update(bytes.len().to_le_bytes());
                digest.update(bytes);
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsupported build copy entry",
                ));
            }
        }
        Ok(())
    }
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut digest = Sha256::new();
    visit(path, &mut digest)?;
    Ok(digest.finalize().into())
}

/// Conventional generated output paths; PDFs and other ambiguous source files stay eligible.
pub(crate) fn generated(path: &Path) -> bool {
    path.iter().any(|name| {
        let name = name.to_string_lossy();
        #[cfg(windows)]
        let name = name.to_ascii_lowercase();
        let name = name.as_ref();
        matches!(name, "target" | "node_modules" | ".lake" | LATEX)
            || [".aux", ".fdb_latexmk", ".fls", ".synctex.gz"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
    })
}

pub(crate) fn latex_argv(argv: &[String]) -> Vec<String> {
    let mut args = argv.to_vec();
    let Some(program) = args
        .first()
        .and_then(|arg| Path::new(arg).file_stem())
        .and_then(|name| name.to_str())
    else {
        return args;
    };
    let flag = match program {
        "latexmk" => "-outdir",
        "latex" | "pdflatex" | "xelatex" | "lualatex" | "platex" | "uplatex" => "-output-directory",
        _ => return args,
    };
    if !args.iter().skip(1).any(|arg| {
        let arg = arg.trim_start_matches('-');
        let flag = flag.trim_start_matches('-');
        arg == flag
            || arg
                .strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
    }) {
        args.insert(1, format!("{flag}={LATEX}"));
    }
    args
}

#[cfg(unix)]
fn available_space(path: &Path) -> io::Result<u64> {
    let info = rustix::fs::statvfs(path)?;
    Ok(info.f_bavail.saturating_mul(info.f_frsize))
}

#[cfg(windows)]
fn available_space(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // SAFETY: name is terminated and available points to writable storage.
    if unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

#[cfg(not(any(unix, windows)))]
fn available_space(_path: &Path) -> io::Result<u64> {
    Ok(0)
}

#[cfg(any(unix, windows))]
pub(crate) fn build_env(target: &Path, latex: &Path) -> [(&'static str, std::ffi::OsString); 3] {
    [
        ("CARGO_TARGET_DIR", target.as_os_str().to_owned()),
        ("CARGO_BUILD_BUILD_DIR", target.as_os_str().to_owned()),
        ("TORYO_LATEX_OUTPUT_DIR", latex.as_os_str().to_owned()),
    ]
}

#[cfg(all(test, any(unix, windows)))]
#[test]
fn cargo_environment_uses_the_shared_directory_for_artifacts_and_intermediates() {
    let target = Path::new("cache/target");
    let latex = Path::new("job/latex");
    let env = build_env(target, latex);
    assert_eq!(env[0], ("CARGO_TARGET_DIR", target.as_os_str().to_owned()));
    assert_eq!(env[1], ("CARGO_BUILD_BUILD_DIR", target.as_os_str().to_owned()));
    assert_eq!(env[2], ("TORYO_LATEX_OUTPUT_DIR", latex.as_os_str().to_owned()));
}

#[cfg(unix)]
pub(crate) fn output_dirs(
    work: &Path,
    cwd: &Path,
    output: &Path,
) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    fn scan(root: &Path, relative: &Path, paths: &mut BTreeSet<PathBuf>) -> io::Result<()> {
        let directory = root.join(relative);
        for (manifest, output) in [
            ("package.json", "node_modules"),
            ("lakefile.lean", ".lake"),
            ("lakefile.toml", ".lake"),
        ] {
            if fs::symlink_metadata(directory.join(manifest)).is_ok_and(|data| data.is_file()) {
                paths.insert(relative.join(output));
            }
        }
        for item in fs::read_dir(directory)? {
            let item = item?;
            let child = relative.join(item.file_name());
            if crate::paths::relative(&child) && !generated(&child) && item.file_type()?.is_dir() {
                scan(root, &child, paths)?;
            }
        }
        Ok(())
    }
    let mut relative_paths = BTreeSet::new();
    scan(work, Path::new(""), &mut relative_paths)?;
    relative_paths.insert(cwd.join(LATEX));
    relative_paths
        .into_iter()
        .map(|path| {
            let destination = output.join("project").join(&path);
            fs::create_dir_all(&destination)?;
            Ok((path, destination))
        })
        .collect()
}

#[cfg(unix)]
pub(crate) fn link_outputs(work: &Path, cwd: &Path, output: &Path) -> io::Result<()> {
    for (relative, directory) in output_dirs(work, cwd, output)? {
        std::os::unix::fs::symlink(directory, work.join(relative))?;
    }
    Ok(())
}

fn strip_generated(work: &Path, trash: &Path, next: &mut usize) -> io::Result<()> {
    for entry in fs::read_dir(work)? {
        let entry = entry?;
        if generated(Path::new(&entry.file_name())) {
            let retire = || fs::rename(entry.path(), trash.join(next.to_string()));
            #[cfg(windows)]
            crate::windows::retry_cleanup(retire)?;
            #[cfg(not(windows))]
            retire()?;
            *next += 1;
        } else if crate::paths::relative(Path::new(&entry.file_name()))
            && entry.file_type()?.is_dir()
        {
            strip_generated(&entry.path(), trash, next)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_budget_caps_output_dirs_and_serializes_large_builds() {
        let mut settings = Settings {
            estimated_output_bytes: 100,
            ..Settings::default()
        };
        assert_eq!(settings.output_dirs(399), 0);
        assert_eq!(settings.output_dirs(400), 1);
        assert_eq!(settings.output_dirs(799), 1);
        assert_eq!(settings.output_dirs(800), 2);
        assert_eq!(settings.output_dirs(10_000), 6);
        assert_eq!(settings.parallelism(0), 1);
        assert_eq!(settings.parallelism(799), 1);
        assert_eq!(settings.parallelism(800), 2);
        assert_eq!(settings.parallelism(10_000), 2);
        settings.large_output_percent = 10;
        assert_eq!(settings.parallelism(999), 1);
        assert_eq!(settings.parallelism(1_000), 2);
    }

    #[test]
    fn separate_copy_leases_allow_two_builds_and_queue_the_next() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("build-copies.toml"),
            "estimated_output_bytes = 1\n",
        )
        .unwrap();
        let pool = BuildCopies::open(directory.path()).unwrap();
        let stop = StopToken::default();
        let log = directory.path().join("wait.log");
        let first = pool.acquire(&stop, &log).unwrap().unwrap();
        let second = pool.acquire(&stop, &log).unwrap().unwrap();
        assert_ne!(first.path, second.path);
        assert_ne!(first.slot, second.slot);
        let first_slot = first.slot;
        fs::write(first.path.join("same-name"), "one").unwrap();
        fs::write(second.path.join("same-name"), "two").unwrap();
        std::thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            let (pool, stop, log) = (&pool, &stop, &log);
            let next = scope.spawn(move || {
                let copy = pool.acquire(stop, log).unwrap().unwrap();
                assert_eq!(copy.slot, first_slot);
                send.send(copy.path.clone()).unwrap();
            });
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while !log.exists() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            let waited = log.exists();
            let premature = receive.try_recv().ok();
            let first_path = first.path.clone();
            drop(first);
            let third = premature
                .clone()
                .unwrap_or_else(|| receive.recv_timeout(Duration::from_secs(5)).unwrap());
            next.join().unwrap();
            assert!(waited);
            assert!(premature.is_none());
            assert_eq!(
                fs::read_to_string(second.path.join("same-name")).unwrap(),
                "two"
            );
            assert_ne!(third, first_path);
            assert_ne!(third, second.path);
            assert!(!first_path.exists());
        });
    }

    #[test]
    fn latex_output_arg_respects_an_explicit_destination() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            latex_argv(&args(&["latexmk", "doc.tex"])),
            ["latexmk", "-outdir=.toryo-latex", "doc.tex"]
        );
        let explicit = args(&["pdflatex.exe", "--output-directory=build", "doc.tex"]);
        assert_eq!(latex_argv(&explicit), explicit);
        assert!(!generated(Path::new("figures/source.pdf")));
    }

    #[cfg(unix)]
    #[test]
    fn expiry_retires_clean_copies_and_reports_changed_or_uncertain_copies() {
        use std::fs::FileTimes;
        use std::time::{SystemTime, UNIX_EPOCH};

        let directory = tempfile::tempdir().unwrap();
        let pool = BuildCopies::open(directory.path()).unwrap();
        let stop = StopToken::default();
        let age = |path: &Path| {
            File::open(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(SystemTime::from(UNIX_EPOCH)))
                .unwrap();
        };
        let abandon = |edit: bool, unknown: bool| {
            let mut copy = pool
                .acquire(&stop, &directory.path().join("wait.log"))
                .unwrap()
                .unwrap();
            let path = copy.path.clone();
            let source = path.join("work");
            fs::create_dir(&source).unwrap();
            fs::write(source.join("doc.tex"), "original").unwrap();
            copy.record_source(&source).unwrap();
            fs::create_dir(source.join("target")).unwrap();
            fs::write(source.join("target/test"), "generated").unwrap();
            if edit {
                fs::write(source.join("doc.tex"), "uncommitted").unwrap();
            }
            // Simulate losing the supervisor before its normal retirement.
            if unknown {
                copy.keep();
            } else {
                copy.keep = true;
            }
            drop(copy);
            age(&path);
            path
        };
        let clean = abandon(false, false);
        let changed = abandon(true, false);
        let unknown = abandon(false, true);
        let active = pool
            .acquire(&stop, &directory.path().join("wait.log"))
            .unwrap()
            .unwrap();
        age(&active.path);

        pool.sweep();

        assert!(!clean.exists());
        assert!(active.path.is_dir());
        assert_eq!(
            fs::read_to_string(changed.join("work/doc.tex")).unwrap(),
            "uncommitted"
        );
        assert!(
            fs::read_to_string(changed.join("cleanup-warning.log"))
                .unwrap()
                .contains("uncommitted")
        );
        assert!(
            fs::read_to_string(unknown.join("cleanup-warning.log"))
                .unwrap()
                .contains("termination")
        );
    }
}
