use super::*;
use crate::update_channel::release::{channel_path, read_channel, sync_tree, verify_copy};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use sha2::{Digest, Sha256};
use std::io::{self, Seek, SeekFrom};
#[cfg(test)]
use std::process::{Command, Stdio};

mod live;
#[cfg(test)]
mod tests;
mod windows_updater;
#[cfg(all(test, windows))]
pub(crate) use windows_updater::bundle as bundle_windows_updater;

pub(super) use live::LivePublication;

pub(super) fn keygen(private: &Path, public: &Path) -> Result<()> {
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| anyhow::anyhow!("could not create Ed25519 key"))?;
    let parsed = parse_private(key.as_ref())?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(private)?;
    output.write_all(key.as_ref())?;
    output.sync_all()?;
    let mut public = fs::File::create_new(public)?;
    public.write_all(parsed.public_key().as_ref())?;
    public.sync_all()?;
    Ok(())
}

fn parse_private(bytes: &[u8]) -> Result<Ed25519KeyPair> {
    Ed25519KeyPair::from_pkcs8(bytes).map_err(|_| anyhow::anyhow!("invalid Ed25519 private key"))
}

#[cfg(test)]
fn promoted_protocol(repo: &Path, commit: &str) -> Result<Protocol> {
    revision(commit)?;
    let git = || {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(repo)
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .stdin(Stdio::null());
        command
    };
    let history = git()
        .args(["rev-list", "--first-parent", "refs/heads/main"])
        .output()?;
    if !history.status.success()
        || !std::str::from_utf8(&history.stdout)?
            .lines()
            .any(|line| line == commit)
    {
        bail!("{commit} is outside the first-parent history of local main");
    }
    git_protocol(repo, commit)
}

fn git_protocol(repo: &Path, commit: &str) -> Result<Protocol> {
    let negotiation = super::build::git(repo)
        .args([
            "show",
            &format!("{commit}:crates/fuzukue-server-protocol/src/negotiation.rs"),
        ])
        .output()?;
    if !negotiation.status.success() {
        bail!("the promoted revision has no protocol negotiation metadata");
    }
    protocol_from_source(std::str::from_utf8(&negotiation.stdout)?)
}

fn protocol_from_source(source: &str) -> Result<Protocol> {
    let constant = |name: &str| -> Result<u32> {
        let prefix = format!("pub const {name}: u32 = ");
        let value = source
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .and_then(|line| line.strip_suffix(';'))
            .context("missing protocol constant")?;
        Ok(value.parse()?)
    };
    let current = constant("CURRENT")?;
    let protocol = Protocol {
        current,
        max: current,
        min: constant("LEGACY")?,
    };
    if !protocol.valid() {
        bail!("the promoted revision has an invalid protocol window");
    }
    Ok(protocol)
}

pub(super) fn package(source: &Path, commit: &str, bin: &Path, output: &Path) -> Result<()> {
    package_for_platform(source, commit, bin, output, Platform::native()?)
}

fn package_for_platform(
    source: &Path,
    commit: &str,
    bin: &Path,
    output: &Path,
    platform: Platform,
) -> Result<()> {
    revision(commit)?;
    let input = source.join("crates/fuzukue-server-protocol/src/negotiation.rs");
    let protocol = protocol_from_source(std::str::from_utf8(&read_bytes(&input)?)?)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    if output.exists() {
        bail!("package already exists: {}", output.display());
    }
    let stage = tempfile::tempdir_in(parent)?;
    let mut artifacts = Vec::new();
    for role in ORDER {
        for file in platform.files(role) {
            let input = bin.join(&file);
            let mut binary = fs::File::open(&input)?;
            check_binary(&mut binary, platform)
                .with_context(|| format!("invalid executable {}", input.display()))?;
            binary.rewind()?;
            artifacts.push(package_file(
                binary,
                &input,
                stage.path(),
                platform,
                role,
                file,
            )?);
        }
    }
    // Older source snapshots predate the managed Windows entry point.
    let windows_launcher = if platform == WINDOWS_X64
        && source.join("scripts/install-managed-windows.ps1").is_file()
    {
        let input = source.join("scripts").join(WINDOWS_LAUNCHER);
        Some(package_file(
            fs::File::open(&input)?,
            &input,
            stage.path(),
            platform,
            Role::Server,
            WINDOWS_LAUNCHER.into(),
        )?)
    } else {
        None
    };
    let mut windows_enrollment = Vec::new();
    let has_enrollment = windows_launcher.is_some()
        && (source.join("crates/fuzukue-launcher/Cargo.toml").is_file()
            || source
                .join("crates/toryo-core/src/bin/fuzukue-launcher.rs")
                .is_file());
    let needs_updater = platform == WINDOWS_X64 && source.join(windows_updater::SOURCE).is_file();
    ensure!(
        !needs_updater || has_enrollment,
        "Windows updater requires the enrollment launcher"
    );
    if has_enrollment {
        let bundle_dir = tempfile::tempdir_in(parent)?;
        let launcher = if needs_updater {
            let path = windows_updater::bundle(bin, bundle_dir.path())?;
            windows_updater::verify(&path)?;
            path
        } else {
            bin.join(windows_updater::LAUNCHER)
        };
        for (input, name) in [
            (launcher, windows_updater::LAUNCHER),
            (
                source.join("crates/fuzukue/assets/app-icon/windows/fuzukue.ico"),
                "fuzukue.ico",
            ),
        ] {
            windows_enrollment.push(package_file(
                fs::File::open(&input)?,
                &input,
                stage.path(),
                platform,
                Role::Server,
                name.into(),
            )?);
        }
    }
    write_json(
        &stage.path().join("manifest.json"),
        &Release {
            schema: SCHEMA,
            revision: commit.into(),
            protocol,
            artifacts,
            windows_launcher,
            windows_enrollment,
        },
    )?;
    fs::rename(stage.path(), output)?;
    sync_directory(parent)
}

