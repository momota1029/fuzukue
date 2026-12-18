use super::*;
use fuzukue_server_protocol::{
    citations::EvidenceRole,
    research_desk::{QuestionContent, ResearchEvent, ResearchQuestion},
    CitationLiterature, CitationLocation, DocumentRange, Event,
};

#[test]
fn exact_unicode_bytes_are_not_search_terms() {
    let saved = "\u{feff}山\r\n山\\cite{x}".as_bytes();
    let source = Reference::new("chat", "doc", saved, span(8..11).unwrap()).unwrap();
    assert_eq!(source.utf8_selection(saved), Some("山"));
    assert_eq!(verify(&source, saved, false), Ok(()));
    assert_eq!(verify(&source, saved, true), Err(INVALID));
    assert_eq!(
        verify(&source, "\u{feff}山\r\n山\\cite{y}".as_bytes(), false),
        Err(CHANGED)
    );
    for range in [9..11, 8..10, 8..99] {
        let mut json = serde_json::to_value(&source).unwrap();
        json["location"]["bytes"] = serde_json::json!([range.start, range.end]);
        let invalid = serde_json::from_value(json).unwrap();
        assert_eq!(verify(&invalid, saved, false), Err(INVALID));
    }
    assert!(span(7..7).is_none());
}

#[test]
fn pdf_page_and_area_are_one_based_and_do_not_clamp_or_widen() {
    let rect = NormRect {
        x: 0.125,
        y: 0.25,
        w: 0.75,
        h: 0.5,
    };
    let location = pdf_location(3, Some(rect)).unwrap();
    assert_eq!(pdf_target(&location, 4), Ok((3, Some(rect))));
    assert_eq!(pdf_target(&location, 3), Err(INVALID));
    assert_eq!(
        serde_json::to_value(&location).unwrap(),
        serde_json::json!({
            "kind":"pdf_region", "page":4, "bounds":[0.125,0.25,0.875,0.75]
        })
    );
    assert_eq!(
        pdf_target(&pdf_location(0, None).unwrap(), 1),
        Ok((0, None))
    );
    assert!(pdf_location(0, Some(NormRect { w: 0., ..rect })).is_none());
    assert!(pdf_location(0, Some(NormRect { y: 0.9, ..rect })).is_none());
    assert!(pdf_location(usize::MAX, None).is_none());
}

fn question(source: Reference, cursor: u64) -> Response {
    Response::ResearchQuestion {
        thread_id: "thread".into(),
        question: ResearchQuestion {
            question_id: "q".into(),
            revision: 3,
            latest_cursor: cursor,
            content: QuestionContent {
                text: "Same message".into(),
                open_points: vec![],
                sources: vec![source],
                archived: false,
                reviewed_through: 0,
            },
        },
        events: vec![ResearchEvent {
            handoff_cursor: cursor,
            turn_cursor: cursor,
            revision: 1,
            job_id: None,
            event: Event {
                cursor,
                body: EventBody::UserMessage {
                    text: "Same message".into(),
                    client_request_id: "sent".into(),
                    attachments: vec![],
                    regenerates: None,
                },
            },
        }],
        has_more: false,
    }
}

#[test]
fn require_current_membership_scope_and_exact_handoff_before_document_lookup() {
    let source = Reference::new("thread", "doc", b"abc", span(0..1).unwrap()).unwrap();
    let link = Link {
        question: "q".into(),
        source: source.clone(),
        handoff: Some(7),
        review: None,
    };
    assert_eq!(link.check("thread", question(source.clone(), 7)), Ok(()));
    assert_eq!(
        link.check("other", question(source.clone(), 7)),
        Err(DENIED)
    );
    assert_eq!(
        link.check("thread", question(source.clone(), 8)),
        Err("research-source-unlinked")
    );
    let other = Reference::new("thread", "another", b"abc", span(0..1).unwrap()).unwrap();
    assert_eq!(
        link.check("thread", question(other, 7)),
        Err("research-source-unlinked")
    );
    for (code, reason) in [
        ("forbidden", DENIED),
        ("not_found", "research-source-missing"),
        ("ambiguous", AMBIGUOUS),
        ("toryo_unavailable", UNKNOWN),
        ("unsupported_capability", UNSUPPORTED),
    ] {
        assert_eq!(
            link.check(
                "thread",
                Response::Error {
                    code: code.into(),
                    message: String::new()
                }
            ),
            Err(reason)
        );
    }
    let legacy: crate::research::local::Local = serde_json::from_str(
        r#"{"draft":{"id":"q","revision":2,"text":"x","points":""},"pending":{}}"#,
    )
    .unwrap();
    assert!(legacy.draft.unwrap().sources.is_none());
}

