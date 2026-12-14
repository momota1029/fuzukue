//! The Tailscale bootstrap and the authenticated v2 client transport.
use std::{net::SocketAddr, path::Path, time::Duration};

use anyhow::{anyhow, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519},
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{
    negotiation,
    signed_update::{self, Artifact, Channel, Release, Role, WINDOWS_X64},
};

pub mod dev;
pub mod storage;
pub mod tailscale;
pub mod tls;

pub const IO_TIMEOUT: Duration = Duration::from_secs(15);
pub const DELIVERY_TIMEOUT: Duration = Duration::from_secs(300);
pub const CLIENT_EXE: &str = "fuzukue-client.exe";
pub const REMOTE_SETTINGS: &str = "remote-enrollment.json";
pub const CREDENTIAL: &str = "device-key.bin";
pub const PROOF_DOMAIN: &[u8] = b"fuzukue remote client possession\0\x01";
const FRAME_LIMIT: u32 = 3 * 1024 * 1024;

pub type Id = [u8; 16];
pub type Key = [u8; 32];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub node: String,
    pub login: String,
}

impl Peer {
    pub fn validate(&self) -> Result<()> {
        validate_node(&self.node)?;
        ensure!(
            !self.login.trim().is_empty() && self.login.len() <= 256,
            "Invalid Tailscale login"
        );
        Ok(())
    }
}

pub fn validate_node(node: &str) -> Result<()> {
    ensure!(
        !node.is_empty()
            && node.len() <= 128
            && node.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Invalid Tailscale node ID"
    );
    Ok(())
}

pub fn endpoint(address: SocketAddr) -> Result<SocketAddr> {
    ensure!(
        address.is_ipv4()
            && crate::update::operator::is_tailscale(address.ip())
            && address.port() != 0,
        "Expected a Tailscale IPv4 address and a nonzero port"
    );
    Ok(address)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub delivery: Id,
    pub generation: u64,
    pub endpoint: SocketAddr,
    pub server_node: String,
    pub client_node: String,
    pub tls_pin: Key,
    pub client_public: Key,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver: Option<SocketAddr>,
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        endpoint(self.endpoint)?;
        if let Some(receiver) = self.receiver {
            endpoint(receiver)?;
        }
        ensure!(self.generation > 0, "Invalid enrollment generation");
        validate_node(&self.server_node)?;
        validate_node(&self.client_node)?;
        ensure!(
            self.client_node != self.server_node,
            "Enrollment requires two distinct nodes"
        );
        Ok(())
    }

    pub fn load(root: &Path) -> Result<Self> {
        let settings: Self =
            serde_json::from_slice(&storage::read_small(&root.join(REMOTE_SETTINGS), 8192)?)
                .context("Invalid remote enrollment settings")?;
        settings.validate()?;
        Ok(settings)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub settings: Settings,
    pub channel: String,
    pub update_public: Key,
    pub signed_head: String,
    pub manifest: String,
}

pub struct Verified {
    pub head: Channel,
    pub release: Release,
    artifact: usize,
}

impl Verified {
    pub fn artifact(&self) -> &Artifact {
        &self.release.artifacts[self.artifact]
    }
}

impl Offer {
    pub fn verify(&self) -> Result<Verified> {
        self.settings.validate()?;
        ensure!(
            matches!(self.channel.as_str(), "dogfood" | "stable"),
            "Unknown update channel"
        );
        ensure!(
            self.update_public != self.settings.client_public,
            "Signing and device keys must be distinct"
        );
        let head = signed_update::verify_channel(
            &metadata(&self.signed_head)?,
            &self.channel,
            &self.update_public,
        )?;
        let release = signed_update::verify_release(&metadata(&self.manifest)?, &head)?;
        ensure!(
            release.protocol.min <= negotiation::CURRENT
                && release.protocol.max >= negotiation::LEGACY,
            "Incompatible client release protocol"
        );
        let artifact = release
            .artifacts
            .iter()
            .position(|item| {
                item.platform == WINDOWS_X64 && item.role == Role::Client && item.file == CLIENT_EXE
            })
            .context("Release has no Windows x64 client executable")?;
        Ok(Verified {
            head,
            release,
            artifact,
        })
    }