fn package_file(
    mut file: fs::File,
    input: &Path,
    stage: &Path,
    platform: Platform,
    role: Role,
    name: String,
) -> Result<Artifact> {
    let mut sha = Sha256::new();
    let size = io::copy(&mut file, &mut sha)?;
    if size == 0 || size > MAX_ARTIFACT {
        bail!("unexpected size for {}", input.display());
    }
    let artifact = Artifact {
        platform,
        role,
        file: name,
        size,
        sha256: format!("{:x}", sha.finalize()),
    };
    verify_copy(input, Some(&artifact.path(stage)), &artifact)?;
    Ok(artifact)
}

fn check_binary(input: &mut (impl Read + Seek), platform: Platform) -> Result<()> {
    let mut header = [0; 64];
    input.read_exact(&mut header)?;
    let valid = match platform {
        LINUX_X64 => header[..6] == *b"\x7fELF\x02\x01" && header[18..20] == [62, 0],
        WINDOWS_X64 if header[..2] == *b"MZ" => {
            let offset = u32::from_le_bytes(header[60..64].try_into()?) as u64;
            input.seek(SeekFrom::Start(offset))?;
            input.read_exact(&mut header[..6])?;
            header[..6] == *b"PE\0\0\x64\x86"
        }
        _ => false,
    };
    if !valid {
        bail!("executable format does not match {}", platform.name());
    }
    Ok(())
}

#[cfg(test)]
fn publish(
    repo: &Path,
    feed: &Path,
    linux: &Path,
    windows: &Path,
    name: &str,
    sequence: u64,
    private: &Path,
) -> Result<()> {
    publish_packages(
        repo,
        &[feed],
        linux,
        windows,
        name,
        Some(sequence),
        private,
        None,
    )
    .map(|_| ())
}

#[cfg(test)]
fn publish_self(
    repo: &Path,
    feeds: [&Path; 2],
    linux: &Path,
    windows: &Path,
    name: &str,
    commit: &str,
    private: &Path,
) -> Result<u64> {
    publish_packages(
        repo,
        &feeds,
        linux,
        windows,
        name,
        None,
        private,
        Some(commit),
    )
}

