use super::*;

fn id(index: u64) -> String {
    format!("{:012x}{index:020x}", durable_prompt_now())
}

fn request<'a>(id: &'a str, session: &'a str, text: &'a str, action: Action) -> Request<'a> {
    Request { id, session, text, action, epoch: 0, revision: 0 }
}

fn apply(queue: &Queue, dir: &Path, request: Request<'_>) -> Result<(u64, u32, Receipt)> {
    queue.apply(dir, request, reply_components::Support::Blocks, || Ok(()), crate::durable::json)
}

fn submit(queue: &Queue, dir: &Path, id: &str, session: &str, text: &str) -> Result<Receipt> {
    Ok(apply(queue, dir, request(id, session, text, Action::Submit))?.2)
}

fn disk_full() -> anyhow::Error {
    std::io::Error::from_raw_os_error(28).into()
}

#[test]
fn durable_save_faults_and_lost_ack_reuse_the_same_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let a = id(1);
    let queue = Queue::default();
    let send = || request(&a, "desk", "one", Action::Submit);
    let failed = queue.apply(dir, send(), reply_components::Support::Markdown, || Ok(()), |_, _| Err(disk_full()));
    assert_eq!(failed.unwrap_err().downcast::<std::io::Error>()?.raw_os_error(), Some(28));
    drop(queue);
    let queue = Queue::default();
    assert!(queue.heads(dir)?.is_empty());

    assert!(queue.apply(dir, send(), reply_components::Support::Blocks, || Ok(()), |path, ledger| {
        crate::durable::json(path, ledger)?;
        Err(disk_full())
    }).is_err());
    drop(queue);
    let queue = Queue::default();
    assert_eq!(apply(&queue, dir, send())?.2, Receipt::Queued);
    drop(queue);
    let queue = Queue::default();
    assert_eq!(apply(&queue, dir, send())?.2, Receipt::Queued);
    assert_eq!(submit(&queue, dir, &a, "desk", "changed")?, Receipt::Rejected);
    assert_eq!(submit(&queue, dir, &a, "other", "one")?, Receipt::Rejected);
    assert!(matches!(queue.heads(dir)?[0].reply_support, reply_components::Support::Blocks));
    queue.claim(dir, &a)?;
    queue.finish(dir, &a, true);
    assert_eq!(apply(&queue, dir, send())?.2, Receipt::Delivered);
    assert!(queue.heads(dir)?.is_empty());
    let ledger = queue.0.lock().unwrap().load(dir, false)?;
    assert!(ledger.entries[0].text.is_empty());
    Ok(())
}

#[test]
fn interrupted_delivery_is_resolved_at_the_head_and_resolution_is_idempotent() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let (a, b, c) = (id(1), id(2), id(3));
    let old = Queue::default();
    submit(&old, dir, &a, "desk", "one")?;
    submit(&old, dir, &b, "desk", "two")?;
    submit(&old, dir, &c, "other", "three")?;
    let ids = |queue: &Queue| -> Result<Vec<_>> {
        Ok(queue.heads(dir)?.into_iter().map(|entry| entry.id).collect())
    };
    assert_eq!(ids(&old)?, [a.as_str(), c.as_str()]);
    old.claim(dir, &a)?;

    let next = Queue::default();
    assert!(ids(&next).is_err(), "another queue owner must wait for exit");
    drop(old);
    assert_eq!(ids(&next)?, [c.as_str()]);
    assert_eq!(submit(&next, dir, &a, "desk", "one")?, Receipt::NeedsReview);
    assert!(next.blocks_legacy(dir, "desk"));
    assert_eq!(next.snapshot(dir)?.1[0].text, "one");

    let retry = || request(&a, "desk", "one", Action::Retry);
    assert_eq!(apply(&next, dir, retry())?, (0, 1, Receipt::Queued));
    assert_eq!(apply(&next, dir, retry())?, (0, 1, Receipt::Queued));
    assert_eq!(ids(&next)?, [a.as_str(), c.as_str()]);
    next.claim(dir, &a)?;
    next.finish(dir, &a, false);
    assert_eq!(apply(&next, dir, retry())?, (0, 1, Receipt::NeedsReview));
    let discard = Request { revision: 1, ..request(&a, "desk", "one", Action::Discard) };
    assert_eq!(apply(&next, dir, discard)?, (0, 2, Receipt::Discarded));
    assert_eq!(ids(&next)?, [b.as_str(), c.as_str()]);
    let discard = || request(&b, "desk", "two", Action::Discard);
    assert_eq!(apply(&next, dir, discard())?, (0, 1, Receipt::Discarded));
    assert_eq!(apply(&next, dir, discard())?, (0, 1, Receipt::Discarded));
    assert!(!next.blocks_legacy(dir, "desk"));

    let unseen = id(4);
    assert_eq!(apply(&next, dir, request(&unseen, "desk", "four", Action::Discard))?.2, Receipt::Discarded);
    assert_eq!(submit(&next, dir, &unseen, "desk", "four")?, Receipt::Discarded);
    Ok(())
}

#[test]
fn corrupt_ledger_is_preserved_and_old_epoch_cannot_replay() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let a = id(1);
    let queue = Queue::default();
    submit(&queue, dir, &a, "desk", "one")?;
    fs::write(dir.join(FILE), b"corrupt fixture")?;
    assert!(!queue.blocks_legacy(dir, "desk"));
    let epoch = queue.epoch(dir)?;
    assert_ne!(epoch, 0);
    assert_eq!(fs::read(dir.join(format!("durable-prompts-corrupt-{epoch}.json")))?, b"corrupt fixture");
    assert_eq!(submit(&queue, dir, &a, "desk", "one")?, Receipt::Missing);
    let b = id(2);
    let submit = Request { epoch, ..request(&b, "desk", "two", Action::Submit) };
    assert_eq!(apply(&queue, dir, submit)?.2, Receipt::Queued);
    Ok(())
}

