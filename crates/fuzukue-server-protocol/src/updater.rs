//! Server-to-updater handoff for the Windows EXE migration.
//!
//! The updater must independently authenticate and validate the journal and
//! all referenced artifacts before using this protocol to switch versions.

use crate::signed_update::{Artifact, Role, WINDOWS_X64};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Seek, SeekFrom};

/// The signed schema 1 carrier filename in the Windows server directory.
pub const CARRIER: &str = "fuzukue-launcher.exe";
/// The extracted updater filename in the Windows server directory.
pub const EXECUTABLE: &str = "fuzukue-updater.exe";
/// Trailer after the little-endian payload length.
pub const OVERLAY_MAGIC: &[u8; 16] = b"FUZUKUE-UPDATER1";
/// The maximum updater PE size accepted by release tooling and installed servers.
pub const MAX_OVERLAY_BYTES: u64 = 16 * 1024 * 1024;

/// Check the PE signature and machine type at the DOS header's declared offset.
pub fn check_x64_pe(input: &mut (impl Read + Seek)) -> Result<()> {
    let mut header = [0; 64];
    input.read_exact(&mut header)?;
    ensure!(&header[..2] == b"MZ", "missing DOS header");
    let offset = u32::from_le_bytes(header[60..64].try_into()?) as u64;
    ensure!(offset >= header.len() as u64, "invalid PE header offset");
    input.seek(SeekFrom::Start(offset))?;
    let mut signature = [0; 6];
    input.read_exact(&mut signature)?;
    ensure!(&signature == b"PE\0\0\x64\x86", "expected an x64 PE");
    Ok(())
}

/// Inspect a schema 1 carrier. Call `verified_payload` before installing or running it.
pub fn overlay_payload(carrier: &mut (impl Read + Seek)) -> Result<Vec<u8>> {
    carrier.rewind()?;
    check_x64_pe(carrier).context("invalid Windows enrollment launcher")?;
    let header_end = carrier.stream_position()?;
    let len = carrier.seek(SeekFrom::End(0))?;
    let footer = len
        .checked_sub(8 + OVERLAY_MAGIC.len() as u64)
        .context("missing Windows updater footer")?;
    carrier.seek(SeekFrom::Start(footer))?;
    let mut size = [0; 8];
    let mut magic = [0; OVERLAY_MAGIC.len()];
    carrier.read_exact(&mut size)?;
    carrier.read_exact(&mut magic)?;
    ensure!(&magic == OVERLAY_MAGIC, "missing Windows updater footer");
    let size = u64::from_le_bytes(size);
    ensure!(
        (1..=MAX_OVERLAY_BYTES).contains(&size),
        "invalid updater size"
    );
    let start = footer
        .checked_sub(size)
        .context("truncated Windows updater")?;
    ensure!(
        start >= header_end,
        "Windows updater overlaps the launcher header"
    );
    carrier.seek(SeekFrom::Start(start))?;
    let mut payload = vec![0; size as usize];
    carrier.read_exact(&mut payload)?;
    check_x64_pe(&mut io::Cursor::new(&payload)).context("invalid Windows updater")?;
    Ok(payload)
}

/// Return the updater bound to an artifact from an independently verified manifest.
///
/// Verify the complete carrier before interpreting the overlay. The caller must supply
/// an immutable carrier opened under the installation's validated version directory.
pub fn verified_payload(carrier: &mut (impl Read + Seek), artifact: &Artifact) -> Result<Vec<u8>> {
    ensure!(
        artifact.platform == WINDOWS_X64
            && artifact.role == Role::Server
            && artifact.file == CARRIER,
        "unexpected artifact for the Windows updater carrier"
    );
    carrier.rewind()?;
    artifact.copy_verified(&mut *carrier, &mut io::sink())?;
    overlay_payload(carrier)
}

/// Version of the handoff format.
pub const HANDOFF_VERSION: u32 = 1;

