use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_server_protocol::{negotiation::*, *};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::json;

fn round_trip<T: Serialize + DeserializeOwned>(value: T) -> T {
    let mut line = serde_json::to_vec(&value).unwrap();
    line.push(b'\n');
    assert!(line.len() <= DOCUMENT_FRAME_BYTES);
    let decoded = serde_json::from_slice(&line).unwrap();
    assert!(serde_json::to_vec(&decoded).unwrap() == line[..line.len() - 1]);
    decoded
}

#[test]
fn escaped_text_pairs_fit_even_at_the_encoding_transition() {
    let id = "d".repeat(64);
    for bytes in [
        LEGACY_DOCUMENT_BYTES - 1,
        LEGACY_DOCUMENT_BYTES,
        LEGACY_DOCUMENT_BYTES + 1,
        MAX_DOCUMENT_BYTES - 1,
        MAX_DOCUMENT_BYTES,
    ] {
        let base = DocumentSnapshot::new("\x01".repeat(bytes));
        assert!(base.is_valid());
        assert_eq!(
            json!(base)["text"].is_string(),
            bytes <= LEGACY_DOCUMENT_BYTES
        );
        let proposal = DocumentEditProposal {
            base_revision: base.revision.clone(),
            text: "\x02".repeat(bytes),
        };
        let edit = DocumentEditContext {
            base: base.clone(),
            selection: None,
        };
        let post = Request::PostDocumentEdit {
            document_id: id.clone(),
            client_request_id: id.clone(),
            route: DocumentRoute::Thread {
                thread_id: id.clone(),
            },
            text: "\x03".repeat(LEGACY_DOCUMENT_BYTES),
            edit: edit.clone(),
        };
        assert_eq!(
            post.writing_capability(),
            (bytes > LEGACY_DOCUMENT_BYTES).then_some(LARGE_DOCUMENTS)
        );
        round_trip(post);
        round_trip(Request::WriteDocument {
            document_id: id.clone(),
            operation_id: id.clone(),
            expected_revision: base.revision.clone(),
            text: proposal.text.clone(),
        });
        round_trip(Response::DocumentEditProposal {
            document_id: id.clone(),
            edit,
            proposal: proposal.clone(),
        });
        let Request::PreviewDocumentEdit {
            base: decoded,
            proposal: proposed,
            ..
        } = round_trip(Request::PreviewDocumentEdit {
            document_id: id.clone(),
            base: base.clone(),
            proposal: proposal.clone(),
        })
        else {
            unreachable!()
        };
        assert!(decoded == base && proposed == proposal);
        let current = DocumentSnapshot::new("\x04".repeat(bytes));
        let preview = preview_document_edit(&base, &proposal, &current).unwrap();
        assert!(
            preview.text == current.text && preview.conflicts[0].proposed_text == proposal.text
        );
        round_trip(Response::DocumentEditPreview {
            document_id: id.clone(),
            preview,
        });
        let conflict = DocumentWriteOutcome::RevisionChanged {
            current_revision: current.revision,
            latest: Some(current.text),
        };
        round_trip(Response::DocumentWrite {
            document_id: id.clone(),
            operation_id: id.clone(),
            outcome: conflict.clone(),
        });
        let peer = Hello::local(&[]).with_writing();
        let old = Hello::local(&[DOCUMENT_CONFLICT_SNAPSHOT]);
        let writing = peer.negotiate(&old).unwrap().writing();
        assert_eq!(writing.document_limit(), LEGACY_DOCUMENT_BYTES);
        assert_eq!(
            conflict.clone().for_peer(writing) == conflict,
            bytes <= LEGACY_DOCUMENT_BYTES
        );
        assert!(
            conflict
                .clone()
                .for_peer(peer.negotiate(&peer).unwrap().writing())
                == conflict
        );
    }
}

#[test]
fn encoded_bytes_are_checked_before_use() {
    let snapshot = DocumentSnapshot::new("日本語📖\\\"\r\n".repeat(10_000));
    assert!(round_trip(snapshot.clone()) == snapshot);
    let mut value = json!(snapshot);
    for bad in [
        json!({"utf8_base64":"!!"}),
        json!({"utf8_base64":STANDARD.encode([0xff])}),
        json!({"utf8_base64":STANDARD.encode(vec![1; MAX_DOCUMENT_BYTES + 1])}),
        json!({"utf8_base64":"YQ==","extra":1}),
    ] {
        value["text"] = bad;
        assert!(serde_json::from_value::<DocumentSnapshot>(value.clone()).is_err());
    }
    for text in ["\0", "tampered"] {
        value["text"] = json!({"utf8_base64":STANDARD.encode(text)});
        assert!(!serde_json::from_value::<DocumentSnapshot>(value.clone())
            .unwrap()
            .is_valid());
    }
    assert!(!valid_document_text(
        &"あ".repeat(MAX_DOCUMENT_BYTES / 3 + 1)
    ));
}

#[test]
fn oversized_merge_withholds_the_proposal_without_losing_either_version() {
    let base = DocumentSnapshot::new("abc\nmiddle\nxyz\n".into());
    let extra = "あ".repeat(MAX_DOCUMENT_BYTES / 4);
    let current = DocumentSnapshot::new(format!("{extra}{}", base.text));
    let proposal = DocumentEditProposal {
        base_revision: base.revision.clone(),
        text: format!("{}{extra}", base.text),
    };
    let preview = preview_document_edit(&base, &proposal, &current).unwrap();
    assert!(preview.text == current.text);
    assert_eq!(preview.conflicts.len(), 1);
    assert!(preview.conflicts[0].proposed_text == proposal.text);
    round_trip(preview);
}

#[test]
fn many_escaped_conflicts_remain_bounded_and_lossless() {
    let base = DocumentSnapshot::new("a\nb\nc\n".into());
    let current = DocumentSnapshot::new("d\nb\ne\n".into());
    let block = "\x01".repeat(100_000);
    let proposal = DocumentEditProposal {
        base_revision: base.revision.clone(),
        text: format!("{block}\nb\n{block}\n"),
    };
    let preview = round_trip(preview_document_edit(&base, &proposal, &current).unwrap());
    assert_eq!(preview.text, current.text);
    assert_eq!(preview.conflicts.len(), 1);
    assert!(preview.conflicts[0].proposed_text == proposal.text);
}
