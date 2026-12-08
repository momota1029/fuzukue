use super::*;
use fuzukue_server_protocol::updater::{self, EXECUTABLE, MAX_OVERLAY_BYTES, OVERLAY_MAGIC};
use std::path::PathBuf;

pub(super) const SOURCE: &str = "crates/toryo-core/src/bin/fuzukue-updater.rs";
pub(super) const LAUNCHER: &str = updater::CARRIER;

pub(super) fn bundle(bin: &Path, directory: &Path) -> Result<PathBuf> {
    let mut launcher = fs::File::open(bin.join(LAUNCHER))?;
    updater::check_x64_pe(&mut launcher).context("invalid Windows enrollment launcher")?;
    launcher.rewind()?;
    let mut updater = fs::File::open(bin.join(EXECUTABLE)).context("open Windows updater")?;
    let size = updater.metadata()?.len();
    ensure!(
        (1..=MAX_OVERLAY_BYTES).contains(&size),
        "invalid Windows updater size"
    );
    updater::check_x64_pe(&mut updater).context("invalid Windows updater")?;
    updater.rewind()?;

    let path = directory.join(LAUNCHER);
    let mut carrier = fs::File::create_new(&path)?;
    io::copy(&mut launcher, &mut carrier)?;
    ensure!(
        io::copy(&mut updater, &mut carrier)? == size,
        "Windows updater size changed"
    );
    carrier.write_all(&size.to_le_bytes())?;
    carrier.write_all(OVERLAY_MAGIC)?;
    Ok(path)
}

pub(super) fn verify(path: &Path) -> Result<()> {
    payload(path).map(|_| ())
}

pub(super) fn payload(path: &Path) -> Result<Vec<u8>> {
    updater::overlay_payload(&mut fs::File::open(path)?)
}