#[cfg(test)]
fn publish_packages(
    repo: &Path,
    feeds: &[&Path],
    linux: &Path,
    windows: &Path,
    name: &str,
    sequence: Option<u64>,
    private: &Path,
    commit: Option<&str>,
) -> Result<u64> {
    let mut roots = Vec::new();
    for feed in feeds {
        channel_path(feed, name)?;
        fs::create_dir_all(feed)?;
        roots.push(fs::canonicalize(feed)?);
    }
    roots.sort();
    roots.dedup();
    ensure!(
        roots.len() == feeds.len(),
        "update feeds must use distinct directories"
    );
    let _locks = roots
        .iter()
        .map(|feed| super::install::exclusive(feed))
        .collect::<Result<Vec<_>>>()?;
    let key = parse_private(&read_bytes(private)?)?;

    let mut current: Option<Channel> = None;
    for feed in &roots {
        if !channel_path(feed, name)?.try_exists()? {
            continue;
        }
        let channel = read_channel(feed, name, key.public_key().as_ref())?;
        if let Some(head) = &current {
            if head.sequence == channel.sequence {
                ensure!(
                    head.revision == channel.revision
                        && head.manifest_sha256 == channel.manifest_sha256,
                    "signed feeds disagree at sequence {}",
                    head.sequence
                );
            }
        }
        if current
            .as_ref()
            .is_none_or(|head| channel.sequence > head.sequence)
        {
            current = Some(channel);
        }
    }
    let previous = current.as_ref().map_or(0, |value| value.sequence);
    let sequence = match sequence {
        Some(sequence) if sequence > previous => sequence,
        Some(_) => bail!("channel sequence must advance"),
        None if current
            .as_ref()
            .is_some_and(|channel| Some(channel.revision.as_str()) == commit) =>
        {
            previous
        }
        None => previous
            .checked_add(1)
            .context("channel sequence exhausted")?,
    };

    let release: Release = read_json(&linux.join("manifest.json"))?;
    let other: Release = read_json(&windows.join("manifest.json"))?;
    let selected = commit.unwrap_or(&release.revision).to_owned();
    if commit.is_none() {
        promoted_protocol(repo, &selected)?;
    }
    let release = combine_release(repo, &selected, release, other)?;
    let updater_carrier = updater_carrier(repo, &release)?;
    let bytes = serde_json::to_vec(&release)?;
    let manifest_sha256 = hash(&bytes);
    if let Some(head) = current.filter(|head| head.sequence == sequence) {
        ensure!(
            head.manifest_sha256 == manifest_sha256,
            "the signed revision has changed contents"
        );
    }

    // A channel pointer must never refer to a release that is still being copied.
    for feed in &roots {
        stage_release(
            feed,
            linux,
            windows,
            &release,
            &bytes,
            updater_carrier.as_deref(),
        )?;
    }
    let payload = serde_json::to_vec(&Channel {
        schema: SCHEMA,
        sequence,
        name: name.into(),
        revision: release.revision,
        manifest_sha256,
    })?;
    let envelope = SignedChannel {
        signature: STANDARD.encode(key.sign(&payload).as_ref()),
        payload: STANDARD.encode(payload),
    };
    let envelope = serde_json::to_vec(&envelope)?;
    let mut heads = Vec::new();
    for feed in &roots {
        let path = channel_path(feed, name)?;
        heads.push((stage_write(&path, &envelope)?, path));
    }
    for (stage, path) in heads {
        commit_write(stage, &path)?;
    }
    Ok(sequence)
}

fn combine_release(
    repo: &Path,
    commit: &str,
    mut linux: Release,
    windows: Release,
) -> Result<Release> {
    validate(&linux, &[LINUX_X64])?;
    validate(&windows, &[WINDOWS_X64])?;
    ensure!(
        linux.revision == commit
            && windows.revision == commit
            && linux.protocol == windows.protocol
            && linux.protocol == git_protocol(repo, commit)?,
        "packages must agree on the release commit and protocol window"
    );
    linux.artifacts.extend(windows.artifacts);
    linux.windows_launcher = windows.windows_launcher;
    linux.windows_enrollment = windows.windows_enrollment;
    Ok(linux)
}

fn source_file(repo: &Path, commit: &str, path: &str) -> Result<bool> {
    let output = super::build::git(repo)
        .args(["ls-tree", "--full-tree", commit, "--", path])
        .output()?;
    ensure!(
        output.status.success(),
        "cannot check release source {path}"
    );
    Ok(!output.stdout.is_empty())
}

fn updater_carrier(repo: &Path, release: &Release) -> Result<Option<std::path::PathBuf>> {
    if !source_file(repo, &release.revision, windows_updater::SOURCE)? {
        return Ok(None);
    }
    Ok(Some(
        release
            .windows_enrollment
            .iter()
            .find(|artifact| artifact.file == windows_updater::LAUNCHER)
            .context("missing Windows updater carrier")?
            .path(Path::new("")),
    ))
}

fn stage_release(
    feed: &Path,
    linux: &Path,
    windows: &Path,
    release: &Release,
    bytes: &[u8],
    updater_carrier: Option<&Path>,
) -> Result<()> {
    let releases = feed.join("releases");
    fs::create_dir_all(&releases)?;
    ensure!(
        releases.canonicalize()? == feed.canonicalize()?.join("releases"),
        "release directory is outside the feed"
    );
    let target = releases.join(&release.revision);
    let stage = if target.try_exists()? {
        ensure!(
            target.canonicalize()? == releases.canonicalize()?.join(&release.revision),
            "release is outside its fixed path"
        );
        if read_bytes(&target.join("manifest.json"))? != bytes {
            bail!("an immutable release already exists with different contents");
        }
        None
    } else {
        Some(tempfile::tempdir_in(&releases)?)
    };
    for artifact in release.files() {
        if let Some(stage) = &stage {
            let source = if artifact.platform == LINUX_X64 {
                linux
            } else {
                windows
            };
            verify_copy(
                &artifact.path(source),
                Some(&artifact.path(stage.path())),
                artifact,
            )?;
        } else {
            verify_copy(&artifact.path(&target), None, artifact)?;
        }
    }
    if let Some(carrier) = updater_carrier {
        let root = stage
            .as_ref()
            .map_or(target.as_path(), |stage| stage.path());
        windows_updater::verify(&root.join(carrier))?;
    }
    if let Some(stage) = stage {
        atomic_write(&stage.path().join("manifest.json"), bytes)?;
        sync_tree(stage.path())?;
        fs::rename(stage.path(), &target)?;
        sync_directory(&releases)?;
    }

    Ok(())
}
