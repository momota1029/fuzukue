# Android ordinary operations: implementation and device assertions

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

Android source is traced at **`ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995`**.
Split source is **`3e165c3aa149d1b8e441102b53aaf62c685f4a6b`**;
the recovered matrices are from `9f3569a`. Android paths below are relative to
`android/app/src/main/java/dev/labgui/remote/`; split paths are relative to
`crates/`. Line numbers are revision-specific. This is a source inventory and
a proposed device test plan, not a report of device results. Matrix route,
carrier and stage labels are reconstructed judgments, not proof of support
([routes](routes.md), [events](events.md), [parity](parity.md)).

## Transport and scope

Android uses JSON over an OkHttp WebSocket, normally `/ws`, with an optional
bearer token (`RemoteRepository.kt:221-230, 580-583, 1183-1193`). On open it
sends `Hello`, including workspace and optional transcript resume information
(`RemoteRepository.kt:656-675`); it advertises protocol 82 and minimum 18
(`Protocol.kt:21-23`). `Welcome` negotiates a version and capabilities; an
incompatible version is fatal (`RemoteRepository.kt:711-735`). Workspace
operations are wrapped in `InWorkspace` and require a sendable workspace
(`RemoteRepository.kt:574-578`). Inbound frames decode before dispatch;
wrong-workspace and old sequence events are rejected, with a notification
exception (`RemoteRepository.kt:680-685, 755-764`). Unknown event types are
represented by `Unknown` (`Protocol.kt:340-341, 486-493`).

This is not the split protobuf public client: the split front's explicit public
operations and its unsupported fallback are in `secretaire/src/front/public.rs:246-363`.
The candidate has no demonstrated Android split transport or adapter. Thus even
where the split server has an analogous operation, the legacy Android path is
not an end-to-end split implementation. The matrix is a comparison of semantics,
not wire compatibility.

## Operation inventory

`MainActivity.kt:165-181` binds the UI callbacks to the repository methods.
The table follows those callbacks through request and state handling. Events
listed are principal responses, not an exhaustive protocol inventory.

