use std::path::Path;

use anyhow::{ensure, Result};

pub(super) fn maintain(root: &Path, before_build: bool) -> Result<()> {
    let root = root.canonicalize()?;
    let target = root.join("target");
    toryo_core::build_cache::maintain(&target, true)?;
    if before_build {
        let stat = rustix::fs::statvfs(&target)?;
        ensure!(
            stat.f_bavail.saturating_mul(stat.f_frsize) >= 8 << 30,
            "self-update requires 8 GiB free on the Cargo target volume"
        );
    }
    Ok(())
}
