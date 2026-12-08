//! Verify enrollment and bootstrap the Linux installation with the signed binary.

use super::{
    runtime::{check_wsl_identity, new_id, WSL_IDENTITY},
    wsl, WslIdentity,
};
use crate::update_channel::{
    atomic_write,
    handoff::{
        probe,
        store::{check_directory, check_file},
    },
    install, read_bytes, read_json, release, status, write_json, HandoffInstallation,
};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::signed_update::{hash, Role, LINUX_X64};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

/// Print this exact fingerprint and the selected channel for a manual
/// comparison with a previously trusted copy.
pub fn enrollment_fingerprint(public: &Path, channel: &str) -> Result<String> {
    release::channel_path(Path::new(""), channel)?;
    let key = read_bytes(public)?;
    ensure!(key.len() == 32, "expected a raw Ed25519 public key");
    Ok(hash(&key))
}

/// Install the verified Windows release and bootstrap the same release in WSL.
/// A fresh pair remains on legacy activation until a verified previous
/// recovery slot is available and native opt-in is explicitly granted.
pub fn initialize_native(
    root: &Path,
    feed: &Path,
    public: &Path,
    channel: &str,
    confirmed_fingerprint: &str,
    distribution: &str,
    linux_root: &str,
) -> Result<()> {
    ensure!(
        confirmed_fingerprint == enrollment_fingerprint(public, channel)?,
        "public key fingerprint differs from the confirmed fingerprint"
    );
    check_directory(
        root.parent()
            .context("installation needs an owned parent directory")?,
    )?;
    let mut identity = WslIdentity {
        distribution: distribution.to_owned(),
        uid: 0,
        root: linux_root.to_owned(),
    };
    check_wsl_identity(&identity)?;
    let prefix = wsl::system_wsl(&identity)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    identity.uid = prefix
        .output(&["/usr/bin/id", "-u"], deadline)?
        .trim()
        .parse()?;
    ensure!(
        identity.uid != 0,
        "WSL installation must belong to a regular user"
    );
    let prefix = wsl::system_wsl(&identity)?;
    let architecture = prefix.output(&["/usr/bin/uname", "-m"], deadline)?;
    ensure!(
        architecture.trim() == "x86_64",
        "WSL installation requires Linux x64"
    );
    prefix.output(&["/usr/bin/test", "!", "-e", linux_root], deadline)?;
    fs::create_dir(root).context("fresh Windows installation requires a new directory")?;
    super::super::store::check_installation_root(root)?;
    let work = tempfile::Builder::new()
        .prefix("native-enroll-")
        .tempdir_in(root)?;
    let key = read_bytes(public)?;
    ensure!(
        hash(&key) == confirmed_fingerprint,
        "public key changed during enrollment"
    );
    let pinned = work.path().join("fingerprint-verified-public-key");
    atomic_write(&pinned, &key)?;
    let head = release::read_channel(feed, channel, &key)?;
    let manifest = release::ReleaseManifest::read(feed, &head)?;
    let artifact = manifest
        .release
        .artifacts
        .iter()
        .find(|file| file.platform == LINUX_X64 && file.role == Role::Toryo && file.file == "toryo")
        .context("signed release is missing Linux x64 Toryo")?;
    manifest.install(work.path(), feed, LINUX_X64)?;
    let toryo = work
        .path()
        .join("versions")
        .join(&head.revision)
        .join("toryo/toryo");
    let path = |path: &Path| prefix.linux_path(path, deadline);
    let linux_source = path(&toryo)?;
    let linux_key = path(&pinned)?;
    let linux_feed = prefix.feed_path(feed, deadline)?;
    prefix.output(
        &["/usr/bin/mkdir", "-m", "0700", "--", linux_root],
        deadline,
    )?;
    let bootstrap = format!("{linux_root}/.bootstrap-toryo");
    let bootstrap_key = format!("{linux_root}/.bootstrap-public-key");
    prefix.output(
        &[
            "/usr/bin/install",
            "-m",
            "0700",
            "--",
            &linux_source,
            &bootstrap,
        ],
        deadline,
    )?;
    prefix.output(
        &[
            "/usr/bin/install",
            "-m",
            "0600",
            "--",
            &linux_key,
            &bootstrap_key,
        ],
        deadline,
    )?;
    wsl::verify_program(
        &prefix,
        &bootstrap,
        &artifact.sha256,
        identity.uid,
        deadline,
    )?;
    let check = prefix.output(&["/usr/bin/sha256sum", "--", &bootstrap_key], deadline)?;
    ensure!(
        check.split_ascii_whitespace().next() == Some(confirmed_fingerprint),
        "WSL public key changed during copy"
    );
    let linux_init = prefix.output(
        &[
            &bootstrap,
            "update",
            "init",
            linux_root,
            &linux_feed,
            &bootstrap_key,
            channel,
        ],
        deadline,
    );
    let cleanup = prefix.output(&["/usr/bin/rm", "--", &bootstrap, &bootstrap_key], deadline);
    linux_init?;
    cleanup?;
    install::init(root, feed, &pinned, channel)?;
    let windows = status(root)?;
    ensure!(
        windows.sequence == head.sequence
            && windows
                .components
                .iter()
                .all(|role| role.current == head.revision),
        "signed release changed during enrollment"
    );
    let toryo = format!("{linux_root}/versions/{}/toryo/toryo", head.revision);
    wsl::verify_program(&prefix, &toryo, &artifact.sha256, identity.uid, deadline)?;
    let linux: fuzukue_server_protocol::update::Status =
        serde_json::from_str(&prefix.output(&[&toryo, "update", "status", linux_root], deadline)?)?;
    ensure!(
        linux.channel == windows.channel
            && linux.sequence == windows.sequence
            && linux.components == windows.components,
        "Windows and WSL were enrolled with different release selections"
    );
    migrate_native(root, distribution, linux_root)?;
    let user = prefix.output(&["/usr/bin/id", "-un"], deadline)?;
    write_config(root, &identity, user.trim())
}

