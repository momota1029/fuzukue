use super::*;
use crate::update_channel::install;
use crate::{build_copies::BuildCopies, runner::StopToken};
use std::{path::PathBuf, process::{Command, Stdio}};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    repository: PathBuf,
    feed: PathBuf,
    signing_key: PathBuf,
    build_management: PathBuf,
    windows_root: PathBuf,
    channel: String,
}

pub(super) fn build(config_path: &Path) -> Result<()> {
    let config: Config = toml::from_str(&fs::read_to_string(config_path)?)?;
    for path in [
        &config.repository, &config.feed, &config.signing_key,
        &config.build_management, &config.windows_root,
    ] {
        ensure!(path.is_absolute(), "self-build paths must be absolute: {}", path.display());
    }
    ensure!(Platform::native()? == LINUX_X64, "coordinate the release from Linux or WSL");
    fs::create_dir_all(&config.build_management)?;
    let _build_lock = install::exclusive(&config.build_management)?;
    let output = git(&config.repository).args(["rev-parse", "--verify", "HEAD^{commit}"]).output()?;
    ensure!(output.status.success(), "cannot resolve the release commit");
    let commit = std::str::from_utf8(&output.stdout)?.trim();
    revision(commit)?;

    let job = config.build_management.join("release-packages").join(commit);
    let linux = job.join("linux-x64");
    let windows = config.windows_root.join("release-packages").join(commit);
    fs::create_dir_all(&job)?;

    let windows_job = if windows.join("manifest.json").is_file() {
        None
    } else {
        let clone = config.windows_root.join("workspace-windows");
        run(git(&clone).args(["-c", "protocol.file.allow=always", "fetch", "--no-tags"])
            .arg(&config.repository).arg("HEAD:refs/heads/dogfood"))?;
        let path = Command::new("wslpath").arg("-w").arg(&config.windows_root).output()?;
        ensure!(path.status.success(), "cannot resolve the Windows installation path");
        let root = std::str::from_utf8(&path.stdout)?.trim_end();
        let tool = config.windows_root.join("update-bootstrap/fuzukue-release.exe");
        Some(Command::new(tool).args(["windows-build", root, commit]).stdin(Stdio::null()).spawn()
            .context("start the Windows Toryo job submitter")?)
    };

    let linux_result = if linux.join("manifest.json").is_file() {
        Ok(())
    } else {
        build_linux(&config, commit, &linux)
    };
    if let Some(mut child) = windows_job {
        let status = child.wait()?;
        ensure!(status.success(), "Windows Toryo release job failed ({status})");
    }
    linux_result?;

    let sequence = publish::publish_self(
        &config.repository, &config.feed, &linux, &windows,
        &config.channel, commit, &config.signing_key,
    )?;
    for directory in [&job, &windows] {
        if let Err(error) = fs::remove_dir_all(directory) {
            eprintln!("Could not remove completed release staging at {}: {error}", directory.display());
        }
    }
    println!("Released {commit} to {} at sequence {sequence}", config.channel);
    Ok(())
}

fn build_linux(config: &Config, commit: &str, output: &Path) -> Result<()> {
    let copies = BuildCopies::open(&config.build_management)?;
    let stop = StopToken::default();
    let copy = copies.acquire(&stop, &config.build_management.join("release-wait.log"))?
        .context("release build canceled")?;
    let archive = fs::File::create(copy.path.join("source.tar"))?;
    run(git(&config.repository).args(["archive", "--format=tar"]).arg(commit).stdout(archive))?;
    let source = copy.path.join("source");
    fs::create_dir(&source)?;
    run(Command::new("tar").arg("-xf").arg(copy.path.join("source.tar")).arg("-C").arg(&source))?;
    let package = copy.path.join("linux-x64");
    run(Command::new("bash").arg(source.join("scripts/build-update-linux.sh"))
        .args(["--source"]).arg(&source).arg(commit).arg(&package).arg(std::env::current_exe()?)
        .env("CARGO_TARGET_DIR", config.build_management.join("cargo-target")))?;
    fs::rename(package.join(format!("linux-x64-{commit}")), output)?;
    sync_directory(output.parent().context("missing release package directory")?)?;
    Ok(())
}

pub(super) fn git(repo: &Path) -> Command {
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
