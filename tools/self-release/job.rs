use super::*;
use crate::{
    client::{Endpoint, OwnedJob},
    local::{OwnedJobRequest, Request, Response},
    update_channel::release::verify_copy,
    Command, Error, JobEnd, Mode, Placement, RequestId, SavedOutput, SnapshotId, WorkspaceId,
};
use std::{
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const BUILD_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);
const READ_CHUNK: u64 = 64 * 1024;

pub(super) struct BuildJob<'a> {
    pub endpoint: Endpoint,
    pub owner_key: &'a str,
    pub workspace: WorkspaceId,
    pub repository: &'a Path,
    pub commit: &'a str,
    pub platform: Platform,
    pub placement: Placement,
    pub output: &'a Path,
    pub challenge: &'a str,
    pub argv: Vec<String>,
    pub legacy_build: Option<(Placement, Vec<String>)>,
}

impl BuildJob<'_> {
    pub async fn run(self) -> Result<()> {
        let commit = self.commit;
        let platform = self.platform.name();
        let packages = self
            .output
            .parent()
            .context("missing release package directory")?;
        fs::create_dir_all(packages)?;
        let ticket = packages.join(format!("{platform}-{commit}.job.json"));
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(ticket.with_extension("lock"))?;
        lock.try_lock()
            .with_context(|| format!("Lock the Toryo {platform} build ticket"))?;
        let recovered = ticket.try_exists()?;
        let mut owned = self.acquire(&ticket).await?;
        let (mut input, mut result) = self.wait_result(&owned.id).await?;
        if recovered && result.end == JobEnd::Cancelled {
            // The previous coordinator released this job. Reconcile its result
            // before assigning a fresh request ID for the new build attempt.
            fs::remove_file(&ticket)?;
            drop(owned);
            owned = self.acquire(&ticket).await?;
            (input, result) = self.wait_result(&owned.id).await?;
        }
        let job = &owned.id;
        if result.end != JobEnd::Exit(0) {
            for artifact in &result.artifacts {
                if let Ok(Response::Log(bytes)) = self
                    .endpoint
                    .owner_call(
                        self.owner_key,
                        Request::ReadLog {
                            artifact: artifact.id.clone(),
                            bytes: artifact.size.min(8192),
                        },
                    )
                    .await
                {
                    eprintln!("{}", String::from_utf8_lossy(&bytes));
                }
            }
            fs::remove_file(&ticket)?;
            bail!("Toryo {platform} job {} ended with {:?}", job.0, result.end);
        }
        let SavedOutput::Snapshot {
            version,
            complete: true,
        } = result.output
        else {
            bail!(
                "Toryo {platform} job {} has no completed output snapshot",
                job.0
            );
        };

        ensure!(
            version.ws == self.workspace
                && version.source == crate::Source::JobOutput(job.clone())
                && version.base_commit == input.base_commit,
            "Toryo {platform} output does not belong to the pinned job"
        );
        let staging = tempfile::tempdir_in(packages)?;
        let relative = PathBuf::from("release-output").join(format!("{platform}-{commit}"));
        let manifest = Path::new("manifest.json");
        self.read_file(&version.id, &relative, staging.path(), manifest, None)
            .await?;
        let manifest_bytes = read_bytes(&staging.path().join(manifest))?;
        let release: Release = serde_json::from_slice(&manifest_bytes)?;
        validate(&release, &[self.platform])?;
        ensure!(
            release.revision == commit,
            "Toryo {platform} output is for a different revision"
        );
        for artifact in release.files() {
            let path = artifact.path(Path::new(""));
            self.read_file(
                &version.id,
                &relative,
                staging.path(),
                &path,
                Some(artifact.size),
            )
            .await?;
            verify_copy(&artifact.path(staging.path()), None, artifact)?;
        }
        let receipt = Receipt {
            challenge: self.challenge.to_owned(),
            platform: self.platform,
            tree: super::build::git_tree(self.repository, commit)?,
            job: job.clone(),
            input,
            output: version.id,
            workspace: self.repository.canonicalize()?,
            manifest_sha256: hash(&manifest_bytes),
        };
        println!(
            "Toryo {platform} receipt: {}",
            serde_json::to_string(&receipt)?
        );
        write_json(&staging.path().join("receipt.json"), &receipt)?;
        super::release::sync_tree(staging.path())?;
        fs::rename(staging.path(), self.output)?;
        sync_directory(packages)?;
        fs::remove_file(ticket)?;
        Ok(())
    }

    async fn wait_result(&self, job: &crate::JobId) -> Result<(crate::Version, crate::JobResult)> {
        let commit = self.commit;
        let platform = self.platform.name();
        println!("Toryo {platform} job {} ({commit})", job.0);
        let started = Instant::now();
        let input = loop {
            let Response::Progress(progress) = self
                .endpoint
                .owner_call(self.owner_key, Request::Status { job: job.clone() })
                .await?
            else {
                bail!("Toryo {platform} did not return status for {}", job.0);
            };
            ensure!(
                &progress.job.id == job
                    && progress.job.ws == self.workspace
                    && progress.job.input.ws == self.workspace
                    && is_commit_input(&progress.job.input, commit),
                "Toryo {platform} job {} pinned a different commit",
                job.0
            );
            if progress.job.state.is_terminal() {
                break progress.job.input;
            }
            ensure!(
                started.elapsed() < BUILD_TIMEOUT + Duration::from_secs(60),
                "Toryo {platform} job {} did not finish. Check its queue or logs.",
                job.0
            );
            tokio::time::sleep(Duration::from_secs(2)).await;
        };
        let Response::Result(result) = self
            .endpoint
            .owner_call(self.owner_key, Request::Result { job: job.clone() })
            .await?
        else {
            bail!("Toryo {platform} did not return the result for {}", job.0);
        };
        ensure!(&result.job == job, "Toryo returned a different job result");
        Ok((input, result))
    }

    async fn acquire(&self, ticket: &Path) -> Result<OwnedJob> {
        let mut target = self.prepare(ticket).await?;
        let pending = matches!(target, OwnedJobRequest::Submit { .. });
        let mut owned = self
            .endpoint
            .own_job(self.owner_key, target.clone(), SNAPSHOT_TIMEOUT)
            .await;
        if let (
            Some(Error::InvalidInput),
            OwnedJobRequest::Submit { request, command, .. },
            Some((placement, argv)),
        ) = (ownership_error(&owned), &mut target, &self.legacy_build)
        {
            if command.placement == Placement::ReleaseBuild {
                // The server rejected the submit. Persist the replacement before
                // sending it so recovery can replay the exact legacy request.
                *request = self.release_request_id();
                command.placement = placement.clone();
                command.argv.clone_from(argv);
                write_json(ticket, &target)?;
                println!(
                    "Retrying the Toryo {} release job with {placement:?}",
                    self.platform.name()
                );
                owned = self.endpoint.own_job(self.owner_key, target, SNAPSHOT_TIMEOUT).await;
            }
        }
        // Invalid input is rejected before acceptance. For snapshot errors,
        // Toryo checks the request ID before trying to pin the snapshot.
        if pending
            && matches!(
                ownership_error(&owned),
                Some(Error::StaleVersion | Error::VersionExpired | Error::InvalidInput)
            )
        {
            fs::remove_file(ticket)?;
        }
        let owned =
            owned.with_context(|| format!("Own the Toryo {} release job", self.platform.name()))?;
        if pending {
            write_json(ticket, &owned.id)?;
        }
        Ok(owned)
    }

    fn release_request_id(&self) -> RequestId {
        RequestId(format!(
            "release-{}-{:032x}",
            self.commit,
            rand::random::<u128>()
        ))
    }

    async fn prepare(&self, ticket: &Path) -> Result<OwnedJobRequest> {
        match fs::symlink_metadata(ticket) {
            Ok(_) => return read_json(ticket),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        let commit = self.commit;
        let platform = self.platform.name();
        let Response::WorkspaceInfo(workspace) = self
            .endpoint
            .owner_call(
                self.owner_key,
                Request::GetWorkspace {
                    workspace: self.workspace.clone(),
                },
            )
            .await?
        else {
            bail!("Toryo {platform} did not return the release workspace");
        };
        ensure!(
            workspace.root.canonicalize()? == self.repository.canonicalize()?,
            "Toryo {platform} release workspace is {}, expected {}",
            workspace.root.display(),
            self.repository.display()
        );
        println!("Observing the Git commit {commit} in Toryo {platform}");
        let observe = Request::ObserveCommit {
            workspace: self.workspace.clone(),
            commit: crate::CommitId(commit.to_owned()),
        };
        let Response::Version(observed) = self
            .endpoint
            .owner_call_with_timeout(self.owner_key, observe, SNAPSHOT_TIMEOUT)
            .await
            .with_context(|| format!("Observe the Toryo {platform} checkout"))?
        else {
            bail!("Toryo {platform} did not return a workspace snapshot");
        };
        ensure!(
            observed.ws == self.workspace && is_commit_input(&observed, commit),
            "Toryo {platform} observed a different commit"
        );
        let target = OwnedJobRequest::Submit {
            request: self.release_request_id(),
            workspace: self.workspace.clone(),
            snapshot: observed.id,
            command: Command {
                argv: self.argv.clone(),
                cwd: PathBuf::new(),
                mode: Mode::Writable,
                placement: self.placement.clone(),
                timeout: BUILD_TIMEOUT.as_millis() as u64,
            },
        };
        // Save the exact request before Toryo can accept it. After an
        // interruption, replay returns the original job even if the checkout moved.
        write_json(ticket, &target)?;
        Ok(target)
    }

    async fn read_file(
        &self,
        snapshot: &SnapshotId,
        source: &Path,
        destination: &Path,
        path: &Path,
        size: Option<u64>,
    ) -> Result<()> {
        let target = destination.join(path);
        fs::create_dir_all(target.parent().context("missing output parent")?)?;
        let mut output = fs::File::create(target)?;
        let mut offset = 0;
        loop {
            let Response::SavedFile(bytes) = self
                .endpoint
                .owner_call(
                    self.owner_key,
                    Request::ReadSavedFile {
                        snapshot: snapshot.clone(),
                        path: source.join(path),
                        offset,
                        bytes: READ_CHUNK,
                    },
                )
                .await?
            else {
                bail!("Toryo did not return {}", path.display());
            };
            output.write_all(&bytes)?;
            offset += bytes.len() as u64;
            ensure!(
                offset <= size.unwrap_or(1024 * 1024),
                "Toryo output exceeded the expected size"
            );
            if (bytes.len() as u64) < READ_CHUNK {
                break;
            }
        }
        ensure!(
            size.is_none_or(|size| size == offset),
            "Incomplete Toryo release artifact"
        );
        output.sync_all()?;
        Ok(())
    }
}

