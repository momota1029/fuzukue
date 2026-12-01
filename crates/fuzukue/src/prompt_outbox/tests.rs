use super::*;
use crate::prompt_outbox_view::{route, Route};

fn open() -> Result<(tempfile::TempDir, Outbox)> {
    let dir = tempfile::tempdir()?;
    let outbox = Outbox::new(&dir.path().join("settings.toml"));
    Ok((dir, outbox))
}

fn save_message(outbox: &Outbox, server: &str, text: &str) -> Result<()> {
    outbox.save(server.into(), "workspace".into(), "desk".into(), text.into())
}

fn next(outbox: &Outbox, server: &str, epoch: u64) -> Result<Vec<(String, Action)>> {
    Ok(outbox.pending(server, "workspace", epoch)?.into_iter().map(|message| {
        let ClientMsg::InWorkspace { request, .. } = message else { panic!("workspace missing") };
        let ClientMsg::DurablePrompt { id, action, .. } = *request else { panic!("wrong request") };
        (id, action)
    }).collect())
}

#[test]
fn healthy_chat_keeps_the_head_messages_on_every_protocol() {
    // These are the same variants the composer sent before adding the outbox.
    let messages = [
        ClientMsg::Prompt { session: "running-codex".into(), text: "steer now".into() },
        ClientMsg::Prompt { session: "running-claude".into(), text: "next turn".into() },
        ClientMsg::Prompt { session: "desk".into(), text: "/compact".into() },
        ClientMsg::Prompt { session: "desk".into(), text: "/escalate follow up".into() },
        ClientMsg::Prompt { session: String::new(), text: "new conversation".into() },
        ClientMsg::NewThread,
        ClientMsg::NewAttachedThread { deck: "paper".into() },
        ClientMsg::PromptWithAttachments { session: "desk".into(), text: "read".into(), paths: vec!["doc.txt".into()] },
        ClientMsg::WorkerPrompt { session: "desk".into(), job: "worker".into(), text: "steer".into(), paths: Vec::new() },
        ClientMsg::RolePrompt { session: "desk".into(), text: "send".into(), paths: Vec::new(), to_worker: true },
    ];
    for message in &messages {
        for outbox_exists in [false, true] {
            for escalation in [false, true] {
                assert_eq!(route(message, false, false, outbox_exists, escalation), Route::Live);
            }
        }
    }
    assert_eq!(route(&messages[0], true, false, true, false), Route::Save);
    assert_eq!(route(&messages[1], false, true, true, false), Route::Save);
    for index in 3..messages.len() {
        assert_eq!(route(&messages[index], true, false, true, index == 3), Route::Wait);
    }
}

#[test]
fn durable_outbox_keeps_the_head_until_resolved_and_cancels_later_unsent_input() -> Result<()> {
    let (dir, outbox) = open()?;
    for text in ["first", "second", "later discard"] {
        save_message(&outbox, "original", text)?;
    }
    let reopened = Outbox::new(&dir.path().join("settings.toml"));
    let entries = reopened.entries()?;
    let first = entries[0].id.clone();
    let second = entries[1].id.clone();
    assert_eq!(next(&reopened, "original", 0)?, [(first.clone(), Action::Submit)]);
    assert!(reopened.receipt("original", "workspace", &first, Action::Submit, 0, 0, Receipt::NeedsReview)?);
    assert_eq!(next(&reopened, "original", 0)?, [(first.clone(), Action::Check)]);
    reopened.resolve(&entries[2], Action::Discard, false)?;
    assert_eq!(reopened.entries()?.len(), 2);
    assert_eq!(reopened.entries()?[0].text, "first");

    reopened.resolve(&reopened.entries()?[0], Action::Retry, false)?;
    assert_eq!(next(&reopened, "original", 0)?, [(first.clone(), Action::Retry)]);
    assert!(!reopened.receipt("original", "workspace", &first, Action::Check, 0, 0, Receipt::NeedsReview)?);
    reopened.receipt("original", "workspace", &first, Action::Retry, 0, 1, Receipt::Queued)?;
    reopened.resolve(&reopened.entries()?[0], Action::Discard, false)?;
    assert_eq!(next(&reopened, "original", 0)?, [(first.clone(), Action::Discard)]);
    reopened.receipt("original", "workspace", &first, Action::Discard, 1, 2, Receipt::Discarded)?;
    assert_eq!(next(&reopened, "original", 0)?, [(second, Action::Submit)]);
    Ok(())
}

