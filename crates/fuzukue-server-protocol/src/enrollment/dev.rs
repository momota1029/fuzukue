//! One Windows Dev image, on a fresh, pinned and device-authenticated stream.
//! This is deliberately outside the application Request/Response protocol.
//! No source, destination, role, platform or command is supplied by the peer.
use super::*;
use sha2::{Digest, Sha256};
use std::{fs, io::Read};

pub const CLIENT: &str = "fuzukue-dev-client.exe";
pub const HELPER: &str = "dev-restart.exe";
pub const PREFIX: &[u8] = b"\0fuzukue-dev-client/windows-x64/1\n";
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Current {
    pub commit: String,
    pub sha256: String,
    pub size: u64,
    pub promotion: u64,
    pub rollback: bool,
}

impl Current {
    pub fn validate(&self) -> Result<()> {
        signed_update::revision(&self.commit)?;
        ensure!(
            self.promotion > 0
                && (1..=MAX_BYTES).contains(&self.size)
                && self.sha256.len() == 64
                && self
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "Invalid promoted Windows Dev client"
        );
        Ok(())
    }

    pub fn verify(&self, path: &Path) -> Result<()> {
        self.validate()?;
        ensure!(
            fs::symlink_metadata(path)?.len() == self.size && digest(path)? == self.sha256,
            "Windows Dev client integrity check failed"
        );
        Ok(())
    }
}

pub fn digest(path: &Path) -> Result<String> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.file_type().is_file() && (1..=MAX_BYTES).contains(&metadata.len()),
        "Expected a regular Dev executable"
    );
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?.take(MAX_BYTES + 1), &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

// TLS 1.3 authenticates this metadata and the entire transfer together.
// A disk record, invitation or previously observed offer is never authority
// to switch. Fetch requires an exact match, including the promotion.
pub async fn request(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    fetch: Option<&Current>,
) -> Result<Current> {
    stream.write_all(PREFIX).await?;
    write_frame(stream, &fetch).await?;
    let current: Current = read_frame(stream).await?;
    current.validate()?;
    ensure!(
        fetch.is_none_or(|expected| expected == &current),
        "Stale Dev client"
    );
    Ok(current)
}

pub mod control;

fn read_probe(path: &Path) -> Option<String> {
    let probe = fs::read_to_string(path).ok()?;
    let nonce = probe.strip_prefix("hold:").or_else(|| probe.strip_prefix("poll:"))?;
    (nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit())).then_some(probe)
}

/// Diagnostic only. A job ID can never stand in for a clear vote.
pub fn report_waiting(path: &Path, job: &str) {
    if let Some(probe) = read_probe(path) {
        let _ = fs::write(path.with_extension("busy"), format!("{probe}\n{job}"));
    }
}

/// Per-run WSL worker probe. The caller holds its admission lock throughout
/// the final, short reservation. A lost supervisor cannot strand the worker.
pub fn report_idle(path: &Path) {
    use std::{thread, time::Instant};
    let start = Instant::now();
    let Some(probe) = read_probe(path) else {
        return;
    };
    let clear = path.with_extension("clear");
    if fs::write(&clear, &probe).is_err() || !probe.starts_with("hold:") {
        return;
    }
    while start.elapsed() < Duration::from_secs(2)
        && fs::read_to_string(path).ok().as_ref() == Some(&probe)
    {
        thread::sleep(Duration::from_millis(25));
    }
    let _ = fs::remove_file(clear);
}
