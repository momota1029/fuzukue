use super::job::BuildJob;
use super::*;
use crate::{client::Endpoint, update_channel::install, Placement, WorkspaceId};
use fuzukue_server_protocol::update::{FEED_SOURCE_FILE, LOCAL_FEED_DIR};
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
            ensure!(
                path.is_absolute(),
                "self-build paths must be absolute: {}",
                path.display()
            );
        }
        Ok(config)
    }

    fn resolve(&self, selected: &str) -> Result<()> {
        verify_remote_main(&self.repository, selected)
    }

    fn verify_enrollment(&self, feeds: [&Path; 2]) -> Result<Vec<u8>> {
        let public = read_bytes(&self.wsl_state.join("keys/trusted-public-key"))?;
        ensure!(
            public.len() == 32
                && read_bytes(&self.windows_root.join("trusted-public-key"))? == public,
            "the enrolled Windows and WSL public keys differ"
        );
        for feed in feeds {
            fs::create_dir_all(feed)?;
        }
        let roots = [feeds[0].canonicalize()?, feeds[1].canonicalize()?];
        ensure!(
            roots[0] != roots[1],
            "the two fixed feeds resolve to the same directory"
        );
        for (index, state) in [&self.wsl_state, &self.windows_root]
            .into_iter()
            .enumerate()
        {
            ensure!(
                roots[index] == state.canonicalize()?.join(LOCAL_FEED_DIR),
                "feed is outside its fixed path: {}",
                roots[index].display()
            );
            let install = state.join("update-install");
            if !install.join("state.json").try_exists()? {
                println!("Initial enrollment will use {}", roots[index].display());
                continue;
            }
            let status = install::status(&install)?;
            ensure!(
                status.channel == CHANNEL,
                "unexpected update channel in {}",
                install.display()
            );
            ensure!(
                read_bytes(&install.join("trusted-public-key"))? == public,
                "unexpected trusted key in {}",
                install.display()
            );
            // The WSL apply launcher still honors a stored source from shared-feed
            // enrollments. Verify it even when native consumers prefer the local feed.
            let source = match fs::read_to_string(install.join(FEED_SOURCE_FILE)) {
                Ok(source) if !source.is_empty() => PathBuf::from(source),
                Ok(_) => bail!("empty update feed source in {}", install.display()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => roots[index].clone(),
                Err(error) => return Err(error.into()),
            };
            let source = if index == 1 && !source.is_absolute() {
                let translated = Command::new("wslpath").arg("-u").arg(&source).output()?;
                ensure!(
                    translated.status.success(),
                    "cannot translate Windows feed source {}",
                    source.display()
                );
                PathBuf::from(std::str::from_utf8(&translated.stdout)?.trim_end())
            } else {
                source
            };
            let source = source.canonicalize()?;
            ensure!(
                source == roots[index] || (index == 0 && source == roots[1]),
                "installation {} uses an unexpected feed {}",
                install.display(),
                source.display()
            );
            println!(
                "{} uses {} ({CHANNEL}, installed sequence {})",
                install.display(),
                source.display(),
                status.sequence
            );
        }
        println!("Trusted Ed25519 key SHA-256: {}", hash(&public));
        Ok(public)
    }
}

