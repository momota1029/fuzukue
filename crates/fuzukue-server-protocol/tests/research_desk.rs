use fuzukue_server_protocol::{
    negotiation::{Hello, LEGACY, PLAN_DISPATCH, RESEARCH_DESK},
    research_desk::ResearchAction,
    Request,
};
use serde_json::{json, Value};

#[test]
fn old_peers_keep_plain_chat_and_cannot_negotiate_implicit_handoffs() {
    let desk = Hello::local(&[RESEARCH_DESK]);
    let legacy = Hello {
        protocol_current: LEGACY,
        protocol_min: LEGACY,
        protocol_max: LEGACY,
        ..desk.clone()
    };
    for peer in [legacy, Hello::local(&[])] {
        assert!(!desk.negotiate(&peer).unwrap().supports(RESEARCH_DESK));
    }
    assert!(desk.negotiate(&desk).unwrap().supports(RESEARCH_DESK));
    let frame =
        json!({"op":"post_message","thread_id":"chat","client_request_id":"id","text":"ask"});
    let plain: Request = serde_json::from_value(frame.clone()).unwrap();
    assert!(matches!(&plain, Request::PostMessage { .. }));
    assert_eq!(serde_json::to_value(plain).unwrap(), frame);
}

#[test]
fn a_save_can_omit_sources_and_cannot_supply_evidence_or_authority() {
    let frame = json!({"op":"research_desk","thread_id":"chat","action":{
        "kind":"save","question_id":"abc","expected_revision":0,"content":{"text":"Why?"}
    }});
    let Request::ResearchDesk {
        action: ResearchAction::Save { content, .. },
        ..
    } = serde_json::from_value(frame.clone()).unwrap()
    else {
        panic!("expected a question")
    };
    assert!(content.sources.is_empty() && content.open_points.is_empty());
    assert_eq!(content.reviewed_through, 0);
    assert!(!content.archived);

    let decode = |v: Value| serde_json::from_str::<Request>(&v.to_string());
    for key in ["events", "result_id", "turn_cursor", "grant", "path"] {
        let mut injected = frame.clone();
        injected["action"]["content"][key] = json!("forged");
        assert!(decode(injected).is_err());
    }
    let mut sourced = frame;
    sourced["action"]["content"]["sources"] = json!([{
        "version":1,"scope":"chat","source":"s","sha256":"b".repeat(64),
        "location":{"kind":"pdf_page","page":1}
    }]);
    assert!(decode(sourced.clone()).is_ok());
    sourced["action"]["content"]["sources"][0]["location"]["page"] = 0.into();
    assert!(decode(sourced).is_err());
}

#[test]
fn handoff_never_falls_back_to_a_plain_post() {
    let frame = json!({"op":"research_desk","thread_id":"chat","action":{
        "kind":"post","question_id":"q","expected_revision":1,"client_request_id":"id","text":"send"
    }});
    let post: Request = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(post).unwrap(), frame);
    for required in [
        "question_id",
        "expected_revision",
        "client_request_id",
        "text",
    ] {
        let mut incomplete = frame.clone();
        incomplete["action"]
            .as_object_mut()
            .unwrap()
            .remove(required);
        assert!(serde_json::from_value::<Request>(incomplete).is_err());
    }
}

#[test]
fn plan_actions_require_opt_in_and_reject_supplied_authority() {
    let desk = Hello::local(&[RESEARCH_DESK]);
    let capable = Hello::local(&[RESEARCH_DESK, PLAN_DISPATCH]);
    assert!(!capable.negotiate(&desk).unwrap().supports(PLAN_DISPATCH));
    assert!(capable.negotiate(&capable).unwrap().supports(PLAN_DISPATCH));
    let dispatch = json!({
        "kind":"dispatch_step",
        "dispatch":{"request_id":"plan-example", "instruction":"Write a draft",
            "destination":{"workspace":"desk","host":"local","project":"sample","role":"light",
            "selection":{"model":"synthetic"},"permission":"confirm","limit":2}}
    });
    for frame in [
        dispatch.clone(),
        json!({"kind":"plan_destination","role":"light"}),
        json!({"kind":"cancel_step","request_id":"plan-example"}),
    ] {
        let action: ResearchAction = serde_json::from_value(frame.clone()).unwrap();
        assert!(action.needs_plan_dispatch());
        assert_eq!(serde_json::to_value(action).unwrap(), frame);
    }
    for path in ["", "/dispatch", "/dispatch/destination"] {
        for key in [
            "grant",
            "attachment_ids",
            "allow_network",
            "integration",
            "working_directory",
        ] {
            let mut frame = dispatch.clone();
            frame.pointer_mut(path).unwrap()[key] = json!(true);
            assert!(serde_json::from_value::<ResearchAction>(frame).is_err());
        }
    }
}
