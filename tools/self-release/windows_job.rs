use super::job::BuildJob;
use super::*;
use crate::{client::Endpoint, Placement, WorkspaceId};

pub(super) fn build(root: &Path, commit: &str) -> Result<()> {
    revision(commit)?;
    let native = root.join("windows");
    let endpoint = Endpoint::windows_discover(&native.join("toryo"))
        .context("Start the enrolled Windows Toryo before running the self-build")?;
    let owner_key = fs::read_to_string(native.join("owner-key"))?;
    let workspace = WorkspaceId(
        fs::read_to_string(native.join("workspace-id"))?
            .trim()
            .to_owned(),
    );
    let repository = root.join("workspace-windows");
    sync_workspace(&repository, commit)?;
    let release_tool = std::env::current_exe()?;
    let argv = [
        "powershell.exe",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        "scripts/build-update-windows.ps1",
        "-Source",
        ".",
        "-Revision",
        commit,
        "-BuildRoot",
        "release-output",
        "-TargetDirectory",
        "target",
        "-BuildJobs",
        "2",
        "-ReleaseTool",
        release_tool
            .to_str()
            .context("The Windows release tool path must be Unicode")?,
    ];
    let output = root.join("release-packages").join(commit);
    let job = BuildJob {
        endpoint,
        owner_key: owner_key.trim(),
        workspace,
        repository: &repository,
        commit,
        platform: WINDOWS_X64,
        placement: Placement::ConfiguredBuild,
        output: &output,
        argv: argv.into_iter().map(str::to_owned).collect(),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(job.run())
}

fn sync_workspace(clone: &Path, commit: &str) -> Result<()> {
    let output = super::build::git(clone)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()?;
    ensure!(
        output.status.success() && output.stdout.is_empty(),
        "The dedicated Windows clone must be clean"
    );
    let staged = super::build::git(clone)
        .args(["rev-parse", "refs/heads/dogfood"])
        .output()?;
    ensure!(
        staged.status.success() && std::str::from_utf8(&staged.stdout)?.trim() == commit,
        "The Windows clone has not received the selected commit"
    );
    let status = super::build::git(clone)
        .args(["-c", "core.hooksPath=NUL", "merge", "--ff-only", commit])
        .status()?;
    ensure!(
        status.success(),
        "Cannot fast-forward the Windows clone to {commit}"
    );
    Ok(())
}
