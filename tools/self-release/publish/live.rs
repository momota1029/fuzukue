use super::*;
use crate::update_channel::feed;
use ring::signature::{UnparsedPublicKey, ED25519};
use std::path::PathBuf;

const SEAL_CONTEXT: &[u8] = b"fuzukue-verified-publication-v1\0";

pub(in super::super) struct LivePublication<'a> {
    pub repository: &'a Path,
    pub feeds: [&'a Path; 2],
    pub state: &'a Path,
    pub name: &'a str,
    pub commit: &'a str,
    pub private: &'a Path,
    pub public: &'a [u8],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Seal {
    channel: String,
    signature: String,
}

impl Seal {
    fn create(channel: Vec<u8>, key: &Ed25519KeyPair) -> Result<Self> {
        let signature = key.sign(&[SEAL_CONTEXT, &channel].concat());
        Ok(Self {
            channel: String::from_utf8(channel)?,
            signature: STANDARD.encode(signature.as_ref()),
        })
    }

    fn verify(&self, name: &str, public: &[u8]) -> Result<Channel> {
        let envelope = self.channel.as_bytes();
        UnparsedPublicKey::new(&ED25519, public)
            .verify(
                &[SEAL_CONTEXT, envelope].concat(),
                &STANDARD.decode(&self.signature)?,
            )
            .map_err(|_| anyhow::anyhow!("invalid verified publication seal"))?;
        verify_channel(envelope, name, public)
    }
}

impl LivePublication<'_> {
    pub(in super::super) fn run(
        &self,
        build: impl FnOnce() -> Result<super::super::job::Candidates>,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<u64> {
        self.run_with(build, authorize, commit_write)
    }

    fn run_with(
        &self,
        build: impl FnOnce() -> Result<super::super::job::Candidates>,
        authorize: impl FnOnce() -> Result<()>,
        mut replace: impl FnMut(tempfile::NamedTempFile, &Path) -> Result<()>,
    ) -> Result<u64> {
        revision(self.commit)?;
        let key = parse_private(&read_bytes(self.private)?)?;
        ensure!(
            key.public_key().as_ref() == self.public,
            "the signing key does not match the enrolled trusted public key"
        );
        let records = self.state.join("verified-publications");
        fs::create_dir_all(&records)?;
        let record = records.join(self.commit);
        let candidates = if record.try_exists()? {
            None
        } else {
            Some(build()?)
        };

        let mut roots = [self.feeds[0].canonicalize()?, self.feeds[1].canonicalize()?];
        roots.sort();
        ensure!(
            roots[0] != roots[1],
            "update feeds must use distinct directories"
        );
        let _locks = roots
            .iter()
            .map(|root| super::super::install::exclusive(root))
            .collect::<Result<Vec<_>>>()?;
        let current = current_head(&roots, self.name, self.public)?;
        let sequence = match &current {
            Some(head) if head.revision == self.commit => head.sequence,
            Some(head) => head
                .sequence
                .checked_add(1)
                .context("channel sequence exhausted")?,
            None => 1,
        };

        // Save the signed candidate and verified bytes before touching either feed.
        // A retry can finish an interrupted publication with the very same release.
        let seal = if let Some(candidates) = candidates {
            let (stages, [linux, windows]) = candidates.into_verified();
            let [linux_path, windows_path] =
                stages.each_ref().map(|stage| stage.path().join("package"));
            let release = combine_release(self.repository, self.commit, linux, windows)?;
            self.verify_support(&release)?;
            let carrier = updater_carrier(self.repository, &release)?;
            let bytes = serde_json::to_vec(&release)?;
            let envelope = sign_channel(self.name, self.commit, sequence, &bytes, &key)?;
            let seal = Seal::create(envelope, &key)?;
            let channel = seal.verify(self.name, self.public)?;
            let staged = tempfile::tempdir_in(&records)?;
            stage_release(
                staged.path(),
                &linux_path,
                &windows_path,
                &release,
                &bytes,
                carrier.as_deref(),
            )?;
            verify_at(staged.path(), &channel)?;
            write_json(&staged.path().join("seal.json"), &seal)?;
            sync_tree(staged.path())?;
            fs::rename(staged.path(), &record)?;
            sync_directory(&records)?;
            seal
        } else {
            read_json(&record.join("seal.json"))?
        };
        let channel = seal.verify(self.name, self.public)?;
        ensure!(
            channel.revision == self.commit && channel.sequence == sequence,
            "the verified publication is for a different revision or sequence"
        );
        if let Some(head) = current.filter(|head| head.sequence == sequence) {
            ensure!(
                same_head(&head, &channel),
                "the signed revision has changed contents"
            );
        }

        // After completion the immutable first feed holds a copy of the sealed
        // release, so only the small seal needs to be kept in build management.
        let source = if record.join("releases").try_exists()? {
            &record
        } else {
            &roots[0]
        };
        let (release, relative, bytes) = verify_at(source, &channel)?;
        self.verify_support(&release)?;
        let carrier = updater_carrier(self.repository, &release)?;
        let mut heads = Vec::new();
        for root in &roots {
            let package = source.join(&relative);
            stage_release(
                root,
                &package,
                &package,
                &release,
                &bytes,
                carrier.as_deref(),
            )?;
            verify_at(root, &channel)?;
            let path = fixed_channel_path(root, self.name)?;
            let staged = stage_write(&path, seal.channel.as_bytes())?;
            let checked = verify_channel(&read_bytes(staged.path())?, self.name, self.public)?;
            ensure!(
                same_head(&checked, &channel),
                "staged channel does not match the intended release"
            );
            heads.push((staged, path));
        }

        authorize()?;
        for (staged, path) in heads {
            replace(staged, &path)?;
        }
        for root in &roots {
            let head = read_channel(root, self.name, self.public)?;
            ensure!(
                same_head(&head, &channel),
                "published channel does not match the intended release"
            );
            verify_at(root, &head)?;
        }
        let payload = record.join("releases");
        if payload.try_exists()? {
            let retired = tempfile::tempdir_in(&records)?;
            fs::rename(payload, retired.path().join("releases"))?;
            sync_directory(&record)?;
        }
        println!(
            "Verified {} sequence {}: manifest SHA-256 {}",
            self.commit, sequence, channel.manifest_sha256
        );
        Ok(sequence)
    }

    fn verify_support(&self, release: &Release) -> Result<()> {
        let has_launcher = source_file(
            self.repository,
            self.commit,
            "scripts/install-managed-windows.ps1",
        )?;
        let has_enrollment = has_launcher
            && (source_file(
                self.repository,
                self.commit,
                "crates/fuzukue-launcher/Cargo.toml",
            )? || source_file(
                self.repository,
                self.commit,
                "crates/toryo-core/src/bin/fuzukue-launcher.rs",
            )?);
        ensure!(
            has_launcher == release.windows_launcher.is_some()
                && release.windows_enrollment.len() == if has_enrollment { 2 } else { 0 },
            "Windows launcher and enrollment files differ from the release source"
        );
        if let Some(launcher) = &release.windows_launcher {
            let path = format!("scripts/{WINDOWS_LAUNCHER}");
            self.verify_source_file(launcher, &path, true)?;
        }
        if let Some(icon) = release
            .windows_enrollment
            .iter()
            .find(|artifact| artifact.file == "fuzukue.ico")
        {
            self.verify_source_file(
                icon,
                "crates/fuzukue/assets/app-icon/windows/fuzukue.ico",
                false,
            )?;
        }
        Ok(())
    }

    fn verify_source_file(&self, artifact: &Artifact, path: &str, allow_crlf: bool) -> Result<()> {
        let object = format!("{}:{path}", self.commit);
        let output = super::super::build::git(self.repository)
            .args(["cat-file", "blob", &object])
            .output()?;
        ensure!(
            output.status.success(),
            "cannot read the committed Windows support file {path}"
        );
        let contents = output.stdout;
        if hash(&contents) == artifact.sha256 {
            return Ok(());
        }
        if allow_crlf {
            let text = std::str::from_utf8(&contents)?
                .replace("\r\n", "\n")
                .replace('\n', "\r\n");
            if hash(text.as_bytes()) == artifact.sha256 {
                return Ok(());
            }
        }
        bail!("Windows artifact {} differs from {object}", artifact.file)
    }
}