/// Maximum UTF-8 byte length of a handoff request or result.
pub const MAX_HANDOFF_BYTES: usize = 1024;

/// A request to resume the durable transaction identified by the journal.
///
/// The updater obtains paths, process identities, and artifact claims from
/// the validated journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub version: u32,
    pub transaction_id: String,
    pub restart_nonce: String,
}

impl Handoff {
    /// Read a single bounded request up to EOF from an inherited pipe.
    pub fn read(input: impl Read) -> Result<Self> {
        let mut frame = Vec::new();
        input
            .take((MAX_HANDOFF_BYTES + 1) as u64)
            .read_to_end(&mut frame)?;
        ensure!(
            frame.len() <= MAX_HANDOFF_BYTES,
            "oversized handoff request"
        );
        let request: Self = serde_json::from_slice(&frame).context("invalid handoff request")?;
        ensure!(request.is_valid(), "invalid handoff identifiers or version");
        Ok(request)
    }

    /// Validate the version and identifier syntax before authenticating the
    /// caller and comparing the request to the durable journal.
    pub fn is_valid(&self) -> bool {
        self.version == HANDOFF_VERSION
            && valid_identifier(&self.transaction_id)
            && valid_identifier(&self.restart_nonce)
    }
}

fn valid_identifier(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Receipt of a v1 request. The caller still needs the durable outcome.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Acknowledgement {
    version: u32,
    transaction_id: String,
}

impl Acknowledgement {
    /// Send a transaction-bound receipt after authenticating the caller.
    pub fn send(request: &Handoff, mut output: impl io::Write) -> Result<()> {
        ensure!(request.is_valid(), "invalid handoff acknowledgement");
        serde_json::to_writer(
            &mut output,
            &Self {
                version: request.version,
                transaction_id: request.transaction_id.clone(),
            },
        )?;
        output.write_all(b"\n")?;
        output.flush()?;
        Ok(())
    }

    /// Check a bounded receipt against the request sent on the input pipe.
    pub fn check(request: &Handoff, input: impl Read) -> Result<()> {
        use std::io::{BufRead, BufReader};

        let mut line = Vec::new();
        BufReader::new(input.take((MAX_HANDOFF_BYTES + 1) as u64)).read_until(b'\n', &mut line)?;
        ensure!(
            !line.is_empty() && line.len() <= MAX_HANDOFF_BYTES,
            "updater did not return a bounded recover acknowledgement"
        );
        let receipt: Self =
            serde_json::from_slice(&line).context("invalid updater acknowledgement")?;
        ensure!(
            receipt.version == request.version && receipt.transaction_id == request.transaction_id,
            "updater acknowledged a different handoff"
        );
        Ok(())
    }
}

/// Result of a handoff after durable completion or recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffResult {
    pub version: u32,
    pub transaction_id: String,
    pub restart_nonce: String,
    pub outcome: Outcome,
}

impl HandoffResult {
    /// Check that this result refers to the validated request. The receiver
    /// must also reconcile the durable transaction and readiness evidence.
    pub fn matches(&self, request: &Handoff) -> bool {
        request.is_valid()
            && self.version == request.version
            && self.transaction_id == request.transaction_id
            && self.restart_nonce == request.restart_nonce
    }
}