pub(super) fn verify_remote_main(repo: &Path, selected: &str) -> Result<()> {
    full_sha(selected)?;
    let output = git(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["ls-remote", "--exit-code", "origin", MAIN])
        .output()
        .context("query origin main")?;
    ensure!(
        output.status.success(),
        "cannot query origin main: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let remote = std::str::from_utf8(&output.stdout)?.trim_end();
    ensure!(
        remote == format!("{selected}\t{MAIN}"),
        "requested SHA {selected} does not match origin main ({remote})"
    );
    Ok(())
}

fn full_sha(commit: &str) -> Result<()> {
    ensure!(
        commit.len() == 40,
        "expected a full 40-digit Git commit SHA"
    );
    revision(commit)
}

pub(super) fn git_tree(repo: &Path, commit: &str) -> Result<String> {
    full_sha(commit)?;
    let prefix = git(repo).args(["rev-parse", "--show-prefix"]).output()?;
    ensure!(
        prefix.status.success() && std::str::from_utf8(&prefix.stdout)?.trim().is_empty(),
        "{} is not a Git repository root",
        repo.display()
    );
    let tree = git(repo)
        .args(["rev-parse", "--verify", &format!("{commit}^{{tree}}")])
        .output()?;
    ensure!(
        tree.status.success(),
        "cannot resolve Git tree for {commit} in {}",
        repo.display()
    );
    let tree = std::str::from_utf8(&tree.stdout)?.trim_end();
    full_sha(tree)?;
    Ok(tree.to_owned())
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
        bail!(
            "cannot resolve {name} in {}: {}",
            repo.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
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
            "-c",
            "protocol.file.allow=always",
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-auto-maintenance",
            "--no-recurse-submodules",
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
    let output = Command::new("wslpath")
        .args(["-a", "-w"])
        .arg(path)
        .output()?;
    ensure!(
        output.status.success(),
        "cannot translate Windows path {}",
        path.display()
    );
    Ok(std::str::from_utf8(&output.stdout)?.trim_end().to_owned())
}

pub(super) fn resolve(config_path: &Path, commit: &str) -> Result<()> {
    Config::read(config_path)?.resolve(commit)?;
    println!("{commit}");
    Ok(())
}

pub(super) fn build(config_path: &Path, commit: &str) -> Result<()> {
    let config = Config::read(config_path)?;
    ensure!(
        Platform::native()? == LINUX_X64,
        "coordinate the release from the WSL host"
    );
    config.resolve(commit)?;
    println!("Verified origin main at {commit}");
    fs::create_dir_all(&config.build_management)?;
    let _build_lock = install::exclusive(&config.build_management)?;
    if resolve_commit(&config.repository, commit)?.as_deref() != Some(commit) {
        let fetched = git(&config.repository)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                "--no-recurse-submodules",
                "origin",
                MAIN,
            ])
            .status()?;
        ensure!(fetched.success(), "cannot fetch origin main");
    }
    prepare_commit(&config.windows_repository, &config.repository, commit)?;
    let tree = git_tree(&config.repository, commit)?;
    ensure!(
        git_tree(&config.windows_repository, commit)? == tree,
        "release trees differ"
    );
    for repo in [&config.repository, &config.windows_repository] {
        println!(
            "Release source {}: local main {}, commit {commit}, tree {tree}",
            repo.display(),
            resolve_commit(repo, MAIN)?.as_deref().unwrap_or("missing")
        );
    }
    log_tool(
        "WSL coordinator",
        &std::env::current_exe()?,
        fuzukue_server_protocol::update::BUILD_ID,
    )?;
    let linux_feed = config.wsl_state.join(LOCAL_FEED_DIR);
    let windows_feed = config.windows_root.join(LOCAL_FEED_DIR);
    ensure!(
        config.feed == windows_feed,
        "the configured Windows feed must be {}",
        windows_feed.display()
    );
    let public = config.verify_enrollment([&linux_feed, &windows_feed])?;

    let publication = publish::LivePublication {
        repository: &config.repository,
        feeds: [&linux_feed, &windows_feed],
        state: &config.build_management,
        name: CHANNEL,
        commit,
        private: &config.signing_key,
        public: &public,
    };
    // A sealed publication can be resumed without rebuilding or accepting package caches.
    let sequence = publication.run(
        || build_candidates(&config, commit, &tree),
        || {
            ensure!(
                config.verify_enrollment([&linux_feed, &windows_feed])? == public,
                "the enrolled public key changed during the release"
            );
            config.resolve(commit)
        },
    )?;
    println!(
        "Released {commit} to {CHANNEL} at sequence {sequence}\nLinux feed: {}\nWindows feed: {}",
        linux_feed.display(),
        windows_feed.display()
    );
    Ok(())
}

