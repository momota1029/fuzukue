use super::model::{History, State};
use super::*;
use fuzukue_server_protocol::{research_desk::ResearchEvent, Event, EventBody as E, WorkerReport};
use std::io::{BufRead, BufReader, Write};

fn event(cursor: u64, body: E) -> ResearchEvent {
    ResearchEvent {
        handoff_cursor: 1,
        revision: 2,
        turn_cursor: 1,
        job_id: None,
        event: Event { cursor, body },
    }
}
fn start() -> ResearchEvent {
    event(
        1,
        E::UserMessage {
            client_request_id: "sent".into(),
            text: "same".into(),
            attachments: vec![],
            regenerates: None,
        },
    )
}
fn finish(cursor: u64, outcome: &str) -> ResearchEvent {
    event(
        cursor,
        E::TurnFinished {
            outcome: outcome.into(),
        },
    )
}

#[test]
fn only_the_original_request_revision_and_cursor_confirm_a_post() {
    let mut history = History::default();
    history.append(vec![start()]);
    let post = Post {
        manuscript: false,
        id: "sent".into(),
        revision: 2,
        text: "same".into(),
        accepted: None,
    };
    assert!(history.confirms(&post));
    let mut unexpected = start();
    if let E::UserMessage { attachments, .. } = &mut unexpected.event.body {
        attachments.push(fuzukue_server_protocol::Attachment {
            id: "extra".into(),
            thread_id: "one".into(),
            name: "extra.tex".into(),
            media_type: "text/plain".into(),
            size: 1,
            uploaded_at: 0,
        });
    }
    let mut other = History::default();
    other.append(vec![unexpected]);
    assert!(!other.confirms(&post));
    assert!(!history.confirms(&Post {
        text: "unreviewed".into(),
        ..post.clone()
    }));
    assert!(!history.confirms(&Post {
        id: "different".into(),
        ..post.clone()
    }));
    assert!(!history.confirms(&Post {
        revision: 3,
        ..post.clone()
    }));
    assert!(!history.confirms(&Post {
        accepted: Some(9),
        ..post.clone()
    }));
    assert!(history.confirms(&Post {
        accepted: Some(1),
        ..post
    }));
}

#[test]
fn two_workers_can_outlive_a_reply_and_finish_independently() {
    let mut h = History::default();
    let status = |cursor, job: &str, state: &str| {
        event(
            cursor,
            E::WorkerStatus {
                job_id: job.into(),
                workspace: "fixture".into(),
                status: state.into(),
                title: None,
                model: None,
            },
        )
    };
    h.append(vec![
        start(),
        status(2, "a", "running"),
        status(3, "b", "queued"),
        finish(4, "completed"),
    ]);
    assert_eq!(h.posts[&1].state(), State::Running);
    let milestone = event(
        8,
        E::Progress {
            text: "".into(),
            worker_report: Some(WorkerReport::Milestone {
                job_id: "a".into(),
                event_id: "step".into(),
                message: "Matched".into(),
                step: Some(2),
                total: Some(4),
            }),
        },
    );
    h.append(vec![
        milestone.clone(),
        milestone,
        status(9, "a", "completed"),
        event(
            11,
            E::ResultLinked {
                job_id: "not-a-local-result".into(),
                toryo_host: "fixture".into(),
                result_id: "right".into(),
            },
        ),
    ]);
    assert_eq!(h.posts[&1].state(), State::Accepted);
    assert_eq!(h.posts[&1].results, [(11, "right".into())]);
    assert_eq!(h.posts[&1].milestones, ["2/4   Matched"]);
    h.append(vec![status(12, "b", "stale")]);
    assert_eq!(h.posts[&1].state(), State::Stale);
    h.append(vec![status(13, "b", "unreported")]);
    assert_eq!(h.posts[&1].state(), State::Unknown);
    h.append(vec![status(14, "b", "failed")]);
    assert_eq!(h.posts[&1].state(), State::Failed);
}

