use super::*;
use fuzukue_server_protocol::{research_desk::PlanDestination, ConversationModelSelection, Event};

fn fixture() -> Plan {
    let mut plan = Plan {
        revision: 1,
        artifact: "Field guide".into(),
        ..Default::default()
    };
    for title in ["Tides", "Waves", "Wind", "Light", "Summary"] {
        plan.steps.push(Step::new(
            title.into(),
            "Table".into(),
            "Dated".into(),
            vec![],
        ));
    }
    let first = plan.steps[0].id.clone();
    plan.steps[4].after.push(first);
    plan.approve().unwrap();
    plan
}

fn queued(plan: &Plan, i: usize) -> Attempt {
    let step = &plan.steps[i];
    let request_id = format!("plan-{}", new_id());
    let brief=json!({"request":request_id,"revision":plan.revision,"goal":plan.artifact,"step":step.title,
        "output":step.output,"criteria":step.criteria,"excerpts":[]}).to_string();
    Attempt {
        revision: plan.revision,
        step: step.id.clone(),
        thread: "chat".into(),
        dispatch: PlanDispatch {
            request_id,
            instruction: instruction(&brief),
            destination: PlanDestination {
                workspace: "shore".into(),
                host: "host".into(),
                project: "test".into(),
                role: WorkRole::Light,
                permission: Default::default(),
                limit: 3,
                selection: ConversationModelSelection {
                    automatic: false,
                    fast: Default::default(),
                    backend: None,
                    model: "synthetic".into(),
                    effort: None,
                },
            },
        },
        phase: Phase::Queued,
        cursor: None,
        job: None,
        progress: String::new(),
        artifact: None,
        memo: None,
    }
}

#[test]
fn only_exact_saved_lines_with_their_terminators_are_quoted() {
    let text = "Private\r\n夕方 3 m\r\n朝 1 m\nUnselected";
    assert_eq!(excerpt(text, "2-3").unwrap(), "夕方 3 m\r\n朝 1 m\n");
    assert_eq!(excerpt(text, "4").unwrap(), "Unselected");
    for bad in ["", "0", "1-0", "5", "2-5", "-4", "2-3-4", "1-101"] {
        assert!(excerpt(text, bad).is_err());
    }
}

#[test]
fn bound_waves_are_durable_and_retries_keep_their_ids() -> Result<()> {
    let mut plan = fixture();
    let batch = (0..4).map(|i| (i, queued(&plan, i))).collect::<Vec<_>>();
    assert!(plan.reserve(&[(4, queued(&plan, 4))]).is_err());
    assert!(plan.reserve(&[batch[0].clone(), batch[0].clone()]).is_err());
    let mut edited = plan.clone();
    edited.revision += 1;
    assert!(edited.reserve(&batch).is_err());
    plan.reserve(&batch)?;
    plan.validate()?;
    assert_eq!(plan.start_wave().len(), 2);
    let mut restored: Plan = serde_json::from_slice(&serde_json::to_vec(&plan)?)?;
    assert!(restored.start_wave().is_empty());
    assert!(restored.reserve(&batch).is_err());
    let first = restored.steps[0].attempt.as_mut().unwrap();
    assert_eq!(first.dispatch.request_id, batch[0].1.dispatch.request_id);
    first.phase = Phase::Failed;
    assert!(!restored.can_send(4));
    assert_eq!(restored.start_wave().len(), 1);
    restored.mark_stale();
    assert!(restored.start_wave().is_empty());
    assert!(restored.steps[3].attempt.is_none());
    assert!(restored.steps[1].attempt.as_ref().unwrap().phase.active());
    restored.validate()
}

fn history(a: &Attempt, status: &str) -> Vec<ResearchEvent> {
    let event = |cursor, body| ResearchEvent {
        handoff_cursor: 7,
        turn_cursor: 7,
        revision: 1,
        job_id: (cursor != 7).then(|| "local".into()),
        event: Event { cursor, body },
    };
    vec![
        event(
            7,
            E::UserMessage {
                client_request_id: a.dispatch.request_id.clone(),
                text: a.dispatch.instruction.clone(),
                attachments: vec![],
                regenerates: None,
            },
        ),
        event(
            8,
            E::WorkerStatus {
                job_id: "local".into(),
                workspace: "shore".into(),
                status: "queued".into(),
                title: None,
                model: None,
            },
        ),
        event(
            10,
            E::Progress {
                text: String::new(),
                worker_report: Some(WorkerReport::Milestone {
                    job_id: "local".into(),
                    event_id: "event".into(),
                    message: "Compare".into(),
                    step: Some(1),
                    total: Some(2),
                }),
            },
        ),
        event(
            12,
            E::WorkerStatus {
                job_id: "local".into(),
                workspace: "shore".into(),
                status: status.into(),
                title: None,
                model: None,
            },
        ),
    ]
}

#[test]
fn missing_evidence_cancels_only_unsent_reservations() -> Result<()> {
    let mut plan = fixture();
    let batch = (0..4).map(|i| (i, queued(&plan, i))).collect::<Vec<_>>();
    plan.reserve(&batch)?;
    let started = plan.start_wave();
    plan.steps[0].attempt.as_mut().unwrap().phase = Phase::Missing;
    plan.return_to_planning();
    assert!(!plan.approved && !plan.queued() && plan.pending());
    assert!(plan.steps[1].attempt.as_ref() == Some(&started[1]));
    assert!(plan.steps[2..4]
        .iter()
        .all(|s| s.attempt.as_ref().unwrap().phase == Phase::Cancelled));
    assert!(plan.start_wave().is_empty());
    plan.validate()
}

