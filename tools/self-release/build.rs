use super::job::BuildJob;
use super::*;
use crate::{client::Endpoint, update_channel::install, Placement, WorkspaceId};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    repository: PathBuf,
    feed: PathBuf,
    signing_key: PathBuf,
    build_management: PathBuf,
    windows_root: PathBuf,
    wsl_state: PathBuf,
    channel: String,
}

pub(super) fn build(config_path: &Path, selected_commit: Option<&str>) -> Result<()> {
    let config: Config = toml::from_str(&fs::read_to_string(config_path)?)?;
    for path in [
        &config.repository,
        &config.feed,
        &config.signing_key,
        &config.build_management,
        &config.windows_root,
        &config.wsl_state,
    ] {
        ensure!(
            path.is_absolute(),
            "self-build paths must be absolute: {}",
            path.display()
        );
    }
    ensure!(
        Platform::native()? == LINUX_X64,
        "coordinate the release from the WSL host"
    );
    fs::create_dir_all(&config.build_management)?;
    let _build_lock = install::exclusive(&config.build_management)?;
    let output = git(&config.repository)
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .output()?;
    ensure!(output.status.success(), "cannot resolve the release commit");
    let commit = std::str::from_utf8(&output.stdout)?.trim();
    revision(commit)?;
    ensure!(
        selected_commit.is_none_or(|selected| selected == commit),
        "The enrolled checkout moved after the release request"
    );

    let job = config
        .build_management
        .join("release-packages")
        .join(commit);
    let linux = job.join("linux-x64");
    let windows = config.windows_root.join("release-packages").join(commit);
    fs::create_dir_all(&job)?;

    // Start the Windows submission before waiting for the local Toryo job.
    let windows_job = if windows.join("manifest.json").is_file() {
        println!("Toryo windows-x64 cached package ({commit})");
        None
    } else {
        let clone = config.windows_root.join("workspace-windows");
        run(git(&clone)
            .args(["-c", "protocol.file.allow=always", "fetch", "--no-tags"])
            .arg(&config.repository)
            .arg("HEAD:refs/heads/dogfood"))?;
        let path = Command::new("wslpath")
            .arg("-w")
            .arg(&config.windows_root)
            .output()?;
        ensure!(
            path.status.success(),
            "cannot resolve the Windows installation path"
        );
        let root = std::str::from_utf8(&path.stdout)?.trim_end();
        let tool = config
            .windows_root
            .join("update-bootstrap/fuzukue-release.exe");
        Some(
            Command::new(tool)
                .args(["windows-build", root, commit])
                .stdin(Stdio::null())
                .spawn()
                .context("start the Windows Toryo job submitter")?,
        )
    };

    let linux_result = if linux.join("manifest.json").is_file() {
        println!("Toryo linux-x64 cached package ({commit})");
        Ok(())
    } else {
        submit_linux(&config, commit, &linux)
    };
    let windows_result = if let Some(mut child) = windows_job {
        child
            .wait()
            .context("wait for the Windows Toryo job submitter")
            .and_then(|status| {
                ensure!(
                    status.success(),
                    "Windows Toryo release job failed ({status})"
                );
                Ok(())
            })
    } else {
        Ok(())
    };
    match (linux_result, windows_result) {
        (Ok(()), Ok(())) => {}
        (Err(error), Ok(())) | (Ok(()), Err(error)) => return Err(error),
        (Err(linux), Err(windows)) => {
            bail!("Both release jobs failed:\nWSL: {linux:#}\nWindows: {windows:#}")
        }
    }

    let sequence = publish::publish_self(
        &config.repository,
        &config.feed,
        &linux,
        &windows,
        &config.channel,
        commit,
        &config.signing_key,
    )?;
    for directory in [&job, &windows] {
        if let Err(error) = fs::remove_dir_all(directory) {
            eprintln!(
                "Could not remove completed release staging at {}: {error}",
                directory.display()
            );
        }
    }
    println!(
        "Released {commit} to {} at sequence {sequence}",
        config.channel
    );
    Ok(())
}

fn submit_linux(config: &Config, commit: &str, output: &Path) -> Result<()> {
    let owner_key = fs::read_to_string(config.wsl_state.join("owner-key"))
        .context("Start the enrolled WSL Toryo before running the self-build")?;
    let workspace = WorkspaceId(
        fs::read_to_string(config.wsl_state.join("workspace-id"))?
            .trim()
            .to_owned(),
    );
    let job = BuildJob {
        endpoint: Endpoint::Unix(config.wsl_state.join("socket")),
        owner_key: owner_key.trim(),
        workspace,
        repository: &config.repository,
        commit,
        platform: LINUX_X64,
        placement: Placement::SharedBuild,
        output,
        argv: ["/bin/bash", "-c", LINUX_BUILD, "release", commit]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(job.run())
}

const LINUX_BUILD: &str = r#"
set -euo pipefail
export CARGO_BUILD_JOBS=2
cargo build --locked --offline --release -p toryo-core --features developer-release --bin fuzukue-release
exec /bin/bash scripts/build-update-linux.sh --source . "$1" release-output "$CARGO_TARGET_DIR/release/fuzukue-release"
"#;

pub(super) fn git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .stdin(Stdio::null())
        .status()
        .with_context(|| format!("start {:?}", command.get_program()))?;
    ensure!(
        status.success(),
        "{:?} exited with {status}",
        command.get_program()
    );
    Ok(())
}