#[test]
fn prompts_clear_and_completion_requires_a_turn_receipt() {
    let mut h = History::default();
    h.append(vec![
        start(),
        event(
            2,
            E::Approval {
                prompt_id: "ask".into(),
                text: "Proceed?".into(),
            },
        ),
    ]);
    assert_eq!(h.posts[&1].state(), State::Waiting);
    h.append(vec![
        event(
            3,
            E::ApprovalDecided {
                prompt_id: "ask".into(),
                approved: true,
            },
        ),
        event(
            4,
            E::ReplyDelta {
                text: "OK".into(),
                document_edit: None,
            },
        ),
    ]);
    assert_eq!(h.posts[&1].state(), State::Running);
    h.append(vec![finish(5, "completed")]);
    assert_eq!(h.posts[&1].state(), State::Complete);
    assert_eq!(h.posts[&1].brief(), "OK");
    let old = Some(Instant::now() - Duration::from_secs(16));
    assert_eq!(Connection::Ready.at(old), Connection::Stale);
    assert_eq!(Connection::Disconnected.at(old), Connection::Disconnected);
    assert_eq!(Connection::Unknown.at(old), Connection::Unknown);
}

#[test]
fn offline_draft_and_frozen_send_are_scoped_and_do_not_overwrite_another_window() {
    let root = tempfile::tempdir().unwrap();
    let address = "127.0.0.1:9".parse().unwrap();
    let (mut storage, mut local) = Storage::open(root.path(), address, "one");
    let (mut second, _) = Storage::open(root.path(), address, "one");
    local.draft = Some(Draft {
        id: "key".into(),
        revision: 4,
        text: "new".into(),
        points: "private".into(),
        sources: None,
        reviews: vec![],
    });
    local.pending.insert(
        "key".into(),
        Post {
            manuscript: true,
            id: "retry".into(),
            revision: 1,
            text: "frozen".into(),
            accepted: None,
        },
    );
    storage.save(&local).unwrap();
    assert!(second.save(&Local::default()).is_err());
    let restored = Storage::open(root.path(), address, "one").1;
    let retry = &restored.pending["key"];
    assert!(retry.manuscript);
    assert_eq!(
        serde_json::to_value(retry.action("key")).unwrap(),
        serde_json::json!({
            "kind": "post", "question_id": "key", "expected_revision": 1,
            "client_request_id": "retry", "text": "frozen"
        })
    );
    let legacy: Post = serde_json::from_value(serde_json::json!({
        "id": "plain", "revision": 1, "text": "question", "accepted": null
    }))
    .unwrap();
    assert!(!legacy.manuscript);
    assert_eq!(Storage::open(root.path(), address, "one").1, local);
    assert_eq!(
        Storage::open(root.path(), address, "two").1,
        Local::default()
    );
    assert_eq!(
        Storage::open(root.path(), "127.0.0.1:8".parse().unwrap(), "one").1,
        Local::default()
    );
}

#[test]
fn reconnect_negotiates_again_and_an_old_server_receives_no_desk_operation() {
    use fuzukue_server_protocol::negotiation::{Hello, RESEARCH_DESK};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let peer = std::thread::spawn(move || {
        for round in 0..5 {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut io = BufReader::new(stream);
            let mut line = String::new();
            io.read_line(&mut line).unwrap();
            let Request::Hello { offer } = serde_json::from_str(&line).unwrap() else {
                panic!()
            };
            let mut send = |response| {
                writeln!(
                    io.get_mut(),
                    "{}",
                    serde_json::to_string(&response).unwrap()
                )
                .unwrap()
            };
            if round == 0 || round == 4 {
                send(Response::Error {
                    code: "invalid_request".into(),
                    message: "legacy".into(),
                });
                line.clear();
                assert_eq!(io.read_line(&mut line).unwrap(), 0);
                continue;
            }
            let ack = Hello::local(&[RESEARCH_DESK]).negotiate(&offer).unwrap();
            assert!(ack.supports(RESEARCH_DESK));
            send(Response::HelloAck { ack });
            line.clear();
            if round == 3 {
                assert_eq!(io.read_line(&mut line).unwrap(), 0);
                continue;
            }
            io.read_line(&mut line).unwrap();
            assert!(matches!(
                serde_json::from_str::<Request>(&line).unwrap(),
                Request::ResearchDesk {
                    action: ResearchAction::List { after: None },
                    ..
                }
            ));
            if round == 1 {
                continue;
            }
            let response = Response::ResearchQuestions {
                thread_id: "one".into(),
                questions: vec![],
                has_more: false,
            };
            writeln!(
                io.get_mut(),
                "{}",
                serde_json::to_string(&response).unwrap()
            )
            .unwrap();
        }
    });
    let fetch = || smol::block_on(transport::read(address, "one", HashMap::new()));
    assert!(matches!(fetch(), Err(Connection::Unsupported)));
    assert!(matches!(fetch(), Err(Connection::Disconnected)));
    assert!(fetch().unwrap().is_empty());
    assert!(matches!(smol::block_on(transport::overview_stream(address)), Err(Connection::Unsupported)));
    // Plan drafts use the existing question transport, even after reconnect.
    let action = ResearchAction::Post {
        question_id: "plan-draft".into(),
        expected_revision: 1,
        client_request_id: "synthetic-request".into(),
        text: "Draft a plan".into(),
        attachment_ids: vec![],
    };
    assert!(matches!(smol::block_on(transport::write(address, "one", action)), Err(Connection::Unsupported)));
    peer.join().unwrap();
}