#[test]
fn credentials_change_never_releases_the_prior_inputs_to_the_new_connection() -> Result<()> {
    let (_dir, outbox) = open()?;
    save_message(&outbox, "original", "kept across URL or token changes")?;
    assert!(next(&outbox, "new", 0)?.is_empty());
    let entries = outbox.entries()?;
    assert_eq!(entries[0].text, "kept across URL or token changes");
    outbox.resolve(&entries[0], Action::Discard, true)?;
    assert!(outbox.entries()?.is_empty());
    Ok(())
}

#[test]
fn a_full_or_corrupt_outbox_keeps_its_data_and_can_be_reopened() -> Result<()> {
    let (_dir, outbox) = open()?;
    for _ in 0..CAPACITY {
        save_message(&outbox, "original", "retained")?;
    }
    assert!(save_message(&outbox, "original", "blocked").unwrap_err().is::<Full>());
    assert_eq!(outbox.entries()?.len(), CAPACITY);
    fs::write(outbox.path(), b"durable fixture with unreadable bytes")?;
    assert!(outbox.entries().is_err());
    assert!(save_message(&outbox, "original", "draft stays in composer").is_err());
    outbox.recover()?;
    let backup = fs::read_dir(&outbox.0)?.filter_map(|entry| entry.ok())
        .find(|entry| entry.file_name().to_string_lossy().starts_with("corrupt-")).unwrap();
    assert_eq!(fs::read(backup.path())?, b"durable fixture with unreadable bytes");
    save_message(&outbox, "original", "after recovery")?;
    assert_eq!(outbox.entries()?[0].text, "after recovery");
    Ok(())
}

#[test]
fn recovery_lists_server_inputs_and_never_auto_resends_unknown_text() -> Result<()> {
    let (_dir, outbox) = open()?;
    save_message(&outbox, "original", "queued on this device")?;
    let id = new_id();
    outbox.merge("original", "workspace", 9, vec![DurablePromptRecord {
        id: id.clone(), session: "desk".into(), text: "needs checking".into(),
        revision: 4, state: Receipt::NeedsReview,
    }])?;
    assert_eq!(next(&outbox, "original", 9)?, [(id.clone(), Action::Check)]);
    outbox.receipt("original", "workspace", &id, Action::Check, 4, 4, Receipt::Missing)?;
    outbox.resolve(&outbox.entries()?[0], Action::Retry, false)?;
    assert_eq!(next(&outbox, "original", 9)?, [(id.clone(), Action::Retry)]);
    outbox.receipt("original", "workspace", &id, Action::Retry, 4, 4, Receipt::Missing)?;
    let requests = next(&outbox, "original", 9)?;
    assert_eq!(requests.len(), 1);
    assert_ne!(requests[0].0, id);
    assert_eq!(requests[0].1, Action::Submit);
    Ok(())
}

#[test]
fn live_request_is_bound_to_its_connection_and_cleans_up_on_receipt() -> Result<()> {
    let (_dir, outbox) = open()?;
    let request = outbox.insert("original".into(), "workspace".into(), "desk".into(),
        "ordinary steering text".into(), Some(0))?.context("missing live request")?;
    let ClientMsg::InWorkspace { id: workspace, request } = request else { panic!("missing workspace") };
    let ClientMsg::DurablePrompt { id, action: Action::Live, text, .. } = *request else { panic!("missing live input") };
    assert_eq!(text, "ordinary steering text");
    assert!(outbox.permits_live("original", &workspace, &id)?);
    assert!(!outbox.permits_live("new", &workspace, &id)?);
    assert!(!outbox.permits_live("original", "other", &id)?);
    assert!(outbox.receipt("original", &workspace, &id, Action::Live, 0, 0, Receipt::Running)?);
    assert!(!outbox.permits_live("original", &workspace, &id)?);
    assert_eq!(next(&outbox, "original", 0)?, [(id.clone(), Action::Check)]);
    assert!(outbox.receipt("original", &workspace, &id, Action::Check, 0, 0, Receipt::Delivered)?);
    assert!(outbox.entries()?.is_empty());
    Ok(())
}

