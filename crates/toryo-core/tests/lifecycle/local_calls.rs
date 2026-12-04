use super::*;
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
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        repo(&root);
        let (core, started) = core(&temp.path().join("management"));
        let server = LocalServer::bind(core.clone(), owner()).unwrap();
        let path = server.socket_path().to_owned();
        let server = tokio::spawn(server.serve());
        let Response::Workspace(receipt) = Self::call_at(
            &path,
            Request::RegisterWorkspace {
                request: "register".into(),
                root,
                settings: RunSettings::default(),
            },
        )
        .await
        else {
            panic!("expected a workspace receipt");
        };
        let workspace = receipt.accepted.id;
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