| Visible operation and UI | Android request and event path | Comparison with recovered split matrices |
| --- | --- | --- |
| Connect, reconnect, choose workspace (`RemoteUi.kt:298, 561-599`) | `connect` validates URL and bearer; `Hello`/ `Welcome` negotiate; `switchWorkspace` sends `SwitchWorkspace` (`RemoteRepository.kt:221-230, 376-382, 656-675, 711-735`). `Workspaces` populates choices and `WorkspaceSelected` resets selection and replay state when appropriate (`:774-805, 824`). | Split desktop enrollment uses `Register`; folder/workspace selection is not equivalent to legacy switch ([parity](parity.md)). No Android enrollment caller is shown. |
| Select thread and page older history (`RemoteUi.kt:561-599`) | Selection is local; scoped servers request `GetThreadTail` and, when supported, `GetThreadJobs`; older pages use `GetThreadHistory` with request ID, cursor and generation (`RemoteRepository.kt:272-276, 311-335, 347-360`). `ThreadTail` matches the pending request, `ThreadHistory*` and `ThreadSync` manage replay and paging (`:892-912, 955-989`; `TranscriptHistory.kt`). | Split `ReadHistory` works for a known thread ID, but the recovered parity inventory says no thread list or live updates. It is not Android's legacy tail/page protocol ([parity](parity.md), [routes](routes.md), [events](events.md)). |
| New thread | UI button calls `newThread` (`RemoteUi.kt:599`); `NewThread` sets creating state only after send; `ThreadCreated` selects its ID (`RemoteRepository.kt:384-388, 997-1000`). | `CreateThread` has a split wire shape, but is listed as missing from the candidate public implementation ([parity](parity.md)). |
| Send and stop a turn | Composer clears its draft only when `onSend` succeeds; stop invokes callback (`Composer.kt:112, 161-169`). `prompt` checks thread, text and ready attachments, sends `Prompt` or `PromptWithAttachments`, tracks a pending outbox; `interrupt` sends only for a running turn (`RemoteRepository.kt:391-420`; `Protocol.kt:474-476`). `InThread` events reduce timeline and acknowledge prompt echoes (`RemoteRepository.kt:1020-1040`; `Timeline.kt`). | `Speak`, `Stop`, and `ClientDelta` are wire shapes, not implemented public chat/streaming at this candidate ([parity](parity.md)). Do not infer a delivered message from WebSocket send success alone. |
| Attach a file or image | Picker/camera (`Composer.kt:207-224`); prepared bytes are sent in base64 `UploadAttachment` chunks with ID, offset, session and upload key; progress/result drive the draft, failure may send `CancelAttachment` (`Attachments.kt:226-265`; `RemoteRepository.kt:766-772`). Ready paths are included in the prompt. | Split `BeginUpload`, `GetUploadPosition`, bulk bytes and `CommitUpload` exist server-side; recovered parity identifies no split desktop upload caller. They are not the Android chunk messages ([parity](parity.md), [routes](routes.md)). |
| Approval, including queued decisions | Approval panel invokes allow/deny (`RemoteUi.kt:804, 1264-1280`); `Resolve` or `DecideFolderAccess` handles legacy notices. Queue decisions send one `DecideApproval` per selected eligible item with distinct request IDs (`RemoteRepository.kt:432-469`). Queue snapshots/changes and decision results update the dock; `ApprovalRequested` and `ApprovalResolved` update notices (`:805-823, 1001-1018`). Notification actions also call the repository (`ConnectionService.kt:44-84`). | Split can look up a known approval ID; discovery and decision remain missing, despite a `ResolveApproval` wire shape ([parity](parity.md)). |
| Job/tool detail and stop worker | UI callbacks request details and stop (`MainActivity.kt:168-173`). `GetThreadJob`, `GetThreadToolDetails`, and `StopWorker` are guarded by selection, capabilities or active state (`RemoteRepository.kt:279-309, 423-429`). Responses match workspace and request/session/item or job before updating state (`:913-944`). | The matrices classify jobs/worker controls as missing or partial; split wire names alone do not establish Android support ([parity](parity.md), [events](events.md)). |
| Permission and shell/worker approval policy | Settings callbacks (`MainActivity.kt:178-181`) send `RememberShellApproval`, `RevokeShellApproval`, `SetPermissionMode`, or `SetWorkerApprovalPolicy` with local guards (`RemoteRepository.kt:540-563`). `PartnerDefaults` and policy events refresh state (`:824-839`). | Split settings have partial wire coverage; the recovered inventory identifies no grant equivalents ([parity](parity.md)). |

Selection-scoped replay buffers saved transcript events and applies them only
after synchronization; history replies are correlated to pending requests
(`RemoteRepository.kt:892-912, 1020-1032, 1101-1108`). Connection failures
including 401/403 are surfaced; malformed frames are fatal
(`RemoteRepository.kt:680-705`). These details matter when designing migration:
replacing only the send path would leave state reconciliation and isolation
unimplemented.

## Reconciliation with the split baseline

This inventory is included alongside the recovered route and event matrices; the
matrices remain the source of split-side classifications. The route matrix is a
reconstruction from `3e165c3`, not a demonstrated Android transport. Read the
columns together: Android `Request`/`Event` names are legacy JSON protocol names,
while the split carrier column describes protobuf or front operations.

