use super::*;
use crate::update_channel::install;
use crate::{build_copies::BuildCopies, runner::StopToken};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    repository: PathBuf,
    feed: PathBuf,
    signing_key: PathBuf,
    build_management: PathBuf,
    windows_spool: PathBuf,
    channel: String,
}

pub(super) fn build(config_path: &Path) -> Result<()> {
    let config: Config = toml::from_str(&fs::read_to_string(config_path)?)?;
    for path in [
        &config.repository, &config.feed, &config.signing_key,
        &config.build_management, &config.windows_spool,
    ] {
        ensure!(path.is_absolute(), "self-build paths must be absolute: {}", path.display());
    }
    ensure!(Platform::native()? == LINUX_X64, "coordinate the release from Linux or WSL");
    fs::create_dir_all(&config.build_management)?;
    let _build_lock = install::exclusive(&config.build_management)?;
    let output = git(&config.repository)
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .output()?;
    ensure!(output.status.success(), "cannot resolve the release commit");
    let commit = std::str::from_utf8(&output.stdout)?.trim();
    revision(commit)?;

    // Keep the handoff and completed packages available if the release command is interrupted.
    let job = config.build_management.join("release-packages").join(commit);
    let request = config.windows_spool.join(format!("build-{commit}"));
    fs::create_dir_all(&job)?;
    fs::create_dir_all(&request)?;
    let source = request.join("source.tar");
    if !request.join("revision").is_file() {
        let archive = tempfile::NamedTempFile::new_in(&request)?;
        run(git(&config.repository).args(["archive", "--format=tar"]).arg(commit)
            .stdout(archive.reopen()?))?;
        archive.as_file().sync_all()?;
        archive.persist(&source)?;
        atomic_write(&request.join("revision"), commit.as_bytes())?;
    }
    ensure!(fs::read_to_string(request.join("revision"))? == commit, "Windows request revision changed");
    let failed = request.join("failed");
    if failed.is_file() {
        fs::remove_file(&failed)?;
    }

    let linux = job.join("linux-x64");
    if !linux.join("manifest.json").is_file() {
        let copies = BuildCopies::open(&config.build_management)?;
        let stop = StopToken::default();
        let copy = copies.acquire(&stop, &config.build_management.join("release-wait.log"))?
            .context("release build canceled")?;
        fs::copy(&source, copy.path.join("source.tar"))?;
        let package = build_copy(&copy.path, commit, &config.build_management.join("cargo-target"))?;
        fs::rename(package, &linux)?;
        sync_directory(&job)?;
    }
    let windows = request.join("windows-x64").join(format!("windows-x64-{commit}"));
    let started = Instant::now();
    loop {
        if fs::read_to_string(request.join("windows-ready")).as_deref().ok() == Some(commit) {
            break;
        }
        if let Ok(error) = fs::read_to_string(&failed) {
            bail!("Windows release build failed: {error}");
        }
        ensure!(started.elapsed() < Duration::from_secs(6 * 60 * 60),
            "no completed Windows release build for {commit}");
        thread::sleep(Duration::from_secs(1));
    }

    let sequence = publish::publish_self(
        &config.repository, &config.feed, &linux, &windows,
        &config.channel, commit, &config.signing_key,
    )?;
    for directory in [&job, &request] {
        if let Err(error) = fs::remove_dir_all(directory) {
            eprintln!("Could not remove completed release staging at {}: {error}", directory.display());
        }
    }
    println!("Released {commit} to {} at sequence {sequence}", config.channel);
    Ok(())
}

fn git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

fn run(command: &mut Command) -> Result<()> {
    let status = command.stdin(Stdio::null()).status()
        .with_context(|| format!("start {:?}", command.get_program()))?;
    ensure!(status.success(), "{:?} exited with {status}", command.get_program());
    Ok(())
}

