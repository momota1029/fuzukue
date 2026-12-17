# Research desk

## Five UX criteria

1. Start with a question, even with no file open. Keep several questions in one conversation.
2. Return to the exact passage and edition that prompted it. Show when access or freshness is unknown.
3. Edit what remains open. Preview the destination and exactly what will leave the desk before sending.
4. Follow the accepted request to replies, worker evidence and results, including after a TODO leaves open work.
5. Resume after an interruption. Distinguish work completed by the system from what the researcher reviewed or archived.

## Roadmap

| Phase | Deliverable and acceptance check |
| --- | --- |
| 1. Foundation (here) | Persist questions and link explicit chat posts to durable evidence. Retry a lost acknowledgement without duplicate work. |
| 2. Desk | List, edit, send, review, archive and restore questions. Show failures and retain unsent drafts. |
| 3. Manuscript | Start from a [selection or comment](manuscript-comments.md). Reopen the pinned text or explain what changed. |
| 4. References | Follow [existing citation and kyogo links](research-connections.md). Check permissions and editions before showing a passage. Keep Git retention and model disclosure separate. |
| 5. Resume | Restore the selected question, location, open points and unseen results across sessions. Reconcile edits on reconnect. |
| 6. Validation | Exercise the five criteria with synthetic data, restart, old peers, revoked access and changed editions. Check Linux headless screenshots and Windows interaction. |

## Phase 1 contract

Use the regular conversation server. Offer `research_desk_v1` in the first `hello` on **each** connection and check `enabled_capabilities`. If absent, keep the draft and disable handoff. The [types](../crates/fuzukue-server-protocol/src/research_desk.rs) add one operation. Older chat requests and event streams stay unchanged.

Scope local state to the server profile, `thread_id` and `question_id`. Generate a random stable question ID once on the client (1–128 ASCII letters, digits, underscores or hyphens). A thread must already exist. Devices with access to that conversation share its questions. A save alone never starts work.

```json
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"save","question_id":"q1","expected_revision":0,"content":{"text":"Which bound is sharp?","open_points":["Check equality"]}}}
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"post","question_id":"q1","expected_revision":1,"client_request_id":"send-1","text":"Check equality in the bound."}}
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"get","question_id":"q1","after":0}}
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"list"}}
```

| Action | Response and client rules |
| --- | --- |
| `save` | `research_question_saved` includes the new revision. Create at 0, then replace **all** content at the observed revision. Text and each open point must be nonblank. Defaults are `open_points: []`, `sources: []`, `reviewed_through: 0`, `archived: false`. Limit the whole UTF-8 line including newline to 16 KiB. An identical retry at the immediately preceding revision returns the current receipt. On conflict reload and merge. |
| `post` | Only after user confirmation. Supply current revision, nonblank text and optional ordered `attachment_ids`. The server uses normal chat admission and returns `accepted` with the actual thread and turn cursor. The question revision stays unchanged. |
| `list` | `research_questions` includes up to 16 questions, archived ones included, ordered by ID. While `has_more`, pass the last ID as `after`. Refresh from the start to see concurrent insertions. |
| `get` | `research_question` includes the current question and linked events in ascending order. While `has_more`, pass the last **event.cursor** as `after` (exclusive). Pages hold up to 48 events with a 256 KiB body budget, allowing one larger event. |

### Invariants for clients

- Use [SourceReference v1](source-reference.md) with a thread-scoped resolver (`scope == thread_id`). Persist only opaque IDs, digest and location. Saving records an assertion about a selection. The server neither reads files nor verifies the edition. Only explicit post text and chat attachments enter the conversation. Before resolving or sharing a selection, recheck the grant, binding, exact bytes and separate disclosure permission. Never relabel a reference from another scope.
- Freeze the post until acknowledged. On disconnect retry the **same** request ID, question, revision, text and ordered attachments, even after subsequent edits. A different binding, plain chat collision, stale revision or new post to an archive yields `conflict`. `busy`, `not_found` and `invalid_request` leave no new turn or link. Retain the draft. A storage or transport failure requires reconciliation.
- `handoff_cursor` identifies the accepted user message. Each link carries the posted `revision`, producing `turn_cursor`, optional local `job_id` and existing chat `event`. Follow worker creation origin, worker notification turns and regenerated replies. Ordinary follow-ups need their own explicit post to create a handoff. Never infer ownership from time, proximity, title or text.
- Use `turn_finished` for desk completion, worker reports for evidence, and `result_linked.result_id` with existing `get_result` in the same thread. The job ID **inside** that event is remote. A result may be unavailable. Negotiate `document_events` to see document creation. Live reply previews are omitted.
- Only a user save changes review or archive. Set `reviewed_through` to a linked cursor actually inspected, or zero to clear. Compare with `latest_cursor` (zero before handoff) for new activity. Archiving preserves history and lets work finish. Restore by saving `archived: false`.
- Refetch on reconnect, chat activity or focus. Question metadata has no push stream. On a replay gap reload from zero. The [store](../crates/fuzukue-server/src/store/research.rs) adds three tables on open, with no historical guesses. It keeps current metadata and event pointers. Earlier edits, transcript bodies and remote artifacts have no second archive. The offline Dev history importer excludes questions and links along with live turns.

Focused checks use temporary databases and loopback fixtures. Run `cargo test --offline --locked -p fuzukue-server --lib research::` and `cargo test --offline --locked -p fuzukue-server-protocol --test research_desk`.
