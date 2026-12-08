use super::*;
use crate::update_channel::handoff::store::{check_directory, check_file, check_installation_root};
use fuzukue_server_protocol::updater::{verified_payload, CARRIER};
use std::io::ErrorKind;

/// Verify and extract the updater from the selected previous Windows slot.
/// A schema 1 installer may have installed the carrier without retaining the
/// manifest. In that case the exact manifest can be recovered from the caller's
/// configured feed using the digest in the accepted previous slot.
pub fn previous_updater(root: &Path, feed: Option<&Path>) -> Result<Vec<u8>> {
    check_installation_root(root)?;
    check_file(&state_path(root))?;
    let lock = root.join("installation.lock");
    match fs::symlink_metadata(&lock) {
        Ok(_) => check_file(&lock)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("inspect installation lock"),
    }
    let _lease = shared(root)?;
    previous_updater_locked(root, feed)
}

pub(super) fn previous_updater_locked(root: &Path, feed: Option<&Path>) -> Result<Vec<u8>> {
    let state = load(root)?;
    ensure!(
        state.transaction.is_none(),
        "the schema 1 installation is switching slots"
    );
    let version = &state
        .previous
        .context("installation has no previous slot")?[&Role::Server];

    let platform = WINDOWS_X64;
    let directory = installed(root, Role::Server, version);
    check_directory(&directory)?;
    let release_dir = directory
        .parent()
        .context("server slot has no release directory")?;
    let manifest = release_dir.join(release::RETAINED_MANIFEST);
    let bytes = match fs::symlink_metadata(&manifest) {
        Ok(_) => {
            check_file(&manifest)?;
            read_bytes(&manifest)?
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let feed_root = feed.context("previous slot has no retained release manifest")?;
            let relative = Path::new("releases")
                .join(&version.revision)
                .join("manifest.json");
            read_metadata(feed::open(feed_root, &relative)?)?
        }
        Err(error) => return Err(error).context("inspect previous slot manifest"),
    };
    let release = verify_release_identity(&bytes, &version.revision, &version.digest)?;
    ensure!(
        release.protocol == version.protocol,
        "previous slot protocol disagrees with manifest"
    );
    let artifact = release
        .windows_enrollment
        .iter()
        .find(|artifact| artifact.platform == platform && artifact.file == CARRIER)
        .context("previous release supplies no Windows updater carrier")?;
    let carrier = directory.join(&artifact.file);
    check_file(&carrier)?;
    verified_payload(&mut File::open(carrier)?, artifact)
}