/// Bind an existing Windows and WSL Release B pair to a shared installation
/// identity. This leaves the schema 1 pointers and existing profile intact.
pub fn migrate_native(root: &Path, distribution: &str, linux_root: &str) -> Result<()> {
    let installation = HandoffInstallation::lock(root)?;
    ensure!(
        !probe::native_orchestration_enabled(root)?,
        "installation is already opted in"
    );
    let current = installation.migration_cohort()?;
    let version = &current[&Role::Toryo];
    let mut identity = WslIdentity {
        distribution: distribution.to_owned(),
        uid: 0,
        root: linux_root.to_owned(),
    };
    check_wsl_identity(&identity)?;
    let prefix = wsl::system_wsl(&identity)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    identity.uid = prefix
        .output(&["/usr/bin/id", "-u"], deadline)?
        .trim()
        .parse()?;
    ensure!(
        identity.uid != 0,
        "WSL installation must belong to a regular user"
    );
    let prefix = wsl::system_wsl(&identity)?;
    let enrolled = root.join(WSL_IDENTITY);
    if enrolled.exists() {
        check_file(&enrolled)?;
        ensure!(
            read_json::<WslIdentity>(&enrolled)? == identity,
            "cannot change the enrolled WSL identity"
        );
    } else {
        write_json(&enrolled, &identity)?;
    }
    let installation_id = root.join(probe::INSTALL_ID);
    let id = if installation_id.exists() {
        probe::install_id(root)?
    } else {
        let id = new_id()?;
        atomic_write(&installation_id, id.as_bytes())?;
        id
    };
    let toryo = format!("{linux_root}/versions/{}/toryo/toryo", version.revision);
    let expected = installation.wsl_toryo_digest(version, "toryo")?;
    wsl::verify_program(&prefix, &toryo, &expected, identity.uid, deadline)?;
    let public = root.join("trusted-public-key");
    check_file(&public)?;
    let fingerprint = hash(&read_bytes(&public)?);
    prefix.output(
        &[
            &toryo,
            "update",
            "handoff-enroll",
            linux_root,
            &id,
            &fingerprint,
            &version.digest,
        ],
        deadline,
    )?;
    Ok(())
}

fn write_config(root: &Path, identity: &WslIdentity, user: &str) -> Result<()> {
    let config = root.join("server/config.toml");
    ensure!(!config.exists(), "server profile was already provisioned");
    let distro = serde_json::to_string(&identity.distribution)?;
    let user = serde_json::to_string(user)?;
    let management = root.join("native-worker");
    let management = serde_json::to_string(
        management
            .to_str()
            .context("installation path is not Unicode")?,
    )?;
    let text = format!(
        "port = 0\nlisten_address = '127.0.0.1'\ndefault_workspace = 'fuzukue-wsl'\n\n\
         [models]\nfront = 'sonnet'\n\n\
         [[toryo]]\nhost = 'fuzukue-windows'\nmanagement_directory = {management}\n\
         owner_key_file = 'native-owner-key'\nproject_model = 'sonnet'\n\n\
         [[toryo]]\nhost = 'fuzukue-wsl'\ndistro = {distro}\nuser = {user}\n\
         socket = '/native-worker'\nbridge = '/native-worker'\n\
         owner_key_file = 'native-owner-key'\nproject_model = 'sonnet'\n"
    );
    atomic_write(&config, text.as_bytes())
}