#[test]
fn delayed_delivery_wins_over_checks_and_manual_retry() -> Result<()> {
    for receipt in [Receipt::NeedsReview, Receipt::Missing, Receipt::Rejected, Receipt::Full] {
        let (dir, outbox) = open()?;
        let request = outbox.insert("original".into(), "workspace".into(), "desk".into(),
            "synthetic prompt".into(), Some(0))?.context("missing live request")?;
        let ClientMsg::InWorkspace { request, .. } = request else { panic!("missing workspace") };
        let ClientMsg::DurablePrompt { id, .. } = *request else { panic!("missing prompt") };
        assert!(outbox.receipt("original", "workspace", &id, Action::Submit, 0, 0, receipt)?);

        let reopened = Outbox::new(&dir.path().join("settings.toml"));
        assert_eq!(next(&reopened, "original", 0)?, [(id.clone(), Action::Check)]);
        assert!(!reopened.receipt("other", "workspace", &id, Action::Live, 0, 0, Receipt::Delivered)?);
        assert!(!reopened.receipt("original", "other", &id, Action::Live, 0, 0, Receipt::Delivered)?);
        assert_eq!(reopened.entries()?[0].text, "synthetic prompt");
        if matches!(receipt, Receipt::Missing | Receipt::NeedsReview) {
            reopened.resolve(&reopened.entries()?[0], Action::Retry, false)?;
            assert_eq!(next(&reopened, "original", 0)?, [(id.clone(), Action::Retry)]);
        }
        assert!(reopened.receipt("original", "workspace", &id, Action::Live, 0, 0, Receipt::Delivered)?);
        assert!(reopened.entries()?.is_empty());
        assert!(next(&reopened, "original", 0)?.is_empty());
        assert!(!reopened.receipt("original", "workspace", &id, Action::Check, 0, 0, Receipt::NeedsReview)?);
    }
    Ok(())
}

#[test]
fn restart_checks_confirmed_ids_behind_an_unresolved_head() -> Result<()> {
    let (dir, outbox) = open()?;
    let earlier = new_id();
    let delivered = new_id();
    outbox.merge("original", "workspace", 0, vec![
        DurablePromptRecord { id: earlier.clone(), session: "desk".into(), text: "unconfirmed".into(),
            revision: 0, state: Receipt::NeedsReview },
        DurablePromptRecord { id: delivered.clone(), session: "desk".into(), text: "already delivered".into(),
            revision: 1, state: Receipt::NeedsReview },
    ])?;
    save_message(&outbox, "original", "not yet sent")?;
    outbox.insert("original".into(), "workspace".into(), "desk".into(), "lost first receipt".into(), Some(0))?;
    let lost_receipt = outbox.entries()?[3].id.clone();
    outbox.resolve(&outbox.entries()?[1], Action::Retry, false)?;
    let reopened = Outbox::new(&dir.path().join("settings.toml"));
    assert_eq!(next(&reopened, "original", 0)?, [
        (earlier.clone(), Action::Check), (delivered.clone(), Action::Check), (lost_receipt.clone(), Action::Check),
    ]);
    assert!(!reopened.receipt("original", "workspace", &delivered, Action::Live, 0, 0, Receipt::Delivered)?);
    assert!(reopened.receipt("original", "workspace", &delivered, Action::Check, 1, 1, Receipt::Delivered)?);
    assert!(!reopened.receipt("original", "workspace", &lost_receipt, Action::Check, 0, 0, Receipt::Missing)?);
    assert!(reopened.receipt("original", "workspace", &lost_receipt, Action::Check, 0, 0, Receipt::Running)?);
    assert!(reopened.receipt("original", "workspace", &lost_receipt, Action::Check, 0, 0, Receipt::Delivered)?);
    let entries = reopened.entries()?;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, earlier);
    assert_eq!(entries[0].text, "unconfirmed");
    assert_eq!(entries[1].text, "not yet sent");
    Ok(())
}

#[test]
fn a_stale_snapshot_cannot_restore_a_confirmed_prompt_from_another_window() -> Result<()> {
    let (dir, outbox) = open()?;
    let record = DurablePromptRecord {
        id: new_id(), session: "desk".into(), text: "synthetic prompt".into(),
        revision: 0, state: Receipt::NeedsReview,
    };
    let id = &record.id;
    outbox.merge("original", "workspace", 0, vec![record.clone()])?;
    assert!(outbox.receipt("original", "workspace", id, Action::Check, 0, 0, Receipt::Delivered)?);
    let reopened = Outbox::new(&dir.path().join("settings.toml"));
    assert!(!reopened.merge("original", "workspace", 0, vec![record.clone()])?);
    assert!(reopened.entries()?.is_empty());
    assert!(next(&reopened, "original", 0)?.is_empty());
    assert!(reopened.merge("original", "other workspace", 0, vec![record])?);
    assert_eq!(reopened.entries()?.len(), 1);
    Ok(())
}
