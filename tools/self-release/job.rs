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
    pub argv: Vec<String>,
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
        lock.try_lock().with_context(|| format!("Lock the Toryo {platform} build ticket"))?;
        let recovered = ticket.try_exists()?;
        let mut owned = self.acquire(&ticket).await?;
        let mut result = self.wait_result(&owned.id).await?;
        if recovered && result.end == JobEnd::Cancelled {
            // The previous coordinator released this job. Reconcile its result
            // before assigning a fresh request ID for the new build attempt.
            fs::remove_file(&ticket)?;
            drop(owned);
            owned = self.acquire(&ticket).await?;
            result = self.wait_result(&owned.id).await?;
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

        let staging = tempfile::tempdir_in(packages)?;
        let relative = PathBuf::from("release-output").join(format!("{platform}-{commit}"));
        let manifest = Path::new("manifest.json");
        self.read_file(&version.id, &relative, staging.path(), manifest, None)
            .await?;
        let release: Release = read_json(&staging.path().join(manifest))?;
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
        fs::rename(staging.path(), self.output)?;
        sync_directory(packages)?;
        fs::remove_file(ticket)?;
        Ok(())
    }

    async fn wait_result(&self, job: &crate::JobId) -> Result<crate::JobResult> {
        let commit = self.commit;
        let platform = self.platform.name();
        println!("Toryo {platform} job {} ({commit})", job.0);
        let started = Instant::now();
        loop {
            let Response::Progress(progress) = self
                .endpoint
                .owner_call(self.owner_key, Request::Status { job: job.clone() })
                .await?
            else {
                bail!("Toryo {platform} did not return status for {}", job.0);
            };
            ensure!(
                progress
                    .job
                    .input
                    .base_commit
                    .as_ref()
                    .is_some_and(|base| base.0 == commit),
                "Toryo {platform} job {} pinned a different commit",
                job.0
            );
            if progress.job.state.is_terminal() {
                break;
            }
            ensure!(
                started.elapsed() < BUILD_TIMEOUT + Duration::from_secs(60),
                "Toryo {platform} job {} did not finish. Check its queue or logs.",
                job.0
            );
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let Response::Result(result) = self
            .endpoint
            .owner_call(self.owner_key, Request::Result { job: job.clone() })
            .await?
        else {
            bail!("Toryo {platform} did not return the result for {}", job.0);
        };
        Ok(result)
    }

    async fn acquire(&self, ticket: &Path) -> Result<OwnedJob> {
        let target = self.prepare(ticket).await?;
        let pending = matches!(target, OwnedJobRequest::Submit { .. });
        let owned = self.endpoint.own_job(self.owner_key, target, SNAPSHOT_TIMEOUT).await;
        // Toryo checks the request ID before pinning the snapshot. These errors
        // therefore confirm that an expired or changed observation was unaccepted.
        if pending && matches!(
            owned.as_ref().err().and_then(|error| error.downcast_ref::<Error>()),
            Some(Error::StaleVersion | Error::VersionExpired)
        ) {
            fs::remove_file(ticket)?;
        }
        let owned = owned.with_context(|| format!("Own the Toryo {} release job", self.platform.name()))?;
        if pending {
            write_json(ticket, &owned.id)?;
        }
        Ok(owned)
    }

    async fn prepare(&self, ticket: &Path) -> Result<OwnedJobRequest> {
        match fs::symlink_metadata(ticket) {
            Ok(_) => return read_json(ticket),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        let commit = self.commit;
        let platform = self.platform.name();
        let Response::WorkspaceInfo(workspace) = self.endpoint.owner_call(
            self.owner_key,
            Request::GetWorkspace { workspace: self.workspace.clone() },
        ).await? else {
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
            observed
                .base_commit
                .as_ref()
                .is_some_and(|base| base.0 == commit),
            "Toryo {platform} observed a different commit"
        );
        let target = OwnedJobRequest::Submit {
            request: RequestId(format!("release-{commit}-{:032x}", rand::random::<u128>())),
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
            if (bytes.len() as u64) < READ_CHUNK || size == Some(offset) {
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

#[cfg(all(test, unix))]
mod tests;
