//! The signed native update feed format used by Toryo and the desktop client.

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub const SCHEMA: u32 = 1;
pub const MAX_METADATA: u64 = 1024 * 1024;
pub const WINDOWS_LAUNCHER: &str = "dogfood-windows.ps1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Toryo,
    Server,
    Client,
}

pub const ORDER: [Role; 3] = [Role::Toryo, Role::Server, Role::Client];

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Toryo => "toryo",
            Self::Server => "server",
            Self::Client => "client",
        }
    }

    pub fn parse(name: &str) -> Result<Self> {
        ORDER
            .into_iter()
            .find(|role| role.name() == name)
            .with_context(|| format!("unknown component {name}"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Windows,
    Linux,
    Macos,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    X64,
    Arm64,
}

pub const LINUX_X64: Platform = Platform {
    os: Os::Linux,
    arch: Arch::X64,
};
pub const WINDOWS_X64: Platform = Platform {
    os: Os::Windows,
    arch: Arch::X64,
};

impl Platform {
    pub fn native() -> Result<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", "x86_64") => Ok(WINDOWS_X64),
            ("linux", "x86_64") => Ok(LINUX_X64),
            ("macos", "x86_64") => Ok(Self {
                os: Os::Macos,
                arch: Arch::X64,
            }),
            ("macos", "aarch64") => Ok(Self {
                os: Os::Macos,
                arch: Arch::Arm64,
            }),
            (os, arch) => bail!("unsupported update target {os}/{arch}"),
        }
    }

    pub fn name(self) -> String {
        let os = match self.os {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::Macos => "macos",
        };
        let arch = match self.arch {
            Arch::X64 => "x64",
            Arch::Arm64 => "arm64",
        };
        format!("{os}-{arch}")
    }

    pub fn files(self, role: Role) -> Vec<String> {
        let names: &[&str] = match role {
            Role::Toryo => &["toryo", "toryo-server"],
            Role::Server => &["fuzukue-server", "fuzukue-git-watch"],
            Role::Client => &["fuzukue-client"],
        };
        let suffix = if self.os == Os::Windows { ".exe" } else { "" };
        names.iter().map(|name| format!("{name}{suffix}")).collect()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Protocol {
    pub current: u32,
    pub min: u32,
    pub max: u32,
}

impl Protocol {
    pub fn valid(self) -> bool {
        self.min > 0 && (self.min..=self.max).contains(&self.current)
    }

    pub fn compatible(self, peer: Self) -> bool {
        self.current.abs_diff(peer.current) <= 1 && self.max.min(peer.max) >= self.min.max(peer.min)
    }

    pub fn parse(value: &str) -> Result<Self> {
        let fields: Vec<_> = value
            .split(':')
            .map(str::parse::<u32>)
            .collect::<std::result::Result<_, _>>()?;
        let [current, min, max] = fields.as_slice() else {
            bail!("expected a peer protocol in current:min:max form");
        };
        let protocol = Self {
            current: *current,
            min: *min,
            max: *max,
        };
        if !protocol.valid() {
            bail!("invalid peer protocol window");
        }
        Ok(protocol)
    }
}

pub fn revision(value: &str) -> Result<()> {
    if ![40, 64].contains(&value.len())
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("expected a full lowercase Git commit ID");
    }
    Ok(())
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Release {
    pub schema: u32,
    pub revision: String,
    pub protocol: Protocol,
    pub artifacts: Vec<Artifact>,
    // Older readers still see the same binary artifact set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_launcher: Option<Artifact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows_enrollment: Vec<Artifact>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Artifact {
    pub platform: Platform,
    pub role: Role,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

impl Artifact {
    pub fn path(&self, root: &Path) -> PathBuf {
        root.join("artifacts")
            .join(self.role.name())
            .join(self.platform.name())
            .join(&self.file)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Channel {
    pub schema: u32,
    pub name: String,
    pub sequence: u64,
    pub revision: String,
    pub manifest_sha256: String,
}

#[derive(Deserialize, Serialize)]
pub struct SignedChannel {
    pub payload: String,
    pub signature: String,
}

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub const MAX_ARTIFACT: u64 = 2 * 1024 * 1024 * 1024;

pub fn validate(manifest: &Release, platforms: &[Platform]) -> Result<()> {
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
        if !platforms.contains(&WINDOWS_X64)
            || launcher.platform != WINDOWS_X64
            || launcher.role != Role::Server
            || launcher.file != WINDOWS_LAUNCHER
            || !(1..=MAX_METADATA).contains(&launcher.size)
            || launcher.sha256.len() != 64
            || !launcher.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            bail!("invalid Windows launcher artifact");
        }
    }
    let mut enrollment_names = BTreeSet::new();
    for artifact in &manifest.windows_enrollment {
        if !platforms.contains(&WINDOWS_X64)
            || artifact.platform != WINDOWS_X64
            || artifact.role != Role::Server
            || !["fuzukue-launcher.exe", "fuzukue.ico"].contains(&artifact.file.as_str())
            || !enrollment_names.insert(&artifact.file)
            || !(1..=MAX_ARTIFACT).contains(&artifact.size)
            || artifact.sha256.len() != 64
            || !artifact.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            bail!("invalid Windows enrollment artifact");
        }
    }
    Ok(())
}

pub fn verify_channel(bytes: &[u8], name: &str, public: &[u8]) -> Result<Channel> {
    let envelope: SignedChannel = serde_json::from_slice(bytes)?;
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

pub fn verify_release(bytes: &[u8], channel: &Channel) -> Result<Release> {
    verify_release_identity(bytes, &channel.revision, &channel.manifest_sha256)
}

/// Verify a retained release against the revision and manifest hash already
/// accepted into the installation state from a signed channel.
pub fn verify_release_identity(
    bytes: &[u8],
    revision: &str,
    manifest_sha256: &str,
) -> Result<Release> {
    if hash(bytes) != manifest_sha256 {
        bail!("release manifest SHA-256 mismatch");
    }
    let release: Release = serde_json::from_slice(bytes)?;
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
    if release.revision != revision {
        bail!("release revision does not match the channel");
    }
    Ok(release)
}

pub fn read_metadata(input: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(MAX_METADATA + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_METADATA {
        bail!("update metadata exceeds the size limit");
    }
    Ok(bytes)
}

impl Release {
    pub fn files(&self) -> impl Iterator<Item = &Artifact> {
        self.artifacts
            .iter()
            .chain(self.windows_launcher.iter())
            .chain(self.windows_enrollment.iter())
    }

    pub fn client_artifact(&self, platform: Platform) -> Option<&Artifact> {
        self.artifacts
            .iter()
            .find(|artifact| artifact.role == Role::Client && artifact.platform == platform)
    }
}

impl Artifact {
    pub fn copy_verified(&self, source: impl Read, mut destination: impl Write) -> Result<()> {
        let mut sha = Sha256::new();
        let count = io::copy(
            &mut source.take(self.size + 1),
            &mut HashWriter(&mut destination, &mut sha),
        )?;
        if count != self.size {
            bail!("artifact size mismatch for {}", self.file);
        }
        if format!("{:x}", sha.finalize()) != self.sha256 {
            bail!("SHA-256 mismatch for {}", self.file);
        }
        Ok(())
    }
}

struct HashWriter<'a, W>(&'a mut W, &'a mut Sha256);

impl<W: Write> Write for HashWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1.update(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    #[test]
    fn rejects_a_modified_signed_channel_payload() -> Result<()> {
        let key = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        let mut payload = serde_json::to_vec(&Channel {
            schema: SCHEMA,
            name: "dogfood".into(),
            sequence: 8,
            revision: "a".repeat(40),
            manifest_sha256: "b".repeat(64),
        })?;
        let signature = STANDARD.encode(key.sign(&payload).as_ref());
        payload.push(b' ');
        let envelope = serde_json::to_vec(&SignedChannel {
            payload: STANDARD.encode(payload),
            signature,
        })?;
        let error = verify_channel(&envelope, "dogfood", key.public_key().as_ref()).unwrap_err();
        assert_eq!(error.to_string(), "invalid channel signature");
        Ok(())
    }

    #[test]
    fn rejects_a_same_size_artifact_with_a_different_hash() {
        let artifact = Artifact {
            platform: WINDOWS_X64,
            role: Role::Client,
            file: "fuzukue-client.exe".into(),
            size: 4,
            sha256: hash(b"good"),
        };
        let error = artifact
            .copy_verified(b"bad!".as_slice(), io::sink())
            .unwrap_err();
        assert_eq!(error.to_string(), "SHA-256 mismatch for fuzukue-client.exe");
    }
}
