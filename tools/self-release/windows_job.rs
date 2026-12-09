use super::job::BuildJob;
use super::*;
use crate::{client::Endpoint, Placement, WorkspaceId};

pub(super) fn build(
    root: &Path,
    repository: &Path,
    commit: &str,
    output: &Path,
    challenge: &str,
) -> Result<()> {
    revision(commit)?;
    ensure!(
        challenge.len() == 32 && challenge.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid release candidate ID"
    );
    let native = root.join("windows");
    let endpoint = Endpoint::windows_discover(&native.join("toryo"))
        .context("Start the enrolled Windows Toryo before running the self-build")?;
    let owner_key = fs::read_to_string(native.join("owner-key"))?;
    let workspace = WorkspaceId(
        fs::read_to_string(native.join("workspace-id"))?
            .trim()
            .to_owned(),
    );
    let release_tool = std::env::current_exe()?;
    let cargo_target = format!("target/release-{challenge}");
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
        &cargo_target,
        "-BuildJobs",
        "2",
        "-ReleaseTool",
        release_tool
            .to_str()
            .context("The Windows release tool path must be Unicode")?,
    ];
    let job = BuildJob {
        endpoint,
        owner_key: owner_key.trim(),
        workspace,
        repository,
        commit,
        platform: WINDOWS_X64,
        placement: Placement::ConfiguredBuild,
        output,
        challenge,
        argv: argv.into_iter().map(str::to_owned).collect(),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let (closed, coordinator) = tokio::sync::oneshot::channel();
            // A plain thread allows successful builds to exit with stdin open.
            std::thread::Builder::new()
                .name("release-coordinator".into())
                .spawn(move || {
                    let _ = std::io::stdin().read_exact(&mut [0]);
                    let _ = closed.send(());
                })?;
            tokio::select! {
                biased;
                _ = coordinator => bail!("The release coordinator disconnected"),
                result = job.run() => result,
            }
        })
}