fn fixed_channel_path(root: &Path, name: &str) -> Result<PathBuf> {
    let path = channel_path(root, name)?;
    let parent = path.parent().context("channel has no parent")?;
    fs::create_dir_all(parent)?;
    ensure!(
        parent.canonicalize()? == parent,
        "channel directory is outside its fixed path"
    );
    if path.try_exists()? {
        ensure!(
            path.canonicalize()? == path,
            "channel is outside its fixed path"
        );
    }
    Ok(path)
}

fn same_head(a: &Channel, b: &Channel) -> bool {
    a.name == b.name
        && a.sequence == b.sequence
        && a.revision == b.revision
        && a.manifest_sha256 == b.manifest_sha256
}

fn current_head(roots: &[PathBuf; 2], name: &str, public: &[u8]) -> Result<Option<Channel>> {
    let mut latest: Option<Channel> = None;
    for root in roots {
        if !fixed_channel_path(root, name)?.try_exists()? {
            continue;
        }
        let head = read_channel(root, name, public)?;
        println!(
            "{}: verified {name} sequence {}, revision {}, manifest SHA-256 {}",
            root.display(),
            head.sequence,
            head.revision,
            head.manifest_sha256
        );
        if let Some(previous) = &latest {
            ensure!(
                head.sequence != previous.sequence || same_head(&head, previous),
                "signed feeds disagree at sequence {}",
                head.sequence
            );
            if previous.sequence >= head.sequence {
                continue;
            }
        }
        latest = Some(head);
    }
    Ok(latest)
}

fn sign_channel(
    name: &str,
    revision: &str,
    sequence: u64,
    manifest: &[u8],
    key: &Ed25519KeyPair,
) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(&Channel {
        schema: SCHEMA,
        sequence,
        name: name.into(),
        revision: revision.into(),
        manifest_sha256: hash(manifest),
    })?;
    Ok(serde_json::to_vec(&SignedChannel {
        signature: STANDARD.encode(key.sign(&payload).as_ref()),
        payload: STANDARD.encode(payload),
    })?)
}

fn verify_at(root: &Path, channel: &Channel) -> Result<(Release, PathBuf, Vec<u8>)> {
    let relative = Path::new("releases").join(&channel.revision);
    let manifest = relative.join("manifest.json");
    let bytes = read_metadata(feed::open_published(root, &manifest)?)?;
    let release = verify_release(&bytes, channel)?;
    for artifact in release.files() {
        let input = feed::open_published(root, &artifact.path(&relative))?;
        artifact.copy_verified(input, io::sink())?;
    }
    Ok((release, relative, bytes))
}

#[cfg(test)]
mod tests;
