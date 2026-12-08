use super::*;
use std::path::PathBuf;

pub(super) const SOURCE: &str = "crates/toryo-core/src/bin/fuzukue-updater.rs";
pub(super) const LAUNCHER: &str = "fuzukue-launcher.exe";
const UPDATER: &str = "fuzukue-updater.exe";
const MAGIC: &[u8; 16] = b"FUZUKUE-UPDATER1";
const FOOTER_SIZE: u64 = 8 + MAGIC.len() as u64;
const MAX_UPDATER: u64 = 16 * 1024 * 1024;

pub(super) fn bundle(bin: &Path, directory: &Path) -> Result<PathBuf> {
    let mut launcher = fs::File::open(bin.join(LAUNCHER))?;
    check_binary(&mut launcher, WINDOWS_X64).context("invalid Windows enrollment launcher")?;
    launcher.rewind()?;
    let mut updater = fs::File::open(bin.join(UPDATER)).context("open Windows updater")?;
    let size = updater.metadata()?.len();
    ensure!(
        (1..=MAX_UPDATER).contains(&size),
        "invalid Windows updater size"
    );
    check_binary(&mut updater, WINDOWS_X64).context("invalid Windows updater")?;
    updater.rewind()?;

    let path = directory.join(LAUNCHER);
    let mut carrier = fs::File::create_new(&path)?;
    io::copy(&mut launcher, &mut carrier)?;
    ensure!(
        io::copy(&mut updater, &mut carrier)? == size,
        "Windows updater size changed"
    );
    carrier.write_all(&size.to_le_bytes())?;
    carrier.write_all(MAGIC)?;
    Ok(path)
}

pub(super) fn verify(path: &Path) -> Result<()> {
    payload(path).map(|_| ())
}

pub(super) fn payload(path: &Path) -> Result<Vec<u8>> {
    let mut carrier = fs::File::open(path)?;
    check_binary(&mut carrier, WINDOWS_X64).context("invalid Windows enrollment launcher")?;
    let header_end = carrier.stream_position()?;
    let len = carrier.metadata()?.len();
    let footer = len
        .checked_sub(FOOTER_SIZE)
        .context("missing Windows updater footer")?;
    carrier.seek(SeekFrom::Start(footer))?;
    let mut size = [0; 8];
    let mut magic = [0; MAGIC.len()];
    carrier.read_exact(&mut size)?;
    carrier.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "missing Windows updater footer");
    let size = u64::from_le_bytes(size);
    ensure!(
        (1..=MAX_UPDATER).contains(&size),
        "invalid Windows updater size"
    );
    let start = footer
        .checked_sub(size)
        .context("truncated Windows updater")?;
    ensure!(
        start >= header_end,
        "Windows updater overlaps the launcher header"
    );
    carrier.seek(SeekFrom::Start(start))?;
    let mut updater = vec![0; size as usize];
    carrier.read_exact(&mut updater)?;
    check_binary(&mut io::Cursor::new(&updater), WINDOWS_X64).context("invalid Windows updater")?;
    Ok(updater)
}
