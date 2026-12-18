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
| 1. Foundation | Persist questions and link explicit chat posts to durable evidence. Retry a lost acknowledgement without duplicate work. |
| 2. Desk | List, edit, send, review, archive and restore questions. Show failures and retain unsent drafts. |
| 3. Manuscript (here) | Start from a [selection or comment](manuscript-comments.md). Reopen the pinned text or explain what changed. |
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

## Phase 2 · Research desk / 研究机

Open **＋ → Open research desk** (研究机を開く). The desk is a closable, client-side tab. It starts with the displayed chat when opened from ＋. The sidebar tab returns to its own last destination. Choose another conversation in the header or create one there. A manuscript is optional. The server still admits only one chat turn at a time. Workers for earlier questions can continue during later turns.

1. Choose **New question**. Write a question and optionally list open points, one per line. **Save question** stores both in that conversation's research data. No chat message is created.
2. Check **Preview message** for the chat title, thread ID and exact text. **Send to chat** sends only the displayed question. Open points and source references stay out of the model input. A busy chat leaves the saved question available for a later explicit send.
3. Expand **Details** to see earlier handoffs, worker milestones, brief outcomes and replies. **Open chat** returns to the accepted message. **Open result** uses its linked result ID in the same thread. A server can withdraw a result.
4. **Mark reviewed** saves the displayed linked cursor. Newer activity stays unread. **Archive** moves a question off the desk without stopping it or marking it read. **Archived → Details → Restore** brings it back. Neither visiting a chat nor opening an artifact changes these flags.

While visible, the desk checks its destination every five seconds and on activation. Refresh also reloads the conversation list. It pages through metadata and fetches only changed histories from the last linked cursor. After an interruption it reads from zero. Polling has no send path. A missing capability disables saves and handoffs. A dropped connection, an inconsistent snapshot, and an unknown state are distinct from a failed turn. The last successful check uses the client's local clock. After 15 seconds without confirmation the previous observation is stale. Step counts come only from linked worker milestones. A desk turn finishing does not complete outstanding workers.

The client keeps one working draft per conversation and unconfirmed posts per question, in plaintext under the client profile's `research-desk/` directory. The filename hashes the endpoint and thread ID. Closing the tab keeps drafts. Reopening never posts. An unconfirmed send is reconciled against the linked user message, request ID, revision and any acknowledged cursor. An explicit retry uses the frozen binding. A revision conflict preserves the edit for comparison and offers to save it as a separate question. Cross-device draft merging and restoring the selected question at startup remain in Phase 5.

### Isolated Linux validation

Run the server and protocol checks above. For the separate client workspace and the headless scenario, use the following commands with an offline Cargo cache and loopback access.

```sh
RUST_FONTCONFIG_DLOPEN=1 cargo test --offline --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-client research::
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/research-ja
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client /tmp/research-en
```

The positional fixture uses temporary SQLite storage, real chat admission and synthetic worker checkpoints. The scenario creates a first chat from an empty desk, then chooses a different conversation for the handoffs. The fixture drops the first post receipt after commit. The client recovers the handoff by reading its linked message. The first worker returns a result during the second question's turn. That turn fails, and a third question asks for input. The scenario checks the actual chat transcript before and after confirmation, follows the result and tests review and archive separately. See [headless setup](headless.md) for fonts, link libraries and Windows-only checks.

## Phase 3 · Manuscript questions / 原稿からの問い

In an editable TeX manuscript, select text or math in SudaRe and choose **Comment**. You can also edit a saved comment. Check the destination (title and thread ID), quoted TeX and question. When no conversation is associated, choose one in this editor. This choice applies to the single note. The existing batch chooser still binds unassigned saved comments as a group. The editor checks desk support while loading conversations. Each save negotiates it again and cannot fall back to a plain chat message.

- **Save** keeps an ordinary local comment. **Add to desk** (研究机に置く) moves only the displayed note to that conversation's desk. The manuscript stays open. Other notes, the chat composer and the desk's working draft are independent. There is no manuscript write or chat post. To start work, open the desk, preview and explicitly send the question.
- The note becomes the question text. The quotation, manuscript locator, context and mapping stay on this device. For a clean manuscript, each verifiable source span contributes a thread-scoped SourceReference with an opaque document ID, the whole saved file's SHA-256 and its UTF-8 byte range. Each slice must match the selected bytes and the digest must match the loaded revision. An unsaved manuscript, a save in progress or any unverified span yields **no** saved references. The client never hashes the expanded projection as a saved edition.
- Select a mark in the manuscript margin to inspect a question. The book button beside the comments count works even with no visible mark. **Next** cycles through the manuscript's questions, including overlapping selections. Refresh loads linked activity. Opening a result follows the linked conversation and cursor. Opening the desk expands the question, including one in the archive. Inspection never marks it reviewed.
- While the editable manuscript is open, the expanded desk card shows the local quote and can reveal an exact match. The local fingerprint covers the projection, root and included files, including their document IDs. A changed edition, context, file mapping or missing text requires a fresh selection and **Attach to selection**. Reattachment moves only the local mark. The original quote, saved references, question ID and worker history survive. A legacy comment without a projection fingerprint can still be sent in a batch. Select its passage again before adding it to the desk.

The existing endpoint-and-locator scoped plaintext comment book now has an optional `links` array. The comment ID becomes the question ID. A locked, atomic replacement moves exactly one note out of the batch and freezes the creation request before network I/O. A definite initial rejection returns the note to drafts. Uncertain saves remain visible with **Retry save**. Reopening does not submit them. A retry repeats revision zero, the same ID, destination and content. Only the matching revision-one receipt confirms creation. A conflicting later edit cannot be overwritten. The local association does not follow a rename or sync to other devices.

### Isolated editor checks

Run the Phase 2 checks above and the following from the repository root.

```sh
RUST_FONTCONFIG_DLOPEN=1 cargo test --offline --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-client -- manuscript_comments:: research:: rich_document::tex::tests
FUZUKUE_SHOT_MANUSCRIPT_COMMENTS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-editor /tmp/manuscript-ja
FUZUKUE_SHOT_MANUSCRIPT_COMMENTS=1 FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client-editor /tmp/manuscript-en
```

The editor fixture uses synthetic documents, temporary profile storage and a loopback server. It drops the first desk save receipt after commit, restarts the client with the same isolated profile and retries. The scenario checks IME composition, nonzero scroll, selection direction, independent drafts, a saved byte range, overlapping marks, undo and a linked result. The series includes 1200 px and 420 px light and dark captures of the handoff and linked inspector. Native IME candidate windows, touch and Windows rendering still require device checks.