#[test]
fn edition_warnings_use_only_a_unique_review_target() {
    let target = CitationLocation {
        file: "pool/item.toml".into(),
        line: 1,
        column: 1,
        revision: "snapshot".into(),
        range: DocumentRange { start: 0, end: 1 },
        listed: true,
        preview: String::new(),
    };
    let row = ReviewRow::Evidence {
        role: EvidenceRole::Supports,
        record: "item".into(),
        source: "article".into(),
        target: target.clone(),
        location: None,
        record_release: Some("v1".into()),
        source_release: Some("v2".into()),
        state: None,
        matched_by: None,
        cited_release: None,
        revision: "edge".into(),
    };
    let review = |rows| {
        Review::from_target(
            "root".into(),
            "key".into(),
            "main.bib".into(),
            &CitationLiterature {
                revision: "graph".into(),
                items: vec![],
                issues: vec![],
                next_offset: None,
                review_needed: rows,
            },
            &target,
        )
    };
    assert_eq!(
        review(vec![row.clone()]).comparison,
        "citations-release-differs"
    );
    assert!(review(vec![row.clone(), row]).releases.is_empty());
    assert_eq!(review(vec![]).comparison, "citations-release-unknown");
}

#[test]
fn next_visit_rechecks_question_and_file_even_after_a_success() {
    use fuzukue_server_protocol::{
        negotiation::{Hello, RESEARCH_DESK},
        Document, DocumentLocator, DocumentSnapshot,
    };
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::Arc,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let source = Reference::new("thread", "doc", b"abc", span(0..1).unwrap()).unwrap();
    let link = Link {
        question: "q".into(),
        handoff: Some(7),
        source: source.clone(),
        review: None,
    };
    let peer = std::thread::spawn(move || {
        // Close after every command, including poolable lookups. Only a new
        // document read may establish access, even to identical bytes.
        for (first, code) in [
            (0, "ok"),
            (0, "forbidden"),
            (0, "not_found"),
            (1, "ok"),
            (1, "ok"),
            (1, "ok"),
            (1, "forbidden"),
        ] {
            for step in first..3 {
                let mut socket = BufReader::new(listener.accept().unwrap().0);
                let mut line = String::new();
                socket.read_line(&mut line).unwrap();
                let Request::Hello { offer } = serde_json::from_str(&line).unwrap() else {
                    panic!()
                };
                let ack = Hello::local(&[RESEARCH_DESK]).negotiate(&offer).unwrap();
                writeln!(
                    socket.get_mut(),
                    "{}",
                    serde_json::to_string(&Response::HelloAck { ack }).unwrap()
                )
                .unwrap();
                line.clear();
                socket.read_line(&mut line).unwrap();
                let response = match (step, serde_json::from_str::<Request>(&line).unwrap()) {
                    (
                        0,
                        Request::ResearchDesk {
                            thread_id,
                            action:
                                ResearchAction::Get {
                                    question_id,
                                    after: 6,
                                },
                        },
                    ) if thread_id == "thread" && question_id == "q" => question(source.clone(), 7),
                    (1, Request::GetDocument { document_id }) if document_id == "doc" => {
                        Response::Document {
                            document: Document {
                                id: document_id,
                                display_name: "Test".into(),
                                parent: None,
                                locator: DocumentLocator {
                                    toryo_id: "test".into(),
                                    root_id: "root".into(),
                                    relative_path: "file.tex".into(),
                                },
                            },
                        }
                    }
                    (2, Request::ReadDocument { document_id }) if document_id == "doc" => {
                        if code == "ok" {
                            Response::DocumentRead {
                                document_id,
                                snapshot: DocumentSnapshot::new("abc".into()),
                            }
                        } else {
                            Response::Error {
                                code: code.into(),
                                message: String::new(),
                            }
                        }
                    }
                    _ => panic!("unexpected request"),
                };
                writeln!(
                    socket.get_mut(),
                    "{}",
                    serde_json::to_string(&response).unwrap()
                )
                .unwrap();
            }
        }
    });
    let visit = || {
        smol::block_on(read(
            address,
            Locale::JAPANESE,
            SvgRenderer::new(Arc::new(())),
            "thread",
            "doc",
            None,
            Some(&link),
            None,
        ))
    };
    assert!(visit().is_ok());
    assert!(matches!(visit(), Err(DENIED)));
    assert!(matches!(visit(), Err("research-source-missing")));
    // The manuscript uses the same resolver before creation and before
    // posting. Unsaved text has no saved span but still requires access.
    let check = |thread: &str, revision: &str, selections: &[(Reference, &str)]| {
        let file = DocumentFile {
            id: "doc".into(),
            locator: DocumentLocator {
                toryo_id: "test".into(),
                root_id: "root".into(),
                relative_path: "file.tex".into(),
            },
        };
        smol::block_on(check_manuscript(
            address,
            Locale::JAPANESE,
            SvgRenderer::new(Arc::new(())),
            thread,
            &[(file, revision.to_owned())],
            selections,
        ))
    };
    let reference = &link.source;
    let revision = reference.sha256();
    let valid = [(reference.clone(), "a")];
    assert_eq!(check("other", revision, &valid), Err(DENIED));
    assert_eq!(check("thread", revision, &valid), Ok(()));
    assert_eq!(
        check("thread", revision, &[(reference.clone(), "b")]),
        Err(CHANGED)
    );
    assert_eq!(check("thread", "changed", &[]), Err(CHANGED));
    assert_eq!(check("thread", revision, &[]), Err(DENIED));
    peer.join().unwrap();
}
