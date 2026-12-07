use super::job::BuildJob;
use super::*;
use crate::{client::Endpoint, update_channel::install, Placement, WorkspaceId};
use fuzukue_server_protocol::update::LOCAL_FEED_DIR;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    repository: PathBuf,
    windows_repository: PathBuf,
    feed: PathBuf,
    signing_key: PathBuf,
    build_management: PathBuf,
    windows_root: PathBuf,
    wsl_state: PathBuf,
}

const CHANNEL: &str = "dogfood";
const MAIN: &str = "refs/heads/main";

impl Config {
    fn read(path: &Path) -> Result<Self> {
        let config: Self = toml::from_str(&fs::read_to_string(path)?)?;
        for path in [
            &config.repository,
            &config.windows_repository,
            &config.feed,
            &config.signing_key,
            &config.build_management,
            &config.windows_root,
            &config.wsl_state,
        ] {
            ensure!(path.is_absolute(), "self-build paths must be absolute: {}", path.display());
        }
        Ok(config)
    }

    fn resolve(&self, selected: Option<&str>) -> Result<(String, &Path)> {
        let wsl = self.repository.as_path();
        let windows = self.windows_repository.as_path();
        if let Some(sha) = selected {
            ensure!(
                (7..=40).contains(&sha.len()) && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "expected a Git commit SHA (7 to 40 hexadecimal digits)"
            );
        }
        let main = [main_tip(wsl)?, main_tip(windows)?];
        let Some(sha) = selected else {
            return Ok((main[0].clone(), wsl));
        };
        let sha = sha.to_ascii_lowercase();
        let resolve_sha = |repo| -> Result<Option<String>> {
            Ok(resolve_commit(repo, &sha)?.filter(|commit| commit.starts_with(&sha)))
        };
        let commits = [resolve_sha(wsl)?, resolve_sha(windows)?];
        if let [Some(wsl), Some(windows)] = &commits {
            ensure!(wsl == windows, "commit prefix {sha} differs between the two checkouts");
        }
        for ((repo, commit), tip) in [wsl, windows].into_iter().zip(commits).zip(main) {
            let Some(commit) = commit else { continue };
            let status = git(repo)
                .args(["merge-base", "--is-ancestor", &commit, &tip])
                .status()?;
            match status.code() {
                Some(0) => return Ok((commit, repo)),
                Some(1) => {}
                _ => bail!("cannot verify {commit} on local main in {}", repo.display()),
            }
        }
        bail!("{sha} is not reachable from local main in either checkout")
    }
}

fn main_tip(repo: &Path) -> Result<String> {
    resolve_commit(repo, MAIN)?
        .with_context(|| format!("cannot resolve local main in {}", repo.display()))
}

fn resolve_commit(repo: &Path, name: &str) -> Result<Option<String>> {
    let output = git(repo)
        .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
        .arg(format!("{name}^{{commit}}"))
        .output()?;
    if !output.status.success() {
        if output.status.code() == Some(1) && output.stderr.is_empty() {
            return Ok(None);
        }
        bail!("cannot resolve {name} in {}: {}", repo.display(), String::from_utf8_lossy(&output.stderr).trim());
    }
    let commit = std::str::from_utf8(&output.stdout)?.trim();
    revision(commit)?;
    Ok(Some(commit.to_owned()))
}

fn prepare_commit(repository: &Path, source: &Path, commit: &str) -> Result<()> {
    if resolve_commit(repository, commit)?.as_deref() == Some(commit) {
        return Ok(());
    }
    let status = git(repository)
        .args([
            "-c", "protocol.file.allow=always", "fetch", "--no-tags", "--no-write-fetch-head",
            "--no-auto-maintenance", "--no-recurse-submodules",
        ])
        .arg(source)
        .arg(commit)
        .stdin(Stdio::null())
        .status()?;
    ensure!(
        status.success() && resolve_commit(repository, commit)?.as_deref() == Some(commit),
        "cannot fetch {commit} into {}",
        repository.display()
    );
    Ok(())
}

fn windows_path(path: &Path) -> Result<String> {
    let output = Command::new("wslpath").args(["-a", "-w"]).arg(path).output()?;
    ensure!(output.status.success(), "cannot translate Windows path {}", path.display());
    Ok(std::str::from_utf8(&output.stdout)?.trim_end().to_owned())
}

pub(super) fn resolve(config_path: &Path, selected_commit: Option<&str>) -> Result<()> {
    let config = Config::read(config_path)?;
    let (commit, _) = config.resolve(selected_commit)?;
    println!("{commit}");
    Ok(())
}