#[test]
fn compaction_cannot_make_an_expired_id_eligible_again() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let queue = Queue::default();
    let old = format!("{:012x}00000000000000000001", durable_prompt_now() - DURABLE_PROMPT_LIFETIME_MS);
    crate::durable::json(&dir.join(FILE), &Ledger { entries: vec![Entry {
        id: old.clone(), session: "desk".into(), revision: 0,
        digest: digest("one"), text: String::new(),
        reply_support: reply_components::Support::Blocks, phase: Phase::Delivered,
    }], ..Ledger::default() })?;
    assert_eq!(submit(&queue, dir, &old, "desk", "one")?, Receipt::Delivered);
    assert_eq!(submit(&queue, dir, &id(2), "desk", "two")?, Receipt::Queued);
    assert_eq!(submit(&queue, dir, &old, "desk", "one")?, Receipt::Missing);
    Ok(())
}

#[test]
fn older_rollback_does_not_see_or_rewrite_the_durable_queue() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let a = id(1);
    let queue = Queue::default();
    submit(&queue, dir, &a, "desk", "one")?;
    drop(queue);
    let before = fs::read(dir.join(FILE))?;

    let legacy = crate::self_update::drain::Journal::default();
    assert!(legacy.records(dir)?.is_empty());
    legacy.enqueue(dir, "other", "old".into(), crate::self_update::drain::Work::Compact {
        instructions: String::new(),
    })?;
    assert_eq!(fs::read(dir.join(FILE))?, before);

    let queue = Queue::default();
    assert_eq!(submit(&queue, dir, &a, "desk", "one")?, Receipt::Queued);
    queue.claim(dir, &a)?;
    queue.finish(dir, &a, true);
    drop(queue);
    assert_eq!(submit(&Queue::default(), dir, &a, "desk", "one")?, Receipt::Delivered);
    Ok(())
}

#[test]
fn capacity_compacts_terminal_receipts_without_reenabling_an_old_input() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let now = durable_prompt_now();
    let entries = (0..MAX_ENTRIES).map(|i| Entry {
        id: format!("{:012x}{i:020x}", now - MAX_ENTRIES as u64 + i as u64),
        session: "desk".into(), revision: 0, digest: digest("one"), text: String::new(),
        reply_support: reply_components::Support::Blocks, phase: Phase::Delivered,
    }).collect::<Vec<_>>();
    let oldest = entries[0].id.clone();
    let recent = entries[MAX_ENTRIES - 1].id.clone();
    crate::durable::json(&dir.join(FILE), &Ledger { entries, ..Ledger::default() })?;
    let queue = Queue::default();
    assert_eq!(submit(&queue, dir, &id(0), "desk", "new")?, Receipt::Queued);
    assert_eq!(submit(&queue, dir, &oldest, "desk", "one")?, Receipt::Missing);
    assert_eq!(submit(&queue, dir, &recent, "desk", "one")?, Receipt::Delivered);
    assert_eq!(queue.snapshot(dir)?.1.len(), 1);
    Ok(())
}

#[test]
fn an_acknowledgement_survives_failed_terminal_save_and_blocks_retry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let prompt = id(1);
    let queue = Queue::default();
    submit(&queue, dir, &prompt, "desk", "one")?;
    queue.claim(dir, &prompt)?;
    queue.finish_with(dir, &prompt, true, |_, _| Err(disk_full()));
    assert!(queue.0.lock().unwrap().confirmed.contains(&prompt));
    let retry = request(&prompt, "desk", "one", Action::Retry);
    assert_eq!(apply(&queue, dir, retry)?.2, Receipt::Delivered);
    assert!(queue.heads(dir)?.is_empty());
    drop(queue);

    let restarted = Queue::default();
    let check = request(&prompt, "desk", "", Action::Check);
    assert_eq!(apply(&restarted, dir, check)?.2, Receipt::Delivered);
    Ok(())
}

#[test]
fn restart_recovers_only_handoffs_with_a_matching_id_and_thread() -> Result<()> {
    use crate::self_update::drain::{Journal, Work};
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let (accepted, ambiguous) = (id(1), id(2));
    let queue = Queue::default();
    for id in [&accepted, &ambiguous] {
        submit(&queue, dir, id, "desk", "identical text")?;
        queue.claim(dir, id)?;
    }
    let journal = Journal::default();
    for (id, session) in [(&accepted, "desk"), (&ambiguous, "another desk")] {
        journal.enqueue(dir, session, handoff_id(id), Work::Prompt {
            text: "identical text".into(), paths: Vec::new(),
            reply_blocks: false, reply_interactions: false,
        })?;
    }
    // The process exited after accepting these inputs but before the outbox
    // receipt could be written. Only the matching handoff proves acceptance.
    drop(queue);
    let restarted = Queue::default();
    restarted.recover_handoffs(dir, &journal.records(dir)?)?;
    assert_eq!(apply(&restarted, dir, request(&accepted, "desk", "", Action::Retry))?.2, Receipt::Delivered);
    let (_, remaining) = restarted.snapshot(dir)?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, ambiguous);
    assert_eq!(remaining[0].state, Receipt::NeedsReview);
    assert_eq!(remaining[0].text, "identical text");
    Ok(())
}
