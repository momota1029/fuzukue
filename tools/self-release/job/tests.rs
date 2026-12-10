use super::*;
use crate::{
    local::LocalServer, ActorId, CopyBackend, IsolationCapabilities, JobId, JobState,
    ProcessRunner, Retention, RunContext, RunOutcome, RunSettings, Runner, ToryoCore,
};
use std::{process::Stdio, sync::Arc};

const WAIT: Duration = Duration::from_secs(15);
const CHILD: &str = "FUZUKUE_TEST_RELEASE_INTERRUPTION";

struct FixtureRunner;

impl Runner for FixtureRunner {
    fn name(&self) -> &'static str {
        ProcessRunner.name()
    }

    fn isolation(&self) -> IsolationCapabilities {
        // Admit the fixture without requiring the host's native sandbox.
        IsolationCapabilities {
            filesystem_isolation: true,
            read_only_enforcement: true,
            credential_isolation: true,
            network_isolation: true,
            process_tree_isolation: true,
            ..ProcessRunner.isolation()
        }
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        ProcessRunner.run(context)
    }
}

fn build_job<'a>(
    endpoint: Endpoint,
    owner_key: &'a str,
    workspace: WorkspaceId,
    repository: &'a Path,
    commit: &'a str,
    output: &'a Path,
) -> BuildJob<'a> {
    BuildJob {
        endpoint,
        owner_key,
        workspace,
        repository,
        commit,
        platform: LINUX_X64,
        placement: Placement::Auto,
        output,
        challenge: "test-release",
        argv: vec!["sleep".into(), "120".into()],
        legacy_build: None,
    }
}