/// Final result of switching versions while the server was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Committed,
    RolledBack,
    RecoveryRequired,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_request_and_acknowledgement_use_the_same_transaction() -> Result<()> {
        let request = Handoff {
            version: HANDOFF_VERSION,
            transaction_id: "a".repeat(32),
            restart_nonce: "b".repeat(32),
        };
        let frame = serde_json::to_vec(&request)?;
        assert_eq!(Handoff::read(frame.as_slice())?, request);
        let mut concatenated = frame.clone();
        concatenated.extend(&frame);
        assert!(Handoff::read(concatenated.as_slice()).is_err());
        let mut oversized = frame;
        oversized.resize(MAX_HANDOFF_BYTES + 1, b' ');
        assert!(Handoff::read(oversized.as_slice()).is_err());

        let mut receipt = Vec::new();
        Acknowledgement::send(&request, &mut receipt)?;
        Acknowledgement::check(&request, receipt.as_slice())?;
        let other = Handoff {
            transaction_id: "c".repeat(32),
            ..request.clone()
        };
        assert!(Acknowledgement::check(&other, receipt.as_slice()).is_err());
        receipt.pop();
        receipt.resize(MAX_HANDOFF_BYTES + 1, b' ');
        assert!(Acknowledgement::check(&request, receipt.as_slice()).is_err());
        assert!(Acknowledgement::check(&request, &b"1\n"[..]).is_err());
        Ok(())
    }

    fn pe() -> Vec<u8> {
        let mut bytes = vec![0; 80];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64_u32.to_le_bytes());
        bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        bytes
    }

    fn carrier(payload: &[u8]) -> Vec<u8> {
        let mut carrier = pe();
        carrier.extend(payload);
        carrier.extend((payload.len() as u64).to_le_bytes());
        carrier.extend(OVERLAY_MAGIC);
        carrier
    }

    #[test]
    fn verify_the_signed_carrier_before_extracting_its_overlay() {
        let payload = pe();
        let mut bytes = carrier(&payload);
        let artifact = Artifact {
            platform: WINDOWS_X64,
            role: Role::Server,
            file: CARRIER.into(),
            size: bytes.len() as u64,
            sha256: crate::signed_update::hash(&bytes),
        };
        assert_eq!(
            verified_payload(&mut io::Cursor::new(&bytes), &artifact).unwrap(),
            payload
        );

        bytes[80 + 75] ^= 1;
        assert!(overlay_payload(&mut io::Cursor::new(&bytes)).is_ok());
        assert!(verified_payload(&mut io::Cursor::new(&bytes), &artifact).is_err());
    }

    #[test]
    fn reject_malformed_or_wrong_architecture_overlays() {
        let mut wrong_machine = pe();
        wrong_machine[68..70].copy_from_slice(&0x014c_u16.to_le_bytes());
        assert!(overlay_payload(&mut io::Cursor::new(carrier(&wrong_machine))).is_err());

        let mut overlapping = carrier(&pe());
        let footer = overlapping.len() - 24;
        overlapping[footer..footer + 8].copy_from_slice(&120_u64.to_le_bytes());
        assert!(overlay_payload(&mut io::Cursor::new(overlapping)).is_err());
        assert!(overlay_payload(&mut io::Cursor::new(pe())).is_err());
    }

    #[test]
    fn handoff_wire_shape_and_unknown_fields() {
        let input = r#"{"version":1,"transaction_id":"0123456789abcdef0123456789abcdef","restart_nonce":"fedcba9876543210fedcba9876543210"}"#;
        let request: Handoff = serde_json::from_str(input).unwrap();
        assert_eq!(serde_json::to_string(&request).unwrap(), input);
        assert!(request.is_valid());

        let mut unsupported = request.clone();
        unsupported.version = 2;
        assert!(!unsupported.is_valid());
        unsupported.version = HANDOFF_VERSION;
        unsupported.restart_nonce.make_ascii_uppercase();
        assert!(!unsupported.is_valid());
        assert!(serde_json::from_str::<Handoff>(
            r#"{"version":1,"transaction_id":"transaction","restart_nonce":"nonce","path":"x"}"#
        )
        .is_err());

        let mut result = HandoffResult {
            version: HANDOFF_VERSION,
            transaction_id: request.transaction_id.clone(),
            restart_nonce: request.restart_nonce.clone(),
            outcome: Outcome::RecoveryRequired,
        };
        assert_eq!(
            serde_json::from_str::<HandoffResult>(&serde_json::to_string(&result).unwrap())
                .unwrap(),
            result
        );
        assert!(result.matches(&request));
        result.restart_nonce = result.transaction_id.clone();
        assert!(!result.matches(&request));
    }
}