fn build_copy(root: &Path, commit: &str, target: &Path) -> Result<PathBuf> {
    let source = root.join("source");
    fs::create_dir(&source)?;
    run(Command::new("tar").arg("-xf").arg(root.join("source.tar")).arg("-C").arg(&source))?;
    let platform = Platform::native()?;
    let platform_name = platform.name();
    let package_root = root.join(&platform_name);
    if platform == LINUX_X64 {
        run(Command::new("bash")
            .arg(source.join("scripts/build-update-linux.sh"))
            .args(["--source"]).arg(&source).arg(commit).arg(&package_root).arg(std::env::current_exe()?)
            .env("CARGO_TARGET_DIR", target))?;
    } else {
        let packager = root.join("build-update-windows.ps1");
        fs::write(&packager, include_bytes!("../../scripts/build-update-windows.ps1"))?;
        run(Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(packager)
            .args(["-Source"]).arg(&source)
            .args(["-Revision", commit, "-BuildRoot"]).arg(&package_root)
            .args(["-TargetDirectory"]).arg(target)
            .arg("-ReleaseTool").arg(std::env::current_exe()?))?;
    }
    Ok(package_root.join(format!("{platform_name}-{commit}")))
}

/// Serve build requests from the Windows user's session.
#[cfg(windows)]
pub(super) fn windows_worker(spool: &Path, management: &Path, stop_file: Option<&Path>) -> Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    let mut token = std::ptr::null_mut();
    // OpenProcessToken transfers ownership of the handle on success.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut size = 0;
    let ok = unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut size)
    };
    ensure!(ok != 0, "cannot determine Windows build worker token: {}", std::io::Error::last_os_error());
    ensure!(elevation.TokenIsElevated == 0, "start the build worker from a normal Windows session");
    fs::create_dir_all(spool)?;
    let _worker_lock = install::exclusive(spool)?;
    fs::create_dir_all(management)?;
    let _build_lock = install::exclusive(management)?;
    let copies = BuildCopies::open(management)?;
    let target = management.join("cargo-target");
    loop {
        for request in fs::read_dir(spool)? {
            if stop_file.is_some_and(Path::exists) { return Ok(()); }
            let request = request?;
            if !request.file_type()?.is_dir() || !request.file_name().to_string_lossy().starts_with("build-") {
                continue;
            }
            let path = request.path();
            let ready = path.join("revision");
            if !ready.is_file() || path.join("windows-ready").exists() || path.join("failed").exists() {
                continue;
            }
            if let Err(error) = build_request(&copies, &path, &ready, &target) {
                eprintln!("Windows release build {}: {error:#}", path.display());
                if path.is_dir() {
                    atomic_write(&path.join("failed"), format!("{error:#}").as_bytes())?;
                }
            }
        }
        if stop_file.is_some_and(Path::exists) { return Ok(()); }
        thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(windows)]
fn build_request(copies: &BuildCopies, request: &Path, ready: &Path, target: &Path) -> Result<()> {
    let commit = fs::read_to_string(ready)?;
    revision(&commit)?;
    let stop = StopToken::default();
    let mut copy = copies.acquire(&stop, &request.join("wait.log"))?
        .context("release build canceled")?;
    fs::copy(request.join("source.tar"), copy.path.join("source.tar"))?;
    if let Err(error) = build_copy(&copy.path, &commit, target) {
        copy.keep();
        return Err(error).with_context(|| format!("build copy retained at {}", copy.path.display()));
    }
    // The spool and the Windows build directory can be on different drives.
    let directory = format!("windows-x64-{commit}");
    let copied = Command::new("robocopy.exe")
        .arg(copy.path.join("windows-x64").join(&directory))
        .arg(request.join("windows-x64").join(&directory))
        .args(["/E", "/R:3", "/W:2", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"])
        .status()?;
    ensure!(copied.code().is_some_and(|code| (0..8).contains(&code)), "copy Windows package: {copied}");
    atomic_write(&request.join("windows-ready"), commit.as_bytes())
        .context("record verified Windows package")
}
