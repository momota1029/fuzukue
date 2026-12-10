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
    let build = format!(
        "& scripts/build-update-windows.ps1 -Source . -Revision {commit} \
         -BuildRoot release-output -TargetDirectory $env:CARGO_TARGET_DIR -BuildJobs 2"
    );
    let argv: Vec<_> = [
        "powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
        "-Command", &build,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let job = BuildJob {
        endpoint,
        owner_key: owner_key.trim(),
        workspace,
        repository,
        commit,
        platform: WINDOWS_X64,
        placement: Placement::ReleaseBuild,
        output,
        challenge,
        legacy_build: Some((Placement::ConfiguredBuild, argv.clone())),
        argv,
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