#[test]
fn reconnect_replays_late_evidence_for_the_original_post_and_preserves_edits() {
    let root = tempfile::tempdir().unwrap();
    let (storage, local) = Storage::open(root.path(), "127.0.0.1:8".parse().unwrap(), "one");
    let mut b = Board {
        scroll: Default::default(),
        storage,
        local,
        connection: Connection::Disconnected,
        checked: None,
        entries: vec![],
        disk_error: false,
        read: None,
        writing: None,
        error: None,
        editor: None,
        preview: None,
        expanded: None,
        archived: false,
        pinned: None,
    };
    let mut later = start();
    later.handoff_cursor = 4;
    later.turn_cursor = 4;
    later.event.cursor = 4;
    later.revision = 3;
    if let E::UserMessage { text, .. } = &mut later.event.body {
        *text = "Changed question".into();
    }
    let question = ResearchQuestion {
        question_id: "q".into(),
        revision: 4,
        latest_cursor: 7,
        content: QuestionContent {
            text: "Current question".into(),
            sources: vec![],
            archived: true,
            reviewed_through: 2,
            open_points: vec!["From another device".into()],
        },
    };
    b.local.draft = Some(Draft {
        id: "q".into(),
        revision: 3,
        text: "Changed question".into(),
        points: "Private edit".into(),
        sources: Some(vec![]),
        reviews: vec![],
    });
    let report = event(
        6,
        E::Progress {
            text: "Unrelated progress".into(),
            worker_report: Some(WorkerReport::Outcome {
                job_id: "worker".into(),
                outcome: "succeeded".into(),
                summary: "Report".into(),
                reason: None,
                evidence: vec![fuzukue_server_protocol::WorkerEvidence {
                    kind: "file".into(),
                    id: "log".into(),
                }],
            }),
        },
    );
    let result = event(
        7,
        E::ResultLinked {
            job_id: "remote".into(),
            toryo_host: "fixture".into(),
            result_id: "right".into(),
        },
    );
    for _ in 0..2 {
        b.connection = Connection::Disconnected;
        b.install(vec![transport::Update {
            question: question.clone(),
            reset: true,
            events: vec![
                start(),
                finish(2, "completed"),
                later.clone(),
                report.clone(),
                result.clone(),
            ],
        }]);
        let e = b.entry("q").unwrap();
        let posts = e.by_activity();
        assert_eq!(posts[0].0, 1);
        assert_eq!(posts[0].1.text, "same");
        assert_eq!(posts[0].1.results, [(7, "right".into())]);
        assert_eq!(posts[0].1.outcomes.len(), 1);
        assert_eq!(posts[0].1.outcomes[0].evidence[0].id, "log");
        assert_eq!(posts[1].1.text, "Changed question");
        assert!(posts[1].1.results.is_empty());
        assert_eq!(
            serde_json::to_value(&e.question).unwrap(),
            serde_json::to_value(&question).unwrap()
        );
        assert_eq!(b.local.draft.as_ref().unwrap().points, "Private edit");
        assert_eq!(b.local.draft.as_ref().unwrap().revision, 3);
        assert_eq!(resume::Resume::default().entries("one", &b).len(), 1);
    }
    b.install(vec![]);
    assert!(b.entry("q").is_none());
    assert!(b.local.draft.is_some());
}