fn ownership_error(owned: &Result<OwnedJob>) -> Option<&Error> {
    owned.as_ref().err()?.downcast_ref()
}

fn is_commit_input(input: &crate::Version, commit: &str) -> bool {
    input.source == crate::Source::GitCommit
        && input
            .base_commit
            .as_ref()
            .is_some_and(|base| base.0 == commit)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    challenge: String,
    platform: Platform,
    tree: String,
    workspace: PathBuf,
    job: crate::JobId,
    input: crate::Version,
    output: SnapshotId,
    manifest_sha256: String,
}

/// Owns the fresh staging directories for a pair of verified job results.
pub(super) struct Candidates {
    stages: [tempfile::TempDir; 2],
    releases: [Release; 2],
}

impl Candidates {
    pub(super) fn verify(
        stages: [tempfile::TempDir; 2],
        commit: &str,
        tree: &str,
        challenge: &str,
    ) -> Result<Self> {
        let [linux, windows] = stages.each_ref().map(|stage| stage.path().join("package"));
        let releases = [
            verify_candidate(&linux, LINUX_X64, commit, tree, challenge)?,
            verify_candidate(&windows, WINDOWS_X64, commit, tree, challenge)?,
        ];
        Ok(Self { stages, releases })
    }

    pub(super) fn into_verified(self) -> ([tempfile::TempDir; 2], [Release; 2]) {
        (self.stages, self.releases)
    }
}

