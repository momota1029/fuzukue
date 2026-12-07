use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{self, Seek, SeekFrom},
    path::PathBuf,
    process::{Command, Stdio},
};

#[cfg(test)]
#[path = "release_tests.rs"]
mod tests;

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Release {
    schema: u32,
    pub(super) revision: String,
    pub(super) protocol: Protocol,
    pub(super) artifacts: Vec<Artifact>,
    // Kept separate so existing readers can still install the binary set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows_launcher: Option<Artifact>,
}

pub(super) const WINDOWS_LAUNCHER: &str = "dogfood-windows.ps1";

impl Release {
    fn files(&self) -> impl Iterator<Item = &Artifact> {
        self.artifacts.iter().chain(self.windows_launcher.iter())
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Artifact {
    pub(super) platform: Platform,
    pub(super) role: Role,
    pub(super) file: String,
    size: u64,
    sha256: String,
}

impl Artifact {
    pub(super) fn path(&self, root: &Path) -> PathBuf {
        root.join("artifacts")
            .join(self.role.name())
            .join(self.platform.name())
            .join(&self.file)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Channel {
    schema: u32,
    name: String,
    pub(super) sequence: u64,
    pub(super) revision: String,
    pub(super) manifest_sha256: String,
}

#[derive(Deserialize, Serialize)]
struct SignedChannel {
    payload: String,
    signature: String,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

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

fn verify_stream(
    mut source: impl Read,
    destination: Option<&Path>,
    artifact: &Artifact,
) -> Result<()> {
    let mut sha = Sha256::new();
    if let Some(destination) = destination {
        fs::create_dir_all(destination.parent().context("missing artifact directory")?)?;
        let mut output = fs::File::create_new(destination)?;
        let count = io::copy(
            &mut (&mut source).take(artifact.size + 1),
            &mut HashWriter(&mut output, &mut sha),
        )?;
        if count != artifact.size {
            bail!("artifact changed size during copy");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        output.sync_all()?;
    } else {
        let count = io::copy(&mut source.take(artifact.size + 1), &mut sha)?;
        if count != artifact.size {
            bail!("artifact changed size during verification");
        }
    }
    if format!("{:x}", sha.finalize()) != artifact.sha256 {
        bail!("SHA-256 mismatch for {}", artifact.file);
    }
    Ok(())
}

struct HashWriter<'a>(&'a mut fs::File, &'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1.update(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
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
    let negotiation = git()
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
    write_json(
        &stage.path().join("manifest.json"),
        &Release {
            schema: SCHEMA,
            revision: commit.into(),
            protocol,
            artifacts,
            windows_launcher,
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

const MAX_ARTIFACT: u64 = 2 * 1024 * 1024 * 1024;

fn validate(manifest: &Release, platforms: &[Platform]) -> Result<()> {
    revision(&manifest.revision)?;
    if manifest.schema != SCHEMA || !manifest.protocol.valid() {
        bail!("unsupported release schema or protocol window");
    }
    let expected: BTreeSet<_> = platforms
        .iter()
        .flat_map(|&platform| {
            ORDER.into_iter().flat_map(move |role| {
                platform
                    .files(role)
                    .into_iter()
                    .map(move |file| (platform, role, file))
            })
        })
        .collect();
    let mut found = BTreeSet::new();
    for artifact in &manifest.artifacts {
        if artifact.size == 0
            || artifact.size > MAX_ARTIFACT
            || artifact.sha256.len() != 64
            || !artifact.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || !found.insert((artifact.platform, artifact.role, artifact.file.clone()))
        {
            bail!("invalid or duplicate release artifact");
        }
    }
    if expected != found {
        bail!("release is missing required artifacts or contains unexpected paths");
    }
    if let Some(launcher) = &manifest.windows_launcher {
        ensure!(
            platforms.contains(&WINDOWS_X64)
                && launcher.platform == WINDOWS_X64
                && launcher.role == Role::Server
                && launcher.file == WINDOWS_LAUNCHER
                && (1..=MAX_METADATA).contains(&launcher.size)
                && launcher.sha256.len() == 64
                && launcher.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid Windows launcher artifact"
        );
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
    let channel_path = channel_path(feed, name)?;
    fs::create_dir_all(feed)?;
    let _lock = super::install::exclusive(feed)?;
    let key = parse_private(&read_bytes(private)?)?;
    if sequence == 0
        || (channel_path.exists()
            && sequence <= read_channel(feed, name, key.public_key().as_ref())?.sequence)
    {
        bail!("channel sequence must advance");
    }

    let mut release: Release = read_json(&linux.join("manifest.json"))?;
    let other: Release = read_json(&windows.join("manifest.json"))?;
    validate(&release, &[LINUX_X64])?;
    validate(&other, &[WINDOWS_X64])?;
    if release.revision != other.revision
        || release.protocol != other.protocol
        || release.protocol != promoted_protocol(repo, &release.revision)?
    {
        bail!("packages must agree on the promoted commit and protocol window");
    }

    release.artifacts.extend(other.artifacts);
    release.windows_launcher = other.windows_launcher;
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
    )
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
    let envelope: SignedChannel =
        serde_json::from_slice(&read_metadata(feed::open(feed, &path)?)?)?;
    let payload = STANDARD.decode(envelope.payload)?;
    let signature = STANDARD.decode(envelope.signature)?;
    UnparsedPublicKey::new(&ED25519, public)
        .verify(&payload, &signature)
        .map_err(|_| anyhow::anyhow!("invalid channel signature"))?;
    let channel: Channel = serde_json::from_slice(&payload)?;
    revision(&channel.revision)?;
    if channel.schema != SCHEMA || channel.sequence == 0 || channel.name != name {
        bail!("invalid channel metadata");
    }
    Ok(channel)
}

pub(super) fn read_release(feed: &Path, channel: &Channel) -> Result<(Release, PathBuf)> {
    let root = Path::new("releases").join(&channel.revision);
    let bytes = read_metadata(feed::open(feed, &root.join("manifest.json"))?)?;
    if hash(&bytes) != channel.manifest_sha256 {
        bail!("release manifest SHA-256 mismatch");
    }
    let release: Release = serde_json::from_slice(&bytes)?;
    let mut platforms = vec![LINUX_X64, WINDOWS_X64];
    // Future optional targets use the same artifact schema.
    platforms.extend(
        release.artifacts.iter().filter_map(|artifact| {
            (artifact.platform.os == Os::Macos).then_some(artifact.platform)
        }),
    );
    platforms.sort_unstable();
    platforms.dedup();
    validate(&release, &platforms)?;
    if release.revision != channel.revision {
        bail!("release revision does not match the channel");
    }
    Ok((release, root))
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
            if artifact.file == WINDOWS_LAUNCHER && !destination.exists() {
                let stage = tempfile::tempdir_in(destination.parent().expect("role directory"))?;
                let verified = stage.path().join(WINDOWS_LAUNCHER);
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