#[tokio::test]
async fn release_job_retries_legacy_placement_after_wire_rejection() -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    for (platform, placement) in [
        (LINUX_X64, Placement::SharedBuild),
        (WINDOWS_X64, Placement::ConfiguredBuild),
    ] {
        let root = tempfile::tempdir()?;
        // Keep the socket path short even when the runner sets a long TMPDIR.
        let socket_dir = tempfile::tempdir_in(".")?;
        let socket = Path::new(socket_dir.path().file_name().context("missing socket directory")?)
            .join("toryo.sock");
        let listener = UnixListener::bind(&socket)?;
        let ticket = root.path().join("ticket.json");
        let output = root.path().join("package");
        let workspace = WorkspaceId("release-workspace".into());
        let snapshot = SnapshotId("pinned-commit".into());
        let mut job = build_job(
            Endpoint::Unix(socket), "key", workspace.clone(), root.path(), "commit", &output,
        );
        job.platform = platform;
        job.legacy_build = Some((placement.clone(), vec!["legacy-build".into()]));
        write_json(&ticket, &OwnedJobRequest::Submit {
            request: RequestId("original".into()),
            workspace: workspace.clone(),
            snapshot: snapshot.clone(),
            command: Command {
                argv: vec!["release-build".into()],
                cwd: PathBuf::new(),
                mode: Mode::Writable,
                placement: Placement::ReleaseBuild,
                timeout: 1_000,
            },
        })?;

        let id = JobId("legacy-job".into());
        let endpoint = async {
            for (expected, reply) in [
                (Placement::ReleaseBuild, Response::Error(Error::InvalidInput)),
                (placement, Response::JobOwned(id.clone())),
            ] {
                let (mut stream, _) = listener.accept().await?;
                stream.write_all(b"{\"type\":\"authenticated\"}\n").await?;
                let mut frame = Vec::new();
                BufReader::new(&mut stream).read_until(b'\n', &mut frame).await?;
                let Request::OwnJob { target, .. } = serde_json::from_slice(&frame)? else {
                    bail!("expected an ownership request");
                };
                let saved: OwnedJobRequest = read_json(&ticket)?;
                assert_eq!(serde_json::to_value(&target)?, serde_json::to_value(saved)?);
                let OwnedJobRequest::Submit { request, workspace: ws, snapshot: input, command } = target else {
                    bail!("expected a submit request");
                };
                assert_eq!(ws, workspace);
                assert_eq!(input, snapshot);
                assert_eq!(command.placement, expected);
                if expected == Placement::ReleaseBuild {
                    assert_eq!(request.0, "original");
                } else {
                    assert_ne!(request.0, "original");
                    assert_eq!(command.argv, ["legacy-build"]);
                }
                let mut frame = serde_json::to_vec(&reply)?;
                frame.push(b'\n');
                stream.write_all(&frame).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let (owned, ()) = tokio::time::timeout(WAIT, async {
            tokio::try_join!(job.acquire(&ticket), endpoint)
        }).await??;
        assert_eq!(owned.id, id);
        assert_eq!(read_json::<JobId>(&ticket)?, id);
    }
    Ok(())
}

#[tokio::test]
async fn release_job_recovers_after_acceptance_before_ticket_write() -> Result<()> {
    let make_job = |root: &Path| (root.join("repo"), root.join("package"));
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let (repository, output) = make_job(&root);
        let key = std::env::var("FUZUKUE_TEST_RELEASE_KEY")?;
        let commit = std::env::var("FUZUKUE_TEST_RELEASE_COMMIT")?;
        let endpoint = Endpoint::Unix(
            std::env::var_os("FUZUKUE_TEST_RELEASE_SOCKET")
                .unwrap()
                .into(),
        );
        let workspace = WorkspaceId(std::env::var("FUZUKUE_TEST_RELEASE_WORKSPACE")?);
        let job = build_job(endpoint, &key, workspace, &repository, &commit, &output);
        let target = job.prepare(&root.join("ticket.json")).await?;
        let owned = job.endpoint.own_job(job.owner_key, target, WAIT).await?;
        write_json(&root.join("accepted.json"), &owned.id)?;
        // Hold the live connection. The parent kills this process before it
        // writes the JobId to ticket.json.
        return std::future::pending::<Result<()>>().await;
    }

    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let (repository, output) = make_job(root);
    fs::create_dir(&repository)?;
    let git = |args: &[&str]| -> Result<String> {
        let output = super::super::build::git(&repository).args(args).output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    git(&["init", "-q", "--template="])?;
    git(&[
        "-c",
        "user.name=Release Test",
        "-c",
        "user.email=release@example.test",
        "commit",
        "-qm",
        "initial",
        "--allow-empty",
    ])?;
    let commit = git(&["rev-parse", "HEAD"])?;

    let core = ToryoCore::with_components(
        root.join("toryo"),
        Arc::new(CopyBackend),
        Arc::new(FixtureRunner),
        Retention::default(),
    )?;
    let actor = ActorId("owner".into());
    let workspace = core
        .register_workspace(
            &actor,
            &"register".into(),
            &repository,
            RunSettings::default(),
        )?
        .accepted
        .id;
    core.open_workspace(&actor, &"open".into(), &workspace)?;

    let mut server = LocalServer::bind(core.clone(), actor.clone())?;
    let key = server.enable_agent_access()?.to_owned();
    let socket = server.socket_path().to_owned();
    let listening = tokio::spawn(server.serve());

    let module = module_path!().split_once("::").unwrap().1;
    let mut child = tokio::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            &format!("{module}::release_job_recovers_after_acceptance_before_ticket_write"),
        ])
        .env(CHILD, root)
        .env("FUZUKUE_TEST_RELEASE_KEY", &key)
        .env("FUZUKUE_TEST_RELEASE_COMMIT", &commit)
        .env("FUZUKUE_TEST_RELEASE_SOCKET", &socket)
        .env("FUZUKUE_TEST_RELEASE_WORKSPACE", &workspace.0)
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;

    let ticket = root.join("ticket.json");
    let accepted = root.join("accepted.json");
    let id: JobId = tokio::time::timeout(WAIT, async {
        while !accepted.is_file() {
            ensure!(
                child.try_wait()?.is_none(),
                "submitter exited before Toryo accepted the job"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let id = read_json(&accepted)?;
        while core.get_job(&actor, &id)?.state == JobState::Queued {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(core.get_job(&actor, &id)?.state, JobState::Running);
        Ok::<_, anyhow::Error>(id)
    })
    .await??;

    assert!(matches!(
        read_json(&ticket)?,
        OwnedJobRequest::Submit { .. }
    ));
    child.kill().await?;
    let endpoint = Endpoint::Unix(socket);
    let response = tokio::time::timeout(
        WAIT,
        endpoint.owner_call(&key, Request::Result { job: id.clone() }),
    )
    .await??;
    let Response::Result(result) = response else {
        bail!("expected a Toryo result")
    };
    assert_eq!(result.end, JobEnd::Cancelled);

    fs::write(
        repository.join("changed"),
        "The retry must reuse its saved observation.",
    )?;
    let job = build_job(endpoint, &key, workspace, &repository, &commit, &output);
    let recovered = job.acquire(&ticket).await?;
    assert_eq!(recovered.id, id);
    assert_eq!(read_json::<JobId>(&ticket)?, id);
    drop(recovered);

    fs::remove_file(repository.join("changed"))?;
    let release_ticket = root.join(format!("linux-x64-{commit}.job.json"));
    fs::rename(ticket, &release_ticket)?;
    let mut job = job;
    job.argv = vec!["sh".into(), "-c".into(), "exit 42".into()];
    let failure = tokio::time::timeout(WAIT, job.run()).await?.unwrap_err();
    assert!(failure.to_string().contains("Exit(42)"), "{failure:#}");
    assert!(!release_ticket.exists());

    listening.abort();
    Ok(())
}