fn build_candidates(config: &Config, commit: &str, tree: &str) -> Result<job::Candidates> {
    let linux_stage = tempfile::tempdir_in(&config.build_management)?;
    let windows_stage = tempfile::tempdir_in(&config.windows_root)?;
    let linux = linux_stage.path().join("package");
    let windows = windows_stage.path().join("package");
    let challenge = format!("{:032x}", rand::random::<u128>());
    let root = windows_path(&config.windows_root)?;
    let repository = windows_path(&config.windows_repository)?;
    let output = windows_path(&windows)?;
    let tool = config
        .windows_root
        .join("update-bootstrap/fuzukue-release.exe");
    let tool_output = |arg| -> Result<String> {
        let output = Command::new(&tool)
            .arg(arg)
            .output()
            .context("run the enrolled Windows release tool")?;
        ensure!(output.status.success(), "Windows release tool failed {arg}");
        Ok(std::str::from_utf8(&output.stdout)?.trim_end().to_owned())
    };
    let upgrade = "the Windows release tool needs the paired publication policy; refresh the self-update enrollment";
    ensure!(
        tool_output("publication-policy").context(upgrade)? == super::PUBLICATION_POLICY,
        "{upgrade}"
    );
    log_tool("Windows job submitter", &tool, &tool_output("build-id")?)?;
    let mut command = Command::new(tool);
    command.args([
        "windows-build",
        &root,
        &repository,
        commit,
        &output,
        &challenge,
    ]);

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            // Returning the first error drops the sibling's Toryo connection or coordinator pipe.
            tokio::try_join!(
                wait_for_windows(command),
                submit_linux(config, commit, &linux, &challenge)
            )?;
            Ok::<_, anyhow::Error>(())
        })?;
    job::Candidates::verify([linux_stage, windows_stage], commit, tree, &challenge)
}

fn log_tool(label: &str, path: &Path, build_id: &str) -> Result<()> {
    full_sha(build_id).with_context(|| format!("{label} has no committed build identity"))?;
    println!(
        "{label} {}: policy {}, build {build_id}, SHA-256 {}",
        path.display(),
        super::PUBLICATION_POLICY,
        job::hash_file(path)?
    );
    Ok(())
}

async fn wait_for_windows(command: Command) -> Result<()> {
    let mut child = tokio::process::Command::from(command)
        .stdin(Stdio::piped())
        .spawn()
        .context("start the Windows Toryo job submitter")?;
    // Child::wait closes stdin unless taken. EOF tells Windows to release its
    // Toryo connection when this coordinator exits or the Linux build fails.
    let _coordinator = child
        .stdin
        .take()
        .context("missing Windows coordinator pipe")?;
    let status = child
        .wait()
        .await
        .context("wait for the Windows Toryo job submitter")?;
    ensure!(
        status.success(),
        "Windows Toryo release job failed ({status})"
    );
    Ok(())
}

