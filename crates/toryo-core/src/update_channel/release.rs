use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Seek, SeekFrom},
    path::PathBuf,
    process::{Command, Stdio},
};

#[cfg(test)]
#[path = "release_tests.rs"]
mod tests;

fn verify_copy(source: &Path, destination: Option<&Path>, artifact: &Artifact) -> Result<()> {
    let metadata = source
        .symlink_metadata()
        .with_context(|| format!("locate artifact {}", source.display()))?;
    if !metadata.is_file() || metadata.len() != artifact.size {
        bail!("unexpected artifact type or size for {}", source.display());
    }
    verify_stream(fs::File::open(source)?, destination, artifact)
        .with_context(|| format!("verify {}", source.display()))
}

fn verify_stream(source: impl Read, destination: Option<&Path>, artifact: &Artifact) -> Result<()> {
    if let Some(destination) = destination {
        fs::create_dir_all(destination.parent().context("missing artifact directory")?)?;
        let mut output = fs::File::create_new(destination)?;
        artifact.copy_verified(source, &mut output)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        output.sync_all()?;
    } else {
        artifact.copy_verified(source, io::sink())?;
    }
    Ok(())
}

fn channel_path(feed: &Path, name: &str) -> Result<PathBuf> {
    if !matches!(name, "dogfood" | "stable") {
        bail!("unknown channel {name}");
    }
    Ok(feed.join("channels").join(name).join("manifest.json"))
}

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
    let negotiation = Command::new("git")
        .arg("-C")
        .arg(repo)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .stdin(Stdio::null())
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
    revision(commit)?;
    let input = source.join("crates/fuzukue-server-protocol/src/negotiation.rs");
    let protocol = protocol_from_source(std::str::from_utf8(&read_bytes(&input)?)?)?;
    let platform = Platform::native()?;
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
            artifacts.push(package_file(binary, &input, stage.path(), platform, role, file)?);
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
    if windows_launcher.is_some()
        && source.join("crates/toryo-core/src/bin/fuzukue-launcher.rs").is_file()
    {
        for (input, name) in [
            (bin.join("fuzukue-launcher.exe"), "fuzukue-launcher.exe"),
            (
                source.join("crates/fuzukue/assets/app-icon/windows/fuzukue.ico"),
                "fuzukue.ico",
            ),
        ] {
            windows_enrollment.push(package_file(
                fs::File::open(&input)?, &input, stage.path(), platform, Role::Server, name.into(),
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

fn check_binary(input: &mut fs::File, platform: Platform) -> Result<()> {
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


pub(super) fn publish(
    repo: &Path,
    feed: &Path,
    linux: &Path,
    windows: &Path,
    name: &str,
    sequence: u64,
    private: &Path,
) -> Result<()> {
    publish_packages(repo, feed, linux, windows, name, Some(sequence), private, None).map(|_| ())
}

pub(super) fn publish_self(
    repo: &Path, feed: &Path, linux: &Path, windows: &Path,
    name: &str, commit: &str, private: &Path,
) -> Result<u64> {
    publish_packages(repo, feed, linux, windows, name, None, private, Some(commit))
}

fn publish_packages(
    repo: &Path, feed: &Path, linux: &Path, windows: &Path,
    name: &str, sequence: Option<u64>, private: &Path, commit: Option<&str>,
) -> Result<u64> {
    let channel_path = channel_path(feed, name)?;
    fs::create_dir_all(feed)?;
    let _lock = super::install::exclusive(feed)?;
    let key = parse_private(&read_bytes(private)?)?;
    let current = channel_path.exists()
        .then(|| read_channel(feed, name, key.public_key().as_ref()))
        .transpose()?;
    let previous = current.as_ref().map_or(0, |value| value.sequence);
    let sequence = match sequence {
        Some(sequence) if sequence > previous => sequence,
        Some(_) => bail!("channel sequence must advance"),
        None if current.as_ref().is_some_and(|channel| Some(channel.revision.as_str()) == commit) => previous,
        None => previous.checked_add(1).context("channel sequence exhausted")?,
    };

    let mut release: Release = read_json(&linux.join("manifest.json"))?;
    let other: Release = read_json(&windows.join("manifest.json"))?;
    validate(&release, &[LINUX_X64])?;
    validate(&other, &[WINDOWS_X64])?;
    let expected = if let Some(commit) = commit {
        ensure!(release.revision == commit, "package is for a different release commit");
        git_protocol(repo, commit)?
    } else {
        promoted_protocol(repo, &release.revision)?
    };
    ensure!(
        release.revision == other.revision && release.protocol == other.protocol
            && release.protocol == expected,
        "packages must agree on the release commit and protocol window"
    );

    release.artifacts.extend(other.artifacts);
    release.windows_launcher = other.windows_launcher;
    release.windows_enrollment = other.windows_enrollment;
    let bytes = serde_json::to_vec(&release)?;
    let releases = feed.join("releases");
    fs::create_dir_all(&releases)?;
    let target = releases.join(&release.revision);
    let stage = if target.exists() {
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
    if let Some(stage) = stage {
        write_json(&stage.path().join("manifest.json"), &release)?;
        sync_tree(stage.path())?;
        fs::rename(stage.path(), &target)?;
        sync_directory(&releases)?;
    }

    let payload = serde_json::to_vec(&Channel {
        schema: SCHEMA,
        sequence,
        name: name.into(),
        revision: release.revision,
        manifest_sha256: hash(&bytes),
    })?;
    write_json(
        &channel_path,
        &SignedChannel {
            signature: STANDARD.encode(key.sign(&payload).as_ref()),
            payload: STANDARD.encode(payload),
        },
    )?;
    Ok(sequence)
}

fn sync_tree(path: &Path) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        }
    }
    sync_directory(path)
}

pub(super) fn read_channel(feed: &Path, name: &str, public: &[u8]) -> Result<Channel> {
    let path = channel_path(Path::new(""), name)?;
    verify_channel(&read_metadata(feed::open(feed, &path)?)?, name, public)
}

pub(super) fn read_release(feed: &Path, channel: &Channel) -> Result<(Release, PathBuf)> {
    let root = Path::new("releases").join(&channel.revision);
    let bytes = read_metadata(feed::open(feed, &root.join("manifest.json"))?)?;
    Ok((verify_release(&bytes, channel)?, root))
}

pub(super) fn client_release(feed: &Path, name: &str, public: &[u8]) -> Result<super::ClientRelease> {
    let path = channel_path(Path::new(""), name)?;
    let envelope = read_metadata(feed::open(feed, &path)?)?;
    let channel = verify_channel(&envelope, name, public)?;
    let root = Path::new("releases").join(&channel.revision);
    let bytes = read_metadata(feed::open(feed, &root.join("manifest.json"))?)?;
    let release = verify_release(&bytes, &channel)?;
    Ok(super::ClientRelease {
        channel,
        release,
        metadata: fuzukue_server_protocol::update::ClientUpdateMetadata {
            channel: String::from_utf8(envelope)?,
            release: String::from_utf8(bytes)?,
        },
        feed: feed.to_owned(),
        root,
    })
}

pub(super) fn install_release(
    root: &Path,
    release: &Release,
    feed: &Path,
    source: &Path,
    platform: Platform,
) -> Result<()> {
    let artifacts: Vec<_> = release
        .files()
        .filter(|a| a.platform == platform)
        .collect();
    if artifacts.is_empty() {
        bail!("release has no artifacts for {}", platform.name());
    }
    let versions = root.join("versions");
    fs::create_dir_all(&versions)?;
    let target = versions.join(&release.revision);
    if target.exists() {
        for artifact in artifacts {
            let destination = target.join(artifact.role.name()).join(&artifact.file);
            if [WINDOWS_LAUNCHER, "fuzukue-launcher.exe", "fuzukue.ico"]
                .contains(&artifact.file.as_str()) && !destination.exists()
            {
                let stage = tempfile::tempdir_in(destination.parent().expect("role directory"))?;
                let verified = stage.path().join(&artifact.file);
                verify_stream(
                    feed::open(feed, &artifact.path(source))?,
                    Some(&verified),
                    artifact,
                )?;
                fs::rename(verified, &destination)?;
                sync_directory(destination.parent().expect("role directory"))?;
            } else {
                verify_copy(&destination, None, artifact)?;
            }
        }
        return Ok(());
    }

    // Keep downloaded bytes on error for inspection. A retry uses a fresh stage.
    let inbox = root.join("inbox");
    fs::create_dir_all(&inbox)?;
    let stage = tempfile::tempdir_in(&inbox)?.keep();
    for artifact in artifacts {
        let destination = stage.join(artifact.role.name()).join(&artifact.file);
        verify_stream(
            feed::open(feed, &artifact.path(source))?,
            Some(&destination),
            artifact,
        )?;
    }
    sync_tree(&stage)?;
    fs::rename(&stage, &target)?;
    sync_directory(&versions)?;
    sync_directory(&inbox)
}
