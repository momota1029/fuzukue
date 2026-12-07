use super::*;
use crate::update_channel::release::verify_copy;
use crate::{
    client::Endpoint,
    local::{Request, Response},
    Command, JobEnd, JobId, Mode, Placement, RequestId, SavedOutput, SnapshotId, WorkspaceId,
};
use std::{io::Write, path::PathBuf, time::{Duration, Instant}};

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const BUILD_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);
const READ_CHUNK: u64 = 64 * 1024;

pub(super) fn build(root: &Path, commit: &str) -> Result<()> {
    revision(commit)?;
    tokio::runtime::Builder::new_current_thread().enable_all().build()?
        .block_on(submit(root, commit))
}

async fn submit(root: &Path, commit: &str) -> Result<()> {
    let native = root.join("windows");
    let endpoint = Endpoint::windows_discover(&native.join("toryo"))
        .context("Start the enrolled Windows Toryo before running the self-build")?;
    let key = fs::read_to_string(native.join("owner-key"))?;
    let key = key.trim();
    let packages = root.join("release-packages");
    fs::create_dir_all(&packages)?;
    let ticket = packages.join(format!("{commit}.job.json"));
    let job: JobId = if ticket.is_file() {
        read_json(&ticket)?
    } else {
        let workspace = WorkspaceId(fs::read_to_string(native.join("workspace-id"))?.trim().to_owned());
        sync_workspace(&root.join("workspace-windows"), commit)?;
        let job = start_job(&endpoint, key, workspace, commit).await?;
        write_json(&ticket, &job)?;
        job
    };
    println!("Windows Toryo job {}", job.0);
    let started = Instant::now();
    loop {
        let Response::Progress(progress) = endpoint.owner_call(key, Request::Status { job: job.clone() }).await?
        else { bail!("Windows Toryo did not return status for {}", job.0); };
        ensure!(progress.job.input.base_commit.as_ref().is_some_and(|base| base.0 == commit),
            "Windows Toryo job {} pinned a different commit", job.0);
        if progress.job.state.is_terminal() { break; }
        ensure!(started.elapsed() < BUILD_TIMEOUT + Duration::from_secs(60),
            "Windows Toryo job {} did not finish. Check its queue or logs.", job.0);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let Response::Result(result) = endpoint.owner_call(key, Request::Result { job: job.clone() }).await?
    else { bail!("Windows Toryo did not return the result for {}", job.0); };
    if result.end != JobEnd::Exit(0) {
        for artifact in &result.artifacts {
            if let Ok(Response::Log(bytes)) = endpoint.owner_call(key, Request::ReadLog {
                artifact: artifact.id.clone(), bytes: artifact.size.min(8192),
            }).await {
                eprintln!("{}", String::from_utf8_lossy(&bytes));
            }
        }
        fs::remove_file(&ticket)?;
        bail!("Windows Toryo job {} ended with {:?}", job.0, result.end);
    }
    let SavedOutput::Snapshot { version, complete: true } = result.output
    else { bail!("Windows Toryo job {} has no completed output snapshot", job.0); };

    let staging = tempfile::tempdir_in(&packages)?;
    let relative = PathBuf::from("release-output").join(format!("windows-x64-{commit}"));
    let manifest = Path::new("manifest.json");
    read_file(&endpoint, key, &version.id, &relative, staging.path(), manifest, None).await?;
    let release: Release = read_json(&staging.path().join(manifest))?;
    validate(&release, &[WINDOWS_X64])?;
    ensure!(release.revision == commit, "Windows Toryo output is for a different revision");
    for artifact in release.files() {
        let path = artifact.path(Path::new(""));
        read_file(&endpoint, key, &version.id, &relative, staging.path(), &path, Some(artifact.size)).await?;
        verify_copy(&artifact.path(staging.path()), None, artifact)?;
    }
    fs::rename(staging.path(), packages.join(commit))?;
    fs::remove_file(ticket)?;
    Ok(())
}

async fn start_job(endpoint: &Endpoint, key: &str, workspace: WorkspaceId, commit: &str) -> Result<JobId> {
    println!("Observing the Windows Toryo checkout at {commit}");
    let observe = Request::ObserveWorkspace { workspace: workspace.clone() };
    let Response::Version(observed) = endpoint.owner_call_with_timeout(key, observe, SNAPSHOT_TIMEOUT)
        .await.context("Observe the dedicated Windows checkout")?
    else { bail!("Windows Toryo did not return a workspace snapshot"); };
    ensure!(observed.base_commit.as_ref().is_some_and(|base| base.0 == commit),
        "Windows Toryo observed a different commit");
    let release_tool = std::env::current_exe()?;
    let script = [
        "powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
        "-File", "scripts/build-update-windows.ps1", "-Source", ".", "-Revision", commit,
        "-BuildRoot", "release-output", "-TargetDirectory", "target", "-BuildJobs", "2",
        "-ReleaseTool", release_tool.to_str().context("The Windows release tool path must be Unicode")?,
    ];
    let request = Request::Submit {
        request: RequestId(format!("release-{commit}-{:032x}", rand::random::<u128>())),
        workspace,
        snapshot: observed.id,
        command: Command {
            argv: script.iter().map(|arg| (*arg).to_owned()).collect(),
            cwd: PathBuf::new(),
            mode: Mode::Writable,
            placement: Placement::ConfiguredBuild,
            timeout: BUILD_TIMEOUT.as_millis() as u64,
        },
    };
    let Response::Accepted(receipt) = endpoint.owner_call_with_timeout(key, request, SNAPSHOT_TIMEOUT)
        .await.context("Pin the checkout and submit the normal Windows release job")?
    else { bail!("Windows Toryo did not accept the release build"); };
    Ok(receipt.accepted.id)
}

fn sync_workspace(clone: &Path, commit: &str) -> Result<()> {
    let output = super::build::git(clone).args(["status", "--porcelain"]).output()?;
    ensure!(output.status.success() && output.stdout.is_empty(), "The dedicated Windows clone must be clean");
    let staged = super::build::git(clone).args(["rev-parse", "refs/heads/dogfood"]).output()?;
    ensure!(staged.status.success() && std::str::from_utf8(&staged.stdout)?.trim() == commit,
        "The Windows clone has not received the selected commit");
    let status = super::build::git(clone).args(["-c", "core.hooksPath=NUL", "merge", "--ff-only", commit]).status()?;
    ensure!(status.success(), "Cannot fast-forward the Windows clone to {commit}");
    Ok(())
}

async fn read_file(
    endpoint: &Endpoint, key: &str, snapshot: &SnapshotId, source: &Path,
    destination: &Path, path: &Path, size: Option<u64>,
) -> Result<()> {
    let target = destination.join(path);
    fs::create_dir_all(target.parent().context("missing output parent")?)?;
    let mut output = fs::File::create(target)?;
    let mut offset = 0;
    loop {
        let Response::SavedFile(bytes) = endpoint.owner_call(key, Request::ReadSavedFile {
            snapshot: snapshot.clone(), path: source.join(path), offset, bytes: READ_CHUNK,
        }).await? else { bail!("Windows Toryo did not return {}", path.display()); };
        output.write_all(&bytes)?;
        offset += bytes.len() as u64;
        ensure!(offset <= size.unwrap_or(1024 * 1024), "Windows build output exceeded the expected size");
        if (bytes.len() as u64) < READ_CHUNK || size == Some(offset) { break; }
    }
    ensure!(size.is_none_or(|size| size == offset), "Incomplete Windows Toryo build artifact");
    output.sync_all()?;
    Ok(())
}