fn verify_candidate(
    directory: &Path,
    platform: Platform,
    commit: &str,
    tree: &str,
    challenge: &str,
) -> Result<Release> {
    let receipt_path = directory.join("receipt.json");
    let receipt: Receipt = read_json(&receipt_path).with_context(|| {
        format!(
            "missing or invalid {} Toryo build evidence",
            platform.name()
        )
    })?;
    ensure!(
        receipt.challenge == challenge
            && receipt.platform == platform
            && receipt.tree == tree
            && is_commit_input(&receipt.input, commit),
        "{} package lacks provenance for this release candidate",
        platform.name()
    );
    let bytes = read_bytes(&directory.join("manifest.json"))?;
    ensure!(
        hash(&bytes) == receipt.manifest_sha256,
        "package manifest does not match the job receipt"
    );
    let release: Release = serde_json::from_slice(&bytes)?;
    validate(&release, &[platform])?;
    ensure!(
        release.revision == commit,
        "package is for a different release commit"
    );
    for artifact in release.files() {
        let path = artifact.path(directory);
        verify_copy(&path, None, artifact)?;
        // git-watch is built in the same job and has no --build-id entry point.
        if ["fuzukue-client", "fuzukue-server", "toryo", "toryo-server"]
            .contains(&artifact.file.trim_end_matches(".exe"))
        {
            ensure!(
                contains_revision(fs::File::open(&path)?, commit.as_bytes())?,
                "embedded revision mismatch in {}",
                path.display()
            );
        }
    }
    Ok(release)
}

