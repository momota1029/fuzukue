# Split front and work servers: design

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

## Provenance

The original `target/split-design/design.md` was lost. This document is a rebuild.
Each section is labelled:

- **Recovered**: stated in the surviving excerpts of the original.
- **From source**: read from `3e165c3aa149d1b8e441102b53aaf62c685f4a6b`
  (the split candidate) or `ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995` (legacy).
- **Proposed**: written during the rebuild. It has not been reviewed or approved.

Text of the original that did not survive is not guessed at.

## Status (Recovered)

- Cutover is postponed. The live service stays on `ae2a59cf`.
- The split is built in isolation and kept mergeable with main.
- Cutover needs its own, separate approval.

## Decision (Recovered)

- The client sends native split requests and receives native split feeds through
  **one client-facing front server**.
- Desktop and Android **reuse the existing screens, view models and reducers**.
- The seam is **typed operations at the repository / connection boundary**.
- Legacy and split use **shared application handlers**.
- Small client-side projection adapters are allowed.
- There is **no raw legacy request or event tunnel** and **no second mutable
  store**.
- Unknown, ambiguous and out-of-scope requests **fail with typed errors**.
- There is no legacy compatibility gateway unless a client that cannot be upgraded
  appears.

**From source.** `3e165c3` does not yet follow the reuse part of this decision:
with a split front configured, the desktop replaces the workbench with a separate
panel (`crates/fuzukue/src/split_conversation.rs`; `crates/fuzukue/src/main.rs`,
`uses_split_front()`), and the split connection drains legacy messages
(`crates/fuzukue/src/conn.rs:1115-1124`).

## Topology and ownership (From source)

| Part | Detail (`3e165c3`) |
| --- | --- |
| Front server | The only server a client connects to. Public listener: `crates/secretaire/src/front/public.rs:118-188`, `front/accept.rs`. Started with `secretaire --split-front CONFIG` |
| Work servers | One per physical folder, `secretaire-work`. Service: `work.proto:12-30` |
| Client wire | Protobuf `fuzukue.split.v1` over TLS 1.3 and HTTP/2. `POST /rpc/v1/client/{method}`; framed `subscribe` (`client.proto:9-12`) |
| Front to work wire | `POST /rpc/v1/work/{method}` (`work.proto:9-10`) |
| Bytes | `/bytes/v1/{handle}`, with control and bulk lanes (`front/public.rs:389-447`) |
| Enrollment | A pairing code is exchanged by `Register` for a device bearer (`crates/fuzukue/src/conn/split.rs:66-150`) |
| Legacy clients | `/ws`, `/client/` and `/android/` answer upgrade-required (`front/accept.rs:137`) |
| Operator actions | Local commands: release preflight, import, cutover, backup and restore (`docs/split-release-preflight.md`, `docs/split-operations.md`) |

State ownership (**Recovered** through the route legend):

- **Front database**: identity, folder catalog, conversations, transcript,
  attachments, focus, approvals, receipts.
- **Work database**, one per physical folder: execution, jobs, artifacts.
- **Filesystem**: the source of truth for files, Git, cards and builds.