    pub fn digest(&self) -> Result<Key> {
        Ok(sha256(&serde_json::to_vec(self)?))
    }
}

fn metadata(encoded: &str) -> Result<Vec<u8>> {
    ensure!(
        encoded.len() <= signed_update::MAX_METADATA.div_ceil(3) as usize * 4,
        "Update metadata exceeds the size limit"
    );
    let data = STANDARD
        .decode(encoded)
        .context("Invalid update metadata encoding")?;
    ensure!(
        data.len() as u64 <= signed_update::MAX_METADATA,
        "Update metadata exceeds the size limit"
    );
    Ok(data)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub delivery: Id,
    pub sender_node: String,
    pub recipient_node: String,
    pub offer_hash: Key,
    pub package_hash: Key,
}

#[derive(Serialize, Deserialize)]
pub enum Delivery {
    Authorize(Approval),
    Package(Box<Offer>),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Receipt {
    Authorized,
    Ready,
    Stored { delivery: Id, fingerprint: Key },
    Conflict,
    Rejected,
}

pub fn stored(settings: &Settings) -> Receipt {
    Receipt::Stored {
        delivery: settings.delivery,
        fingerprint: sha256(&settings.client_public),
    }
}

pub fn sha256(data: &[u8]) -> Key {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .try_into()
        .unwrap()
}

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("OS randomness unavailable"))?;
    Ok(bytes)
}

pub fn pair(seed: &[u8]) -> Result<Ed25519KeyPair> {
    Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| anyhow!("Invalid device key"))
}

pub fn public(pair: &Ed25519KeyPair) -> Key {
    pair.public_key().as_ref().try_into().unwrap()
}

pub fn verify_proof(
    public: Key,
    settings: &Settings,
    nonce: Key,
    binding: Key,
    signature: &[u8],
) -> Result<()> {
    UnparsedPublicKey::new(&ED25519, public)
        .verify(&proof_message(settings, nonce, binding), signature)
        .map_err(|_| anyhow!("Invalid device key proof"))
}

pub fn proof_message(settings: &Settings, nonce: Key, binding: Key) -> Vec<u8> {
    // The bootstrap checks for this domain in the signed executable before installation.
    let mut message = std::hint::black_box(PROOF_DOMAIN).to_vec();
    for value in [
        &settings.server_node,
        &settings.client_node,
        &settings.endpoint.to_string(),
    ] {
        message.extend_from_slice(&(value.len() as u32).to_be_bytes());
        message.extend_from_slice(value.as_bytes());
    }
    message.extend_from_slice(&settings.delivery);
    message.extend_from_slice(&nonce);
    message.extend_from_slice(&binding);
    if let Some(receiver) = settings.receiver {
        message.extend_from_slice(receiver.to_string().as_bytes());
    }
    message
}

// These frames precede the normal v2 Hello on an authenticated TLS connection.
#[derive(Serialize, Deserialize)]
pub enum Authentication {
    Identify(Id),
    Challenge(Key),
    Proof(String),
    Accepted,
    Denied,
}

pub async fn read_frame<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let size = stream.read_u32().await?;
    ensure!(
        size <= FRAME_LIMIT,
        "Enrollment frame exceeds the size limit"
    );
    let mut data = vec![0; size as usize];
    stream.read_exact(&mut data).await?;
    serde_json::from_slice(&data).map_err(|_| anyhow!("Invalid enrollment frame"))
}

pub async fn write_frame<T: Serialize>(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &T,
) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(
        data.len() <= FRAME_LIMIT as usize,
        "Enrollment frame exceeds the size limit"
    );
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(&data).await?;
    stream.flush().await?;
    Ok(())
}

pub fn retry_delay(attempt: u32) -> Duration {
    let ceiling = (1_u64 << attempt.min(6)).min(60) * 1000;
    let jitter = u16::from_ne_bytes(random().unwrap_or_default()) as u64 % (ceiling / 2);
    Duration::from_millis(ceiling / 2 + jitter)
}

#[derive(Debug)]
pub struct Reprovision(pub &'static str);

impl std::fmt::Display for Reprovision {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}. Contact the administrator to reprovision this client.",
            self.0
        )
    }
}

impl std::error::Error for Reprovision {}
