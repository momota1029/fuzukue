use std::{fs, io::Write, path::Path};

use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{
    enrollment::{Offer, PROOF_DOMAIN},
    signed_update::Artifact,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub fn package_digest(offer: &Offer) -> Result<Sha256> {
    let header = serde_json::to_vec(offer)?;
    let mut digest = Sha256::new();
    digest.update(b"fuzukue-bootstrap-v1\0");
    digest.update((header.len() as u64).to_be_bytes());
    digest.update(header);
    Ok(digest)
}

pub fn finish_package(mut digest: Sha256, seed: &[u8]) -> [u8; 32] {
    digest.update(seed);
    digest.finalize().into()
}

pub async fn copy_executable(
    input: &mut (impl AsyncRead + Unpin),
    output: &mut (impl AsyncWrite + Unpin),
    artifact: &Artifact,
    package: &mut Sha256,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut remaining = artifact.size;
    let overlap = PROOF_DOMAIN.len() - 1;
    let mut buffer = vec![0; 64 * 1024 + overlap];
    let mut prefix = 0;
    let mut supports_enrollment = false;
    while remaining > 0 {
        let count = remaining.min(64 * 1024) as usize;
        let end = prefix + count;
        input
            .read_exact(&mut buffer[prefix..end])
            .await
            .context("Incomplete client executable")?;
        let bytes = &buffer[prefix..end];
        hash.update(bytes);
        package.update(bytes);
        output.write_all(bytes).await?;
        remaining -= count as u64;
        if !supports_enrollment {
            supports_enrollment = buffer[..end]
                .windows(PROOF_DOMAIN.len())
                .any(|part| part == PROOF_DOMAIN);
            prefix = overlap.min(end);
            buffer.copy_within(end - prefix..end, 0);
        }
    }
    // Earlier signed clients would launch without a way to authenticate to the v2 listener.
    ensure!(
        supports_enrollment,
        "The signed client release predates remote enrollment support"
    );
    ensure!(
        format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&artifact.sha256),
        "Client executable SHA-256 mismatch"
    );
    output.flush().await?;
    Ok(())
}

pub fn write_file(path: &Path, content: &[u8]) -> Result<()> {
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(content)?;
    file.sync_all()?;
    Ok(())
}