| Android flow in this inventory | Split matrix anchor | Baseline reading |
| --- | --- | --- |
| Connect, workspace switch and thread selection | `Register`, `SetFocus`, `ReadHistory` in [routes](routes.md) | Registration and focus belong to the split front. `ReadHistory` is a split operation with a thread ID typed by hand in the recovered route evidence; this does not establish an Android caller or equivalent workspace-switch behavior. |
| Thread creation and message/turn control | `CreateThread` and the route rows for conversation actions in [routes](routes.md); live event variants in [events](events.md) | Similar intent does not make the legacy `NewThread`, send, or interrupt messages wire-compatible with split commands. The event matrix has 183 server-event variants, but at `3e165c3` the desktop exposes only the listed history/error views; it does not supply Android live-event parity. |
| Older history and reconnect replay | `ReadHistory` in [routes](routes.md); history-family events in [events](events.md) | Keep request/reply and event-stream evidence distinct. The split API's history result is not proof that the Android timeline, pagination cursor, stale-generation handling, or reconnect behavior is implemented. |
| File attachment and upload | `BeginUpload`, `GetUploadPosition`, `CommitUpload` in [routes](routes.md) | These split API operations can be exercised independently. They do not establish an Android adapter, UI completion state, or end-to-end byte parity. |
| Approval lookup and decisions | `GetApproval` in [routes](routes.md); approval-related variants in [events](events.md) | A known-ID lookup is not equivalent to Android's approval feed, queued decisions, notifications, or result correlation. Keep those as separate client and server checks. |
| Tool/job details and permission mode | Corresponding route and event rows in [routes](routes.md) and [events](events.md) | The matrix's per-variant carrier, route, authorization, and stage assignments are reconstructed judgments. Do not infer support from matching names or semantics. |

The inventory was first recorded at `d2d3e64` and traces Android source revision
`ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995`; its split comparison is pinned to
`3e165c3aa149d1b8e441102b53aaf62c685f4a6b`. The matrix baseline is
`9f3569a255aaf24fa9a652cf490a3485b92e9d2e`. These are independent evidence
revisions; line numbers remain local to the cited source revision. No route,
event, authorization, or stage reconstruction here upgrades an implementation
gap into tested support.

## Proposed device assertions

Run these on a disposable legacy server at `ae2a59c`, with two workspaces and
two threads, and an independently observable request/event log. Reset fixture
state between cases. Record device/API level, app build SHA, server SHA, protocol
negotiation, action, wire evidence, visible result and cleanup. These are
**assertions to run**, not recovered W28 results or claims of a device run.

1. Connect with valid credentials: observe `Hello` and `Welcome`, workspace
   list and usable thread screen. Invalid credentials produce a visible failure;
   an incompatible protocol does not enter a sendable state. Disconnect and
   reconnect and check the restored workspace and transcript without duplicates.
2. Switch from workspace A to B and select a thread; verify the sent workspace
   ID and displayed list/history belong to B. Deliver a delayed A event and
   confirm it cannot alter B. Select another thread during a pending history
   request; an obsolete or mismatched reply must not replace its content.
3. Create a thread, confirm `NewThread` and `ThreadCreated` select the new ID.
   Send a distinctive message; observe the correct workspace/session request,
   pending UI, server echo and eventual timeline, with no duplicate after
   reconnect. Interrupt an active turn and observe its stopped state; do not
   treat a successful socket write as the completed operation.
4. Load older history twice and verify ordering, no duplicates, and the correct
   cursor/request correlation. Exercise reconnect during a page and a stale
   generation; verify the UI recovers rather than mixing pages or workspaces.
5. Attach a small known file, verify chunk offsets, completion and returned
   path, then send it and compare received bytes to the fixture. Cancel or
   disconnect mid-upload and verify the visible failure/retry and that no
   unrelated thread receives the attachment.
6. Trigger an approval in the selected thread. Allow and deny separate
   requests; check the ID, result and disappearance from the dock. For a
   queued batch, verify one correlated decision per eligible request; retry a
   failure and ensure an already resolved item is not decided twice. Exercise
   notification action with the app backgrounded and return to the right
   workspace/thread.
7. Open a deferred job and tool details, check that the response belongs to
   the requested item, and stop an active worker. Change selection before a
   late response; check it cannot appear in the newly selected thread. A matching
   job response may update its original thread. Change permission mode and
   verify the displayed value follows the server event.
8. For split candidate testing, use a separately provisioned split fixture and
   identify whether the build contains a new Android adapter. At these pinned
   revisions expect no Android split end-to-end path. Test `ReadHistory`,
   known-ID approval lookup and upload at the split API separately; their
   server-side success must not be reported as Android UI parity. A split
   migration should repeat cases 1–7 and explicitly test unsupported operations,
   ownership denial and cross-workspace isolation.

No device, emulator, build, or integration test was run for this inventory.