Route and authorization codes (F, W, F→W, F⇄W; U, T, D, TD, O) are defined in
[routes.md](routes.md#legend).

## SetFocus and the focus fence

### Rules (Recovered)

1. The client captures `thread_id` and `focus_revision` when it **queues** a
   focus-bound action.
2. The front checks them and commits the new revision by compare-and-set, together
   with the receipt and a fence record. An accepted set or clear **always advances
   the revision**.
3. Before an irreversible effect, the work server obtains a **one-shot claim** from
   the front, bound to the request digest, job and attempt, focus revision and work
   generation.
4. On a focus change, unclaimed queued, prepared and pending-approval work is
   cancelled. Effects already claimed may finish on the old work server.
5. Late chunks of a superseded run are discarded.
6. The front emission gate drops frames of an old focus revision. An ordered control
   barrier is followed by reset, snapshot and `Ready`.
7. Reconnects and retries use a stable request ID and fingerprint. A request is
   **never redispatched to the new focus**.

The baseline `Speak` and `ClientSubscribe` messages carry no focus revision
(confirmed: `client.proto:239-244`, `:405-410`).

### Implementation at `3e165c3` (From source)

| Rule | State |
| --- | --- |
| Compare-and-set with an advancing revision and receipt | Present: `front/public.rs:286`; `front/public_directory.rs:241-268`, `:294-340`; `store/front/views.rs`; tests `tests/split_context.rs:254`, `:380`, `:466`, `tests/split_transport/public_upload.rs:1313` |
| Directory validated by the work server | Present: `CheckDirectory` (`work/dispatch.rs:207-270`) |
| Focus revision on focus-bound requests | Missing on `Speak` and `ClientSubscribe` |
| One-shot focus claim | Not found. The work claim (`store/work/jobs.rs:199`) checks binding, expiry and approval |
| Cancellation of unclaimed work, late-chunk discard, emission gate, barrier | Not found. Neither work execution nor a feed is served |

### Request flow for a focus-bound action (Proposed)

1. Client queues the action with `thread_id`, `focus_revision`, a request ID.
2. Front authorizes TD, compares the revision, records the receipt as accepted for
   one resolved destination.
3. Front relays to that work server. `Prepare` returns a preview and fingerprint.
4. Approval, if required, is decided at the front and bound to the fingerprint.
5. Work asks the front for the claim. The front issues it only while the revision
   is current. Claim and focus commit are serialized at the front.
6. Work performs the effect and records the outcome in its database.
7. The front projects the outcome. Frames for an old revision update history and
   receipts but are not emitted as the current focus.

## Stages

Stage names are **Recovered**. The excerpt says each stage had exit criteria and
focus race tests; **the criteria themselves did not survive**, so the ones below are
**Proposed**.

| Stage | Scope (Recovered) | Exit criteria (Proposed) |
| --- | --- | --- |
| 0 | Contracts, seams, a two-folder two-device fixture | Typed operations exist at the connection boundary; legacy behaviour is unchanged on main; variant coverage passes; the fixture runs with two work servers and two devices |
| 1 | Conversation list, create, send, stream, interrupt, focus, approvals | Ordinary desktop screens do all of these against the split front; `Subscribe` serves reset, replay and ack; focus races pass for send and approval |
| 2 | Attachments, including migrated ones | Upload, send and download from the desktop; an owner downloads a migrated attachment with a matching digest and another user is refused by ID and by handle |
| 3 | Files, editor, save, PDF, SyncTeX | The path in [desktop-paths.md](desktop-paths.md) works in split mode, including Sudare reads, conflicts, build status and publication; focus races pass for save and build |
| 4 | Remaining desktop and operator flows | Every row of [routes.md](routes.md) and [events.md](events.md) is implemented or explicitly refused with a typed error |
| 5 | Android daily use | Android enrolls and covers daily conversation, approval and attachment use through the same operations |
| 6 | Offline migration rehearsal and release readiness | Rehearsal on a copy passes, including interruption, corruption, restore and rollback; drift from main is absorbed; the decision to cut over is requested separately |

## Focus race tests

The sequences and pause points are **Recovered**. The expected outcomes are
**Proposed** readings of the SetFocus rules.

Sequences: `A → B → clear`, and `A → B → A`. In the second, the final `A` has a
newer revision, so work queued under the first `A` must not revive.

| Pause point | Expected outcome |
| --- | --- |
| Before dispatch | Stale revision: typed conflict, no effect on either folder |
| After prepare | The prepared, unclaimed work is cancelled |
| At claim | Exactly one of claim and focus commit goes first. Claim first: the effect may finish on the old work server. Focus first: the claim is refused |
| After effect | The effect and its receipt stay with the old work server; nothing is repeated |
| Before reply | The receipt is retrievable by request ID; the reply is not applied to the new focus |
| In the emission queue | Old-revision frames are dropped; barrier, reset, snapshot, `Ready` |

Fault conditions (**Recovered**), each combined with the sequences:

| Condition | Expected outcome |
| --- | --- |
| Duplicate chunks | Applied once, by offset or cursor |
| Missing chunks | Gap detected; resynchronization, never silent loss |
| Backpressure | Bulk traffic does not block control; overload is reported as such |
| ACL revocation | Further reads, claims and emissions are refused; clients learn of the authorization change |
| Restored generation | Old destinations and cursors are refused with a generation mismatch |

## Integration with main (Recovered)

- Integrate in slices taken from the current tip of main.
- Land shared seams on main first.
- Regenerate variant coverage at every integration.

Coverage check:

```sh
python3 -I scripts/split-matrix-coverage.py <revision>
```

It compares the `ClientMsg`, `ServerEvent` and `ClientCommand` variants at the
revision with the rows of the two matrices. It checks presence only, not whether a
row is correct. Current drift is listed in
[parity.md](parity.md#drift-from-main-that-a-split-integration-has-to-absorb).

## Decisions reserved for the user (Recovered)

Only these, and only later:

- When to roll out.
- Which folders and devices to enroll.
- A default, if and only if folder defaults conflict.

## Not recovered

Anything in the original beyond the excerpts: its exit criteria, its own wording of
the matrices, and any section the excerpts do not mention.