async fn submit_linux(config: &Config, commit: &str, output: &Path, challenge: &str) -> Result<()> {
    let owner_key = fs::read_to_string(config.wsl_state.join("owner-key"))
        .context("Start the enrolled WSL Toryo before running the self-build")?;
    let workspace = WorkspaceId(
        fs::read_to_string(config.wsl_state.join("workspace-id"))?
            .trim()
            .to_owned(),
    );
    let argv = |cache| {
        ["/bin/bash", "-c", LINUX_BUILD, "release", commit, cache]
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    let job = BuildJob {
        endpoint: Endpoint::Unix(config.wsl_state.join("socket")),
        owner_key: owner_key.trim(),
        workspace,
        repository: &config.repository,
        commit,
        platform: LINUX_X64,
        placement: Placement::ReleaseBuild,
        output,
        challenge,
        argv: argv("release"),
        legacy_build: Some((Placement::SharedBuild, argv("legacy"))),
    };
    job.run().await
}

const LINUX_BUILD: &str = r#"
set -euo pipefail
export CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 TMPDIR=/tmp TMP=/tmp TEMP=/tmp
if [[ "${2:-release}" == legacy ]]; then
    mkdir -p -- "${CARGO_TARGET_DIR:?}"
    build_root=$(mktemp -d "${CARGO_TARGET_DIR}/release-build.XXXXXXXX")
    trap 'rm -rf -- "$build_root"' EXIT
    export CARGO_TARGET_DIR="$build_root"
fi
test -d "${CARGO_TARGET_DIR:?}"
export FUZUKUE_CLIENT_BUILD_ID="$1"
cargo build --locked --offline --release -p toryo-core --features developer-release --bin fuzukue-release
/bin/bash scripts/build-update-linux.sh --source . "$1" release-output "$CARGO_TARGET_DIR/release/fuzukue-release"
"#;

pub(super) fn git(repo: &Path) -> Command {
    let mut command = crate::git::command(repo);
    command
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1");
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn coordinator_cache_rejects_stale_builds_with_the_same_policy() {
        let script = include_str!("../../scripts/self-update.sh");
        // Exercise the cache predicate without entering the live update script.
        let (_, predicate) = script.split_once("coordinator_matches() {\n").unwrap();
        let (predicate, _) = predicate.split_once("\n}\n").unwrap();
        let script = format!(
            "set -eu\ncoordinator_matches() {{\n{predicate}\n}}\n{}",
            r#"
policy=remote-main-paired-build-v1
revision=47b8f18984e67445b44bf64e45d867707ecf992c
fake_coordinator() {
    case "$1" in
        publication-policy) printf '%s\n' "$installed_policy" ;;
        build-id) printf '%s\n' "$installed_revision" ;;
    esac
}
installed_policy=$policy
installed_revision=94ced553677093ecb4ae2e551d6fb6864c865b51
if coordinator_matches fake_coordinator; then exit 1; fi
installed_revision=$revision
coordinator_matches fake_coordinator
installed_policy=outdated
if coordinator_matches fake_coordinator; then exit 1; fi
"#
        );
        let output = Command::new("bash").args(["-c", &script]).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn git_output(repo: &Path, args: &[&str]) -> String {
        let output = git(repo).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn commit(repo: &Path, contents: &str) -> String {
        fs::write(repo.join("tracked.txt"), contents).unwrap();
        git_output(repo, &["add", "tracked.txt"]);
        git_output(
            repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                contents,
            ],
        );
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
        let remote = directory.path().join("origin");
        fs::create_dir(&remote).unwrap();
        git_output(&remote, &["init", "-q", "--bare", "-b", "main"]);
        git_output(&wsl, &["remote", "add", "origin", remote.to_str().unwrap()]);
        let common = commit(&wsl, "base");
        prepare_commit(&windows, &wsl, &common).unwrap();
        git_output(&windows, &["reset", "--hard", &common]);
        let selected = commit(&wsl, "requested remote main");
        git_output(&wsl, &["push", "-q", "origin", "main"]);
        git_output(&wsl, &["reset", "--hard", &common]);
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
        settings.resolve(&selected).unwrap();
        assert!(settings.resolve(&common).is_err());
        assert!(settings.resolve(&topic).is_err());
        assert!(settings.resolve("--help").is_err());
        assert!(settings.resolve(&selected[..9]).is_err());
        assert!(resolve_commit(&windows, &selected).unwrap().is_none());
        prepare_commit(&windows, &wsl, &selected).unwrap();
        assert_eq!(
            git_tree(&windows, &selected).unwrap(),
            git_tree(&wsl, &selected).unwrap()
        );
        git_output(&wsl, &["push", "-q", "--force", "origin", "HEAD:main"]);
        assert!(settings.resolve(&selected).is_err());
        assert_eq!(resolve_commit(&windows, &selected).unwrap(), Some(selected));
        assert_eq!(
            git_output(&windows, &["rev-parse", "HEAD", MAIN]),
            format!("{common}\n{common}")
        );
        assert_eq!(git_output(&wsl, &["rev-parse", "HEAD"]), topic);
        assert_eq!(
            fs::read_to_string(windows.join("tracked.txt")).unwrap(),
            "dirty Windows tree"
        );
        assert_eq!(
            fs::read_to_string(wsl.join("tracked.txt")).unwrap(),
            "dirty WSL tree"
        );
        assert!(!windows.join(".git/FETCH_HEAD").exists());
    }
}