fn contains_revision(mut input: impl Read, revision: &[u8]) -> Result<bool> {
    let mut buffer = [0; 64 * 1024];
    let mut carried = 0;
    loop {
        let read = input.read(&mut buffer[carried..])?;
        if read == 0 {
            return Ok(false);
        }
        let length = carried + read;
        if buffer[..length]
            .windows(revision.len())
            .any(|bytes| bytes == revision)
        {
            return Ok(true);
        }
        carried = length.min(revision.len() - 1);
        buffer.copy_within(length - carried..length, 0);
    }
}

pub(super) fn hash_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
pub(super) fn test_receipt(
    directory: &Path,
    commit: &str,
    tree: &str,
    platform: Platform,
    challenge: &str,
) -> Result<()> {
    let receipt = Receipt {
        challenge: challenge.into(),
        tree: tree.into(),
        platform,
        workspace: directory.to_owned(),
        job: crate::JobId("job-fixture".into()),
        input: crate::Version {
            id: SnapshotId("input-fixture".into()),
            ws: WorkspaceId("workspace-fixture".into()),
            source: crate::Source::GitCommit,
            document_limits: None,
            base_commit: Some(crate::CommitId(commit.into())),
            excluded_inputs: Vec::new(),
            expires_at: crate::Time(0),
        },
        output: SnapshotId("output-fixture".into()),
        manifest_sha256: hash(&read_bytes(&directory.join("manifest.json"))?),
    };
    write_json(&directory.join("receipt.json"), &receipt)
}

#[cfg(all(test, unix))]
mod tests;
