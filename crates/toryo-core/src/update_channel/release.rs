use super::*;
use std::{io, path::PathBuf};

pub(super) const RETAINED_MANIFEST: &str = "release-manifest.json";

pub(super) fn verify_copy(source: &Path, destination: Option<&Path>, artifact: &Artifact) -> Result<()> {
    let metadata = source
        .symlink_metadata()
        .with_context(|| format!("locate artifact {}", source.display()))?;
    if !metadata.is_file() || metadata.len() != artifact.size {
        bail!("unexpected artifact type or size for {}", source.display());
    }
    verify_stream(fs::File::open(source)?, destination, artifact)
        .with_context(|| format!("verify {}", source.display()))
}

fn verify_stream(source: impl Read, destination: Option<&Path>, artifact: &Artifact) -> Result<()> {
    if let Some(destination) = destination {
        fs::create_dir_all(destination.parent().context("missing artifact directory")?)?;
        let mut output = fs::File::create_new(destination)?;
        artifact.copy_verified(source, &mut output)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        output.sync_all()?;
    } else {
        artifact.copy_verified(source, io::sink())?;
    }
    Ok(())
}

pub(super) fn channel_path(feed: &Path, name: &str) -> Result<PathBuf> {
    if !matches!(name, "dogfood" | "stable") {
        bail!("unknown channel {name}");
    }
    Ok(feed.join("channels").join(name).join("manifest.json"))
}

pub(super) fn sync_tree(path: &Path) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        }
    }
    sync_directory(path)
}

pub(super) fn read_channel(feed: &Path, name: &str, public: &[u8]) -> Result<Channel> {
    let path = channel_path(Path::new(""), name)?;
    verify_channel(&read_metadata(feed::open(feed, &path)?)?, name, public)
}

pub(super) fn read_release(feed: &Path, channel: &Channel) -> Result<(Release, PathBuf)> {
    let manifest = ReleaseManifest::read(feed, channel)?;
    Ok((manifest.release, manifest.source))
}

pub(super) struct ReleaseManifest {
    pub release: Release,
    source: PathBuf,
    bytes: Vec<u8>,
}

impl ReleaseManifest {
    pub fn read(feed: &Path, channel: &Channel) -> Result<Self> {
        let source = Path::new("releases").join(&channel.revision);
        let bytes = read_metadata(feed::open(feed, &source.join("manifest.json"))?)?;
        let release = verify_release(&bytes, channel)?;
        Ok(Self {
            release,
            source,
            bytes,
        })
    }

    pub fn install(&self, root: &Path, feed: &Path, platform: Platform) -> Result<()> {
        install_release(root, &self.release, feed, &self.source, platform)?;

        // Retain the exact signed-head-bound manifest before selecting the slot.
        // Older schema 1 binaries continue to read the same state and role files.
        let path = root
            .join("versions")
            .join(&self.release.revision)
            .join(RETAINED_MANIFEST);
        atomic_write(&path, &self.bytes)
    }
}

pub(super) fn client_release(feed: &Path, name: &str, public: &[u8]) -> Result<super::ClientRelease> {
    let path = channel_path(Path::new(""), name)?;
    let envelope = read_metadata(feed::open(feed, &path)?)?;
    let channel = verify_channel(&envelope, name, public)?;
    let root = Path::new("releases").join(&channel.revision);
    let bytes = read_metadata(feed::open(feed, &root.join("manifest.json"))?)?;
    let release = verify_release(&bytes, &channel)?;
    Ok(super::ClientRelease {
        channel,
        release,
        metadata: fuzukue_server_protocol::update::ClientUpdateMetadata {
            channel: String::from_utf8(envelope)?,
            release: String::from_utf8(bytes)?,
        },
        feed: feed.to_owned(),
        root,
    })
}

pub(super) fn install_release(
    root: &Path,
    release: &Release,
    feed: &Path,
    source: &Path,
    platform: Platform,
) -> Result<()> {
    let artifacts: Vec<_> = release
        .files()
        .filter(|a| a.platform == platform)
        .collect();
    if artifacts.is_empty() {
        bail!("release has no artifacts for {}", platform.name());
    }
    let versions = root.join("versions");
    fs::create_dir_all(&versions)?;
    let target = versions.join(&release.revision);
    if target.exists() {
        for artifact in artifacts {
            let destination = target.join(artifact.role.name()).join(&artifact.file);
            if [WINDOWS_LAUNCHER, "fuzukue-launcher.exe", "fuzukue.ico"]
                .contains(&artifact.file.as_str()) && !destination.exists()
            {
                let stage = tempfile::tempdir_in(destination.parent().expect("role directory"))?;
                let verified = stage.path().join(&artifact.file);
                verify_stream(
                    feed::open(feed, &artifact.path(source))?,
                    Some(&verified),
                    artifact,
                )?;
                fs::rename(verified, &destination)?;
                sync_directory(destination.parent().expect("role directory"))?;
            } else {
                verify_copy(&destination, None, artifact)?;
            }
        }
        return Ok(());
    }

    // Keep downloaded bytes on error for inspection. A retry uses a fresh stage.
    let inbox = root.join("inbox");
    fs::create_dir_all(&inbox)?;
    let stage = tempfile::tempdir_in(&inbox)?.keep();
    for artifact in artifacts {
        let destination = stage.join(artifact.role.name()).join(&artifact.file);
        verify_stream(
            feed::open(feed, &artifact.path(source))?,
            Some(&destination),
            artifact,
        )?;
    }
    sync_tree(&stage)?;
    fs::rename(&stage, &target)?;
    sync_directory(&versions)?;
    sync_directory(&inbox)
}