pub(super) fn build(config_path: &Path, selected_commit: Option<&str>) -> Result<()> {
    let config = Config::read(config_path)?;
    ensure!(Platform::native()? == LINUX_X64, "coordinate the release from the WSL host");
    fs::create_dir_all(&config.build_management)?;
    let _build_lock = install::exclusive(&config.build_management)?;
    let (commit, source) = config.resolve(selected_commit)?;
    let commit = commit.as_str();
    prepare_commit(&config.repository, source, commit)?;
    prepare_commit(&config.windows_repository, source, commit)?;
    let linux_feed = config.wsl_state.join(LOCAL_FEED_DIR);
    let windows_feed = config.windows_root.join(LOCAL_FEED_DIR);
    ensure!(
        config.feed == windows_feed,
        "the configured Windows feed must be {}",
        windows_feed.display()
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
        let root = windows_path(&config.windows_root)?;
        let repository = windows_path(&config.windows_repository)?;
        let tool = config
            .windows_root
            .join("update-bootstrap/fuzukue-release.exe");
        let mut command = Command::new(tool);
        command.args(["windows-build", &root, &repository, commit, "--coordinated"]);
        Some(command)
    };

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let linux_job = async {
                if linux.join("manifest.json").is_file() {
                    println!("Toryo linux-x64 cached package ({commit})");
                    Ok(())
                } else {
                    submit_linux(&config, commit, &linux).await
                }
            };
            // Returning the first error drops the sibling's Toryo connection or
            // closes the Windows submitter's coordinator pipe.
            tokio::try_join!(wait_for_windows(windows_job), linux_job)?;
            Ok::<_, anyhow::Error>(())
        })?;

    let sequence = publish::publish_self(
        &config.repository,
        [&linux_feed, &windows_feed],
        &linux,
        &windows,
        CHANNEL,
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
        "Released {commit} to {CHANNEL} at sequence {sequence}\nLinux feed: {}\nWindows feed: {}",
        linux_feed.display(), windows_feed.display()
    );
    Ok(())
}

async fn wait_for_windows(command: Option<Command>) -> Result<()> {
    let Some(command) = command else { return Ok(()) };
    let mut child = tokio::process::Command::from(command)
        .stdin(Stdio::piped())
        .spawn()
        .context("start the Windows Toryo job submitter")?;
    // Child::wait closes stdin unless taken. EOF tells Windows to release its
    // Toryo connection when this coordinator exits or the Linux build fails.
    let _coordinator = child.stdin.take().context("missing Windows coordinator pipe")?;
    let status = child.wait().await.context("wait for the Windows Toryo job submitter")?;
    ensure!(status.success(), "Windows Toryo release job failed ({status})");
    Ok(())
}

async fn submit_linux(config: &Config, commit: &str, output: &Path) -> Result<()> {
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
    job.run().await
}

const LINUX_BUILD: &str = r#"
set -euo pipefail
export CARGO_BUILD_JOBS=2 TMPDIR=/tmp TMP=/tmp TEMP=/tmp
cargo build --locked --offline --release -p toryo-core --features developer-release --bin fuzukue-release
exec /bin/bash scripts/build-update-linux.sh --source . "$1" release-output "$CARGO_TARGET_DIR/release/fuzukue-release"
"#;

pub(super) fn git(repo: &Path) -> Command {
    let mut command = crate::git::command(repo);
    command.env("GIT_NO_REPLACE_OBJECTS", "1").env("GIT_NO_LAZY_FETCH", "1");
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_output(repo: &Path, args: &[&str]) -> String {
        let output = git(repo).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn commit(repo: &Path, contents: &str) -> String {
        fs::write(repo.join("tracked.txt"), contents).unwrap();
        git_output(repo, &["add", "tracked.txt"]);
        git_output(repo, &[
            "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "-c", "commit.gpgsign=false", "commit", "-qm", contents,
        ]);
        git_output(repo, &["rev-parse", "HEAD"])
    }

    #[test]
    fn resolves_main_sha_and_fetches_objects_without_moving_checkouts() {
        let directory = tempfile::tempdir().unwrap();
        let wsl = directory.path().join("wsl");
        let windows = directory.path().join("windows");
        fs::create_dir(&wsl).unwrap();
        fs::create_dir(&windows).unwrap();
        git_output(&wsl, &["init", "-q", "-b", "main"]);
        git_output(&windows, &["init", "-q", "-b", "main"]);
        let common = commit(&wsl, "base");
        prepare_commit(&windows, &wsl, &common).unwrap();
        git_output(&windows, &["reset", "--hard", &common]);
        let selected = commit(&wsl, "requested");
        let tip = commit(&wsl, "main tip");
        git_output(&wsl, &["switch", "-qc", "topic"]);
        let topic = commit(&wsl, "outside main");
        fs::write(wsl.join("tracked.txt"), "dirty WSL tree").unwrap();
        fs::write(windows.join("tracked.txt"), "dirty Windows tree").unwrap();

        let settings = Config {
            repository: wsl.clone(),
            windows_repository: windows.clone(),
            feed: directory.path().join("feed"),
            signing_key: directory.path().join("key"),
            build_management: directory.path().join("build"),
            windows_root: directory.path().join("state-windows"),
            wsl_state: directory.path().join("state-wsl"),
        };
        assert_eq!(settings.resolve(None).unwrap().0, tip);
        assert!(settings.resolve(Some(&topic)).is_err());
        assert!(settings.resolve(Some("--help")).is_err());
        let (resolved, source) = settings.resolve(Some(&selected[..9])).unwrap();
        assert_eq!(resolved, selected);
        assert_eq!(source, wsl);
        assert!(resolve_commit(&windows, &selected).unwrap().is_none());
        prepare_commit(&windows, source, &resolved).unwrap();
        assert_eq!(resolve_commit(&windows, &selected).unwrap(), Some(selected));
        assert_eq!(git_output(&windows, &["rev-parse", "HEAD", MAIN]), format!("{common}\n{common}"));
        assert_eq!(git_output(&wsl, &["rev-parse", "HEAD"]), topic);
        assert_eq!(fs::read_to_string(windows.join("tracked.txt")).unwrap(), "dirty Windows tree");
        assert_eq!(fs::read_to_string(wsl.join("tracked.txt")).unwrap(), "dirty WSL tree");
        assert!(!windows.join(".git/FETCH_HEAD").exists());
    }
}