#[test]
fn uncertain_handoff_recovers_progress_but_exit_without_evidence_reopens_planning() -> Result<()> {
    let mut a = queued(&fixture(), 0);
    a.phase = Phase::Sending;
    a.observe(history(&a, "running"))?;
    assert_eq!(a.cursor, Some(7));
    assert_eq!(a.progress, "1/2 · Compare");
    assert!(a.phase == Phase::Working);
    let mut other = history(&a, "completed");
    other[1].job_id = Some("unrelated".into());
    assert!(a.observe(other).is_err());
    a.observe(history(&a, "completed"))?;
    assert!(a.phase == Phase::Missing && a.artifact.is_none());
    Ok(())
}

#[test]
fn mismatched_receipts_edits_and_unverified_claims_cannot_release_dependents() -> Result<()> {
    let mut plan = fixture();
    let mut a = queued(&plan, 0);
    let key = a.dispatch.instruction.lines().last().unwrap();
    let report = json!({"outcome":"no_change","summary":"A dated table","evidence":[{"kind":"brief_sha256","id":key}]});
    let receipt = json!({"requested":{"workspace":"test","instruction":json!({"command":a.dispatch.instruction}).to_string(),
        "permissions":{"mode":"ReadOnly","allow_network":false}},
        "outcome":"no_change","job":{"job":"remote","end":{"Exit":0},"worker_reports":{"outcome":report}}});
    for (path, value) in [
        ("/job/job", json!("wrong")),
        ("/job/end", json!({"Exit":1})),
        (
            "/job/worker_reports/outcome/summary",
            json!("different draft"),
        ),
        ("/job/worker_reports/outcome/evidence", json!([])),
        ("/requested/permissions/mode", json!("Writable")),
        ("/requested/instruction", json!("{}")),
        ("/requested/workspace", json!("another")),
    ] {
        let mut changed = receipt.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(a.verify(&changed, "remote", &report).is_none());
    }
    a.artifact = a.verify(&receipt, "remote", &report);
    a.phase = Phase::Complete;
    a.cursor = Some(7);
    a.job = Some("local".into());
    let evidence = a.evidence().unwrap();
    plan.steps[0].attempt = Some(a);
    assert!(!plan.can_send(4));
    assert!(plan.submit(0, "manual substitute".into()).is_err());
    plan.submit(0, evidence)?;
    assert!(!plan.can_send(4));
    plan.review(0, "checked dates".into(), true)?;
    assert!(plan.can_send(4));
    assert_eq!(plan.proofs(&[4]).len(), 1);
    assert!(plan.steps[0].attempt.as_ref().unwrap().memo.is_none());
    plan.validate()?;
    let mut changed = plan.clone();
    changed.steps[0].criteria = "All readings".into();
    assert!(changed.validate().is_err());
    plan.reopen(0)?;
    assert!(!plan.can_send(4));
    Ok(())
}

#[test]
fn textbook_receipt_and_author_revision_stay_distinct() -> Result<()> {
    let mut p = fixture();
    p.book = Some(Book {
        audience: "Learners".into(),
        goals: "Tides".into(),
        writer: WorkRole::Bulk,
        ..Default::default()
    });
    p.steps[0].section = Some(Section::default());
    let mut a = queued(&p, 0);
    let mut brief = a.brief().unwrap();
    brief["textbook"] = p.book_brief(0)?;
    a.dispatch.instruction = instruction(&brief.to_string());
    ensure!(p.reserve(&[(0, a.clone())]).is_err());
    a.dispatch.destination.role = WorkRole::Bulk;
    let mut wrong = a.clone();
    brief["textbook"]["audience"] = json!("Wrong readers");
    wrong.dispatch.instruction = instruction(&brief.to_string());
    ensure!(p.reserve(&[(0, wrong)]).is_err());
    p.reserve(&[(0, a)])?;
    p.validate()?;
    let a = p.steps[0].attempt.as_mut().unwrap();
    a.phase = Phase::Complete;
    a.cursor = Some(1);
    a.job = Some("synthetic".into());
    a.artifact = Some(Artifact {
        remote: "fixture".into(),
        body: "First".into(),
        digest: digest("First"),
    });
    let receipt = a.evidence().unwrap();
    let original = p.steps[0].proof().unwrap();
    let mut returned = p.clone();
    returned.submit(0, original.clone())?;
    returned.review(0, "Revise".into(), false)?;
    ensure!(returned.book_brief(0)?["current_draft"] == "First");
    let mut retry = queued(&returned, 0);
    let mut data = retry.brief().unwrap();
    data["textbook"] = returned.book_brief(0)?;
    retry.dispatch.instruction = instruction(&data.to_string());
    retry.dispatch.destination.role = WorkRole::Bulk;
    returned.reserve(&[(0, retry)])?;
    returned.validate()?;
    ensure!(returned.steps[0].text() == "First");
    p.save_draft(0, "Corrected".into(), vec![])?;
    ensure!(p.steps[0].attempt.as_ref().unwrap().evidence() == Some(receipt));
    ensure!(p.submit(0, original).is_err());
    p.submit(0, p.steps[0].proof().unwrap())?;
    p.review(0, "Reviewed the correction".into(), true)?;
    p.validate()?;
    let mut tampered = p.clone();
    tampered.steps[0].section.as_mut().unwrap().draft = "Another change".into();
    ensure!(tampered.validate().is_err());
    p.reopen(0)?;
    ensure!(p.steps[0].text() == "Corrected" && !p.can_send(4));
    Ok(())
}
