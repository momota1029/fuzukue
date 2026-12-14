use super::*;
use std::sync::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use toryo_core::local::{LocalServer, Request, Response};

struct Client(BufReader<UnixStream>);

impl Client {
    async fn connect(path: &Path) -> Self {
        let mut client = Self(BufReader::new(UnixStream::connect(path).await.unwrap()));
        assert_eq!(client.read().await, Response::Authenticated);
        client
    }

    async fn send(&mut self, request: &Request) {
        let mut frame = serde_json::to_vec(request).unwrap();
        frame.push(b'\n');
        self.0.get_mut().write_all(&frame).await.unwrap();
    }

    async fn read(&mut self) -> Response {
        let mut frame = String::new();
        let len = tokio::time::timeout(WAIT, self.0.read_line(&mut frame))
            .await
            .expect("waiting for a server response timed out")
            .unwrap();
        assert_ne!(len, 0, "server closed before replying");
        serde_json::from_str(&frame).unwrap()
    }

    async fn progress(&mut self) -> JobProgress {
        let Response::Progress(progress) = self.read().await else {
            panic!("expected a progress event");
        };
        progress
    }
}

struct Fixture {
    core: ToryoCore,
    started: mpsc::Receiver<Started>,
    path: PathBuf,
    server: tokio::task::JoinHandle<std::io::Result<()>>,
    workspace: WorkspaceId,
    snapshot: SnapshotId,
    _temp: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_runner(|runner| Arc::new(runner)).await
    }

    async fn with_runner(make_runner: impl FnOnce(Controlled) -> Arc<dyn Runner>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        repo(&root);
        let (send, started) = mpsc::channel();
        let core = ToryoCore::with_components(
            temp.path().join("management"),
            Arc::new(CopyBackend),
            make_runner(Controlled(send)),
            Retention::default(),
        )
        .unwrap();
        let server = LocalServer::bind(core.clone(), owner()).unwrap();
        let path = server.socket_path().to_owned();
        let server = tokio::spawn(server.serve());
        let Response::Workspace(receipt) = Self::call_at(
            &path,
            Request::RegisterWorkspace {
                request: "register".into(),
                root: root.clone(),
                settings: RunSettings::default(),
            },
        )
        .await
        else {
            panic!("expected a workspace receipt");
        };
        let workspace = receipt.accepted.id;
        let Response::WorkspaceInfo(info) = Self::call_at(
            &path, Request::GetWorkspace { workspace: workspace.clone() },
        ).await else { panic!("expected workspace information") };
        assert_eq!(info.root, root);
        assert!(matches!(
            Self::call_at(
                &path,
                Request::OpenWorkspace {
                    request: "open".into(),
                    workspace: workspace.clone(),
                }
            )
            .await,
            Response::Workspace(_)
        ));
        let Response::Version(version) = Self::call_at(
            &path,
            Request::ObserveWorkspace {
                workspace: workspace.clone(),
            },
        )
        .await
        else {
            panic!("expected an observed version");
        };
        Self {
            core,
            started,
            path,
            server,
            workspace,
            snapshot: version.id,
            _temp: temp,
        }
    }

    fn submission(&self, command: Command) -> Request {
        Request::Submit {
            request: "submit".into(),
            workspace: self.workspace.clone(),
            snapshot: self.snapshot.clone(),
            command,
        }
    }

    async fn request(&self, request: Request) -> Client {
        let mut client = Client::connect(&self.path).await;
        client.send(&request).await;
        client
    }

    async fn call_at(path: &Path, request: Request) -> Response {
        let mut client = Client::connect(path).await;
        client.send(&request).await;
        client.read().await
    }

    async fn call(&self, request: Request) -> Response {
        Self::call_at(&self.path, request).await
    }

    fn started(&self) -> Started {
        tokio::task::block_in_place(|| self.started.recv_timeout(WAIT).unwrap())
    }

    async fn submit(&self) -> Started {
        let Response::Accepted(receipt) = self
            .call(self.submission(command(Mode::ReadOnly, Placement::Auto)))
            .await
        else {
            panic!("expected the durable job receipt");
        };
        let started = self.started();
        assert_eq!(started.job, receipt.accepted.id);
        started
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standalone_workspace_approval_from_fresh_registration() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    repo(&root);
    let core = ToryoCore::open(temp.path().join("management")).unwrap();
    let server = LocalServer::bind(core.clone(), owner()).unwrap();
    let path = server.socket_path().to_owned();
    let server = tokio::spawn(server.serve());
    let Response::Workspace(registered) = Fixture::call_at(
        &path,
        Request::RegisterWorkspace {
            request: "register".into(),
            root,
            settings: RunSettings {
                // Linux requires approval when the workspace opts into networking.
                allow_network: cfg!(target_os = "linux"),
                ..RunSettings::default()
            },
        },
    )
    .await
    else {
        panic!("expected a workspace receipt");
    };
    assert_eq!(registered.accepted.state, WorkspaceState::Closed);
    let workspace = registered.accepted.id;
    let open = Request::OpenWorkspace {
        request: "open".into(),
        workspace: workspace.clone(),
    };
    let inspect = |mode| Request::WorkspaceExecution {
        workspace: workspace.clone(),
        mode,
    };
    let approve = |request: &str, reviewed| Request::ApproveWeakIsolation {
        request: request.into(),
        workspace: workspace.clone(),
        reviewed,
    };
    let Response::WorkspaceExecution(read_only) =
        Fixture::call_at(&path, inspect(Mode::ReadOnly)).await
    else {
        panic!("expected the execution policy");
    };
    assert!(read_only.approval_required && !read_only.approved);
    if let Some(reason) = &read_only.policy.unavailable {
        assert_eq!(
            Fixture::call_at(&path, open).await,
            Response::Error(Error::SandboxUnavailableWithReason(reason.clone()))
        );
        assert_eq!(
            Fixture::call_at(&path, approve("approve", read_only.policy.clone())).await,
            Response::Error(Error::SandboxUnavailable)
        );
        let sandbox_required =
            cfg!(target_os = "macos") || std::env::var_os("TORYO_REQUIRE_BUBBLEWRAP").is_some();
        assert!(!sandbox_required, "A native sandbox is required: {reason}");
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
        return;
    }
    assert_eq!(
        Fixture::call_at(&path, open.clone()).await,
        Response::Error(Error::WorkspaceApprovalRequired(workspace.clone()))
    );
    let mut stale = read_only.policy.clone();
    stale.revision += 1;
    assert_eq!(
        Fixture::call_at(&path, approve("approve", stale)).await,
        Response::Error(Error::SandboxUnavailable)
    );

    let close = Request::CloseWorkspace {
        request: "close".into(),
        workspace: workspace.clone(),
    };
    let outsider = LocalServer::bind(core, "other-actor".into()).unwrap();
    let outsider_path = outsider.socket_path().to_owned();
    let outsider = tokio::spawn(outsider.serve());
    let grant = approve("approve", read_only.policy);
    for request in [inspect(Mode::ReadOnly), grant.clone(), close.clone()] {
        assert_eq!(
            Fixture::call_at(&outsider_path, request).await,
            Response::Error(Error::Forbidden)
        );
    }
    outsider.abort();
    assert!(outsider.await.unwrap_err().is_cancelled());

    let approved = Fixture::call_at(&path, grant.clone()).await;
    assert!(matches!(&approved, Response::Workspace(receipt)
        if receipt.accepted.state == WorkspaceState::Closed));
    assert_eq!(Fixture::call_at(&path, grant).await, approved);
    assert!(matches!(
        Fixture::call_at(&path, inspect(Mode::ReadOnly)).await,
        Response::WorkspaceExecution(execution) if execution.approved
    ));
    assert!(matches!(
        Fixture::call_at(&path, open).await,
        Response::Workspace(_)
    ));

    let Response::WorkspaceExecution(writable) =
        Fixture::call_at(&path, inspect(Mode::Writable)).await
    else {
        panic!("expected the writable execution policy");
    };
    assert!(writable.approval_required && !writable.approved);
    let grant_write = approve("approve-write", writable.policy);
    assert_eq!(
        Fixture::call_at(&path, grant_write.clone()).await,
        Response::Error(Error::WorkspaceBusy)
    );

    let Response::Version(version) = Fixture::call_at(
        &path,
        Request::ObserveWorkspace {
            workspace: workspace.clone(),
        },
    )
    .await
    else {
        panic!("expected an observed version");
    };
    let submit = |mode| {
        let mut cmd = command(mode, Placement::Auto);
        cmd.argv = vec!["/bin/cat".into(), "source.txt".into()];
        Request::Submit {
            request: "submit".into(),
            workspace: workspace.clone(),
            snapshot: version.id.clone(),
            command: cmd,
        }
    };
    assert_eq!(
        Fixture::call_at(&path, submit(Mode::Writable)).await,
        Response::Error(Error::SandboxUnavailable)
    );
    let Response::Accepted(receipt) = Fixture::call_at(&path, submit(Mode::ReadOnly)).await else {
        panic!("expected the durable job receipt");
    };
    let Response::Result(result) = Fixture::call_at(
        &path,
        Request::Result {
            job: receipt.accepted.id,
        },
    )
    .await
    else {
        panic!("expected a job result");
    };
    assert_eq!(result.end, JobEnd::Exit(0));
    let execution = result.execution.expect("expected applied execution policy");
    #[cfg(target_os = "macos")]
    assert_eq!(execution.runner, "macos-seatbelt");
    #[cfg(target_os = "linux")]
    assert_eq!(execution.runner, "bubblewrap");

    assert!(matches!(
        Fixture::call_at(&path, close).await,
        Response::Workspace(_)
    ));
    assert!(matches!(
        Fixture::call_at(&path, grant_write).await,
        Response::Workspace(_)
    ));
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

struct DispatchGate {
    runner: Controlled,
    checks_before_pause: Arc<Mutex<usize>>,
    paused: mpsc::Sender<()>,
    resume: Mutex<mpsc::Receiver<()>>,
}

impl Runner for DispatchGate {
    fn name(&self) -> &'static str {
        self.runner.name()
    }

    fn isolation(&self) -> IsolationCapabilities {
        self.runner.isolation()
    }

    fn controls(&self, _: Mode) -> Vec<ControlReport> {
        let pause = {
            let mut checks = self.checks_before_pause.lock().unwrap();
            let pause = *checks == 1;
            *checks = checks.saturating_sub(1);
            pause
        };
        if pause {
            self.paused.send(()).unwrap();
            // Dropping the sender also releases dispatch if a test assertion fails.
            let _ = self.resume.lock().unwrap().recv();
        }
        Vec::new()
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        self.runner.run(context)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn durable_receipt_arrives_while_dispatch_is_blocked() {
    for socket in [false, true] {
        let checks_before_pause = Arc::new(Mutex::new(0));
        let (paused, dispatch_entered) = mpsc::channel();
        let (release_dispatch, resume) = mpsc::channel();
        let fixture = Fixture::with_runner(|runner| {
            Arc::new(DispatchGate {
                runner,
                checks_before_pause: checks_before_pause.clone(),
                paused,
                resume: Mutex::new(resume),
            })
        })
        .await;
        let session = CommandSession::new(fixture.core.clone(), owner());
        // The first check validates acceptance. The second is dispatch revalidation.
        *checks_before_pause.lock().unwrap() = 2;
        let cmd = command(Mode::ReadOnly, Placement::Auto);
        let receipt = async {
            if socket {
                let Response::Accepted(receipt) = fixture.call(fixture.submission(cmd)).await
                else {
                    panic!("expected the durable job receipt");
                };
                receipt
            } else {
                session
                    .submit(
                        "submit".into(),
                        fixture.workspace.clone(),
                        fixture.snapshot.clone(),
                        cmd,
                    )
                    .await
                    .unwrap()
            }
        };
        let (paused, receipt) = tokio::join!(
            tokio::task::spawn_blocking(move || dispatch_entered.recv_timeout(WAIT)),
            tokio::time::timeout(WAIT, receipt)
        );
        paused
            .unwrap()
            .expect("dispatch did not reach revalidation");
        let receipt = receipt.expect("dispatch must not hold back the acceptance receipt");
        assert_eq!(receipt.accepted.state, JobState::Queued);
        assert!(matches!(
            fixture.started.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        release_dispatch.send(()).unwrap();

        let started = fixture.started();
        let job = receipt.accepted.id;
        assert_eq!(started.job, job);
        started.finish.send(RunOutcome::Exit(0)).unwrap();
        assert_eq!(
            tokio::time::timeout(WAIT, session.result(job))
                .await
                .unwrap()
                .unwrap()
                .end,
            JobEnd::Exit(0)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_key_retry_after_disconnect_executes_once() {
    let fixture = Fixture::new().await;
    let command = command(Mode::ReadOnly, Placement::Auto);
    let request = fixture.submission(command.clone());
    let first = fixture.request(request.clone()).await;
    let started = fixture.started();
    // The runner only starts after the receipt is committed. Discard the unread reply.
    drop(first);

    let Response::Accepted(retry) = fixture.call(request).await else {
        panic!("expected the original receipt on retry");
    };
    assert_eq!(retry.accepted.id, started.job);
    assert_eq!(retry.accepted.state, JobState::Queued);
    let mut different = command;
    different.timeout += 1;
    assert_eq!(
        fixture.call(fixture.submission(different)).await,
        Response::Error(Error::RequestConflict),
    );

    started.finish.send(RunOutcome::Exit(0)).unwrap();
    let Response::Result(result) = fixture.call(Request::Result { job: started.job }).await else {
        panic!("expected a result");
    };
    assert_eq!(result.end, JobEnd::Exit(0));
    assert_eq!(
        tokio::task::block_in_place(|| fixture.started.recv_timeout(Duration::from_millis(100)))
            .err(),
        Some(mpsc::RecvTimeoutError::Timeout),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reauthentication_reattaches_and_resumes_after_cursor() {
    let fixture = Fixture::new().await;
    let started = fixture.submit().await;
    let job = started.job.clone();
    let mut first = fixture
        .request(Request::Events {
            job: job.clone(),
            after: None,
        })
        .await;
    let queued = first.progress().await;
    let running = first.progress().await;
    assert_eq!(queued.job.state, JobState::Queued);
    assert_eq!(running.job.state, JobState::Running);
    assert_eq!(running.cursor.0, queued.cursor.0 + 1);
    drop(first);

    let outsider = LocalServer::bind(fixture.core.clone(), "other-actor".into()).unwrap();
    let outsider_path = outsider.socket_path().to_owned();
    let unauthorized = tokio::spawn(outsider.serve());
    assert_eq!(
        Fixture::call_at(
            &outsider_path,
            Request::Events {
                job: job.clone(),
                after: Some(running.cursor)
            }
        )
        .await,
        Response::Error(Error::Forbidden),
    );
    unauthorized.abort();
    assert!(unauthorized.await.unwrap_err().is_cancelled());

    let session = CommandSession::new(fixture.core.clone(), owner());
    let mut waiter = fixture.request(Request::Result { job: job.clone() }).await;
    started.finish.send(RunOutcome::Exit(0)).unwrap();
    let result = session.result(job.clone()).await.unwrap();
    assert_eq!(waiter.read().await, Response::Result(result));

    // Completion occurred with no subscriber connected. A fresh connection authenticates
    // again and obtains exactly the committed progress after the last processed cursor.
    let mut resumed = fixture
        .request(Request::Events {
            job: job.clone(),
            after: Some(running.cursor),
        })
        .await;
    let terminal = resumed.progress().await;
    assert_eq!(terminal.job.state, JobState::Succeeded);
    assert_eq!(terminal.cursor.0, running.cursor.0 + 1);
    assert_eq!(resumed.read().await, Response::End);
    assert_eq!(session.status(job).await.unwrap(), terminal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_racing_completion_publishes_one_terminal_result() {
    let fixture = Fixture::new().await;
    let started = fixture.submit().await;
    let job = started.job.clone();
    let mut events = fixture
        .request(Request::Events {
            job: job.clone(),
            after: None,
        })
        .await;
    assert_eq!(events.progress().await.job.state, JobState::Queued);
    let running = events.progress().await;
    assert_eq!(running.job.state, JobState::Running);

    let mut cancel = Client::connect(&fixture.path).await;
    let request = Request::Cancel {
        request: "cancel".into(),
        job: job.clone(),
    };
    let race = tokio::sync::Barrier::new(2);
    let (accepted, ()) = tokio::join!(
        async {
            race.wait().await;
            cancel.send(&request).await;
            cancel.read().await
        },
        async {
            race.wait().await;
            started.finish.send(RunOutcome::Exit(0)).unwrap();
        },
    );
    let Response::Accepted(receipt) = &accepted else {
        panic!("expected a cancellation receipt");
    };
    let expected = match receipt.accepted.state {
        JobState::Cancelling => (JobState::Cancelled, JobEnd::Cancelled),
        JobState::Succeeded => (JobState::Succeeded, JobEnd::Exit(0)),
        state => panic!("unexpected cancellation receipt state: {state:?}"),
    };

    let mut event = events.progress().await;
    assert_eq!(event.cursor.0, running.cursor.0 + 1);
    if receipt.accepted.state == JobState::Cancelling {
        assert_eq!(event.job.state, JobState::Cancelling);
        let cancelling = event;
        event = events.progress().await;
        assert_eq!(event.cursor.0, cancelling.cursor.0 + 1);
    }
    assert_eq!(event.job.state, expected.0);
    assert_eq!(events.read().await, Response::End);

    let result = fixture.call(Request::Result { job: job.clone() }).await;
    assert!(matches!(&result, Response::Result(result) if result.end == expected.1));
    assert_eq!(fixture.call(request).await, accepted);
    assert_eq!(
        fixture.call(Request::Result { job: job.clone() }).await,
        result
    );
    assert_eq!(
        fixture
            .call(Request::Events {
                job,
                after: Some(event.cursor)
            })
            .await,
        Response::End,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_work_owner_routes_snapshot_live_command_logs() {
    use toryo_core::{client::Endpoint, local::AgentCall};

    let fixture = Fixture::new().await;
    let started = fixture.submit().await;
    let job = started.job.clone();
    let directory = fs::read_dir(fixture._temp.path().join("management/jobs"))
        .unwrap().next().unwrap().unwrap().path();
    for stream in ["stdout", "stderr"] {
        use std::io::Write;
        fs::OpenOptions::new().append(true).open(directory.join(stream)).unwrap()
            .write_all(b"\n").unwrap();
    }
    let mut api = LocalServer::bind(fixture.core.clone(), owner()).unwrap();
    let endpoint = Endpoint::Unix(api.socket_path().to_owned());
    let key = api.enable_agent_access().unwrap().to_owned();
    let api = tokio::spawn(api.serve());

    assert_eq!(
        endpoint.agent_call(&key, AgentCall::RunningJobs { job: None }).await.unwrap(),
        Response::RunningJobs(vec![job.clone()]),
    );
    assert!(endpoint.agent_call("invalid-key", AgentCall::RunningJobs { job: None }).await.is_err());
    let Response::WorkActivityHead(head) = endpoint.agent_call(
        &key, AgentCall::WorkActivityHead { job: job.clone() },
    ).await.unwrap() else {
        panic!("expected live activity head");
    };
    assert_eq!(head.state, JobState::Running);
    assert_eq!(head.context["argv"][0], "controlled");
    let Response::WorkActivityPage(page) = endpoint.agent_call(&key, AgentCall::WorkActivityPage {
        job: job.clone(), after: None, through: head.through,
    }).await.unwrap() else {
        panic!("expected live activity page");
    };
    assert!(page.through.at(head.through));
    assert_eq!(page.records[0]["output"], "original\n");
    assert_eq!(page.records[1]["output"], "runner stderr\n");
    let expiry = || endpoint.agent_call(&key, AgentCall::WorkActivityExpiry { jobs: vec![job.clone()] });
    assert_eq!(expiry().await.unwrap(), Response::WorkActivityExpiry(Default::default()));
    started.finish.send(RunOutcome::Exit(0)).unwrap();
    tokio::task::block_in_place(|| result(&fixture.core, &job));
    let Response::WorkActivityExpiry(deadlines) = expiry().await.unwrap() else {
        panic!("expected a completed activity deadline");
    };
    assert_eq!(deadlines.len(), 1);
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
    let week = 7 * 24 * 60 * 60 * 1000;
    assert!((now + week - 10_000..=now + week).contains(&deadlines[&job].0));
    api.abort();
}
