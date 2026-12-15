# Legacy protocol retirement audit

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

The audit uses `docs/split/pruning.md`, `pruning-trace.md` and
`w28-rollout-coverage.md` at `8fe5184`. The implementation baseline is
`94a828c`, which includes reception routing from `ced11bc` and the
post-admission backup fix from `9fe22c1`. Desktop discovery was then changed
in `8734db4` on `retire-legacy-split-v1`. Reconcile it against the routing
rehearsal recorded at `94a828c`: that report pins its tested revision to
`f8a4625`, and verifies enrollment, folder/thread discovery, creation, scoped
ownership, history access and restart persistence. It does not establish live
feed, prompt, approval/settings or update-distribution parity. The synchronized
release updates reception, all work servers, desktop and Android together. Retiring a wire
path requires a working replacement at each supported caller and evidence
that its persisted inputs can still be read or imported.

The [split desktop caller audit](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/docs/split/desktop-caller-verification.md#split-desktop-caller-retirement)
maps these inventory rows to retained captures and fixture results from
the integrated desktop branch.

## Split v1 request rehearsal

The Android call sites and device assertions are pinned to
`d2d3e641da4fc1d8f7f17363dcf21417d4100927:docs/split/android.md`.
The work-job feed comes from `392220f`, integrated here as `a1b51c1`.
The request implementation is `9c74ae2762d246b94f5f4219b973b51ebd64bfd4`.
The offline-import rehearsal and schema assertion are in
`ed4afc1f29f24a7a3c945762b189561d27830e2b`. The final work-fixture assertions are at
`f66a8ea71332a73010848421cf435e6693143816`.

| Caller | Split v1 result | Remaining retirement evidence |
| --- | --- | --- |
| Desktop composer and Android `Prompt`, `PromptWithAttachments` | Authenticated `Speak` returns `Unsupported` on the original connection and after reconnect with the same request and message IDs. WorkService has no `Speak` method. | Reception needs a conversation execution path that accepts and replays the durable prompt, binds the intended focus, resolves attached inputs and delivers the model's reply. Android assertion 3 remains open. |
| Desktop stop and Android `interrupt` | `Stop` for a focus-bound work job reaches the owning server's `Cancel` method. A stale job revision conflicts. The current revision moves the fixture job to `Cancelling` and returns the same acknowledgement on retry after reconnect. Reusing the request ID with a different revision or after a focus change conflicts. | The work ledger confirms cancellation. The synthetic executor reports terminal `Cancelled` after its completion signal. A running conversation model still needs a cancellation path and a check for late output. Android assertion 3 remains open. |
| Desktop and Android update delivery | The control and bulk listeners return HTTP 426 for `/client/windows-x86_64/manifest` and `/android/stable/download.apk`. No split update discovery or download route is defined. The split distribution profile verifies a release set before admission. | Exercise discovery, download, channel selection, signature checks and retained endpoint preferences through a signed client update. The local package trial covers handoff. |
| Android `GetThreadJob`, `GetThreadToolDetails`, `StopWorker` | `GetJob` looks up the current work job by thread, focus revision and job ID. The owning server verifies the principal and the originating reception and conversation. A different user or work owner cannot read the job. Public `Cancel` also acknowledges the current, focus-bound job. `ReadLog` returns `Unsupported`. | Detail views still need logs and tool result correlation. The Android caller needs to send the selected thread and focus revision and apply the response to its original job. This covers part of assertion 7. |
| Android approval panel, queue and notification action | `GetApproval` returns a known-ID pending work approval for the owner and denies another user. `ResolveApproval` returns `Unsupported`. | The approval feed and work decision delivery are still required. The Android assertion 6 foreground and background workflows remain open. |
| Android permissions and worker policy | `GetSettings` and `UpdateSettings` serve user and thread overrides, including CAS conflicts, inheritance, retry and restart persistence. A second user cannot read or write the thread's settings. | Permission modes, saved shell grants, account state and shared settings sources still need callers and semantics. Assertion 7 remains partially covered. |
| Android attachment composer and desktop attachment download | `BeginUpload`, `GetUploadPosition`, bulk upload and `CommitUpload` cover transfer and recovery. `ReadHistory` returns the stored attachment ID and a fresh scoped download handle. The W28 D13 fixture from `4722a2e` exercises restored history, the SHA-256 digest, owner-only access and rejection of the prior generation's handle and history cursor. A second rehearsal repeats the public download on a store created by the offline importer, backed up and restored. | The Android composer still needs to use the split transport for the ordinary attachment workflow and pass the committed attachment to `Speak`. The signed-device portion of assertion 5 remains open. |

The three-process fixture launches reception and two independent work servers.
It checks the job snapshot and `Stop` through reception, the work store's
state transition, and the job feed across a focus change and reconnect. The
job feed exposes the owning work server's events. At `f66a8ea` the Android
`ViewReady` fixture was compared against a live frame. The
[live delivery rehearsal](../split-live-conversation-delivery.md) records
the later integration of transcript, activity, notification and approval
publishers with the same public request routes.

The Android connection work at `fb95b0c` and the approval lookup and upload
wire helpers at `ef82256` are separate caller evidence. This audit checkout's
Android repository still opens the legacy WebSocket. The Kotlin fixtures and
server request tests leave the installed Android assertions open.

## Verification by revision

The Rust checks ran on Linux under WSL2 with `offline-migration`. The server
build ID was set to the full SHA in each run. The shared Cargo target picked
up stale generated protobuf bindings during concurrent builds. The results
below use a private Cargo target with regenerated bindings.

| Revision | Command or suites | Outcome |
| --- | --- | --- |
| `ed4afc1` | `split_transport` | 22 passed. The opt-in work-link helper was ignored. This includes authenticated request outcomes, control and bulk updater rejection, and the D13 restore fixture. |
| `ed4afc1` | `split_front_store`, `split_import_front`, `split_import_work`, `split_restore`, `split_cutover` | 27 passed across the five suites. |
| `ed4afc1` | `cargo test -p secretaire --features offline-migration --bin secretaire split_import_front` | 9 passed. The kill-test child is invoked by its parent. The restored offline import returned the expected attachment bytes and digest to the owner. The other enrolled user received `NotFound` for history and HTTP 404 for the owner's handle. |
| `ed4afc1` | `cargo test -p secretaire --features offline-migration --lib release::split::tests` | 22 passed. This includes signed manifest and publisher boundary tests. |
| `f66a8ea` | `split_local`, `split_work_store` | 7 and 11 passed respectively. The crash-test child is invoked by its parent. The three-process check verified owner routing, stale job and focus rejection, cancellation, reconnect replay, and isolation from the other work server. |
| `9c74ae2` | Android `:app:testDebugUnitTest` filtered to `RemoteRepositoryTest`, `AndroidUpdaterTest`, `SplitContractFixtureTest` and `SplitReviewFixtureTest` | 55 passed. The Kotlin protobuf code was regenerated from this revision. |

The first `ed4afc1` integration run also reached the final work ledger
check. Two assertions still expected success for the cancelled job and
schema 8 for a migrated work store. The `f66a8ea` replay verifies the
updated expectations and exercises public `Cancel` and stale requests
after a focus change.

## Entry points and remaining callers

| Entry point or compatibility path | Caller and split dependency | Retirement status |
| --- | --- | --- |
| `/ws`, desktop split protocol detection | The split desktop connector used HTTP/2 `GET /ws` and treated 426 as a successful probe. It now uses `Register` for enrollment and an authenticated `ListThreads` call when reopening a saved enrollment. | The split desktop probe is retired. The split front's HTTP/2 426 response still serves stale-client rejection. |
| `/ws`, legacy session and workspace discovery | The monolithic desktop connector and Android `RemoteRepository` open a WebSocket and use JSON `Hello/Welcome` (Android advertises 82 and accepts server protocol 18 or higher), `InWorkspace` and workspace selection. The split desktop chooser now lists `ListFolders` and `ListThreads` and opens the selected conversation with `ReadHistory`. Reception also runs `CreateThread`; the existing desktop composer and Android new-thread/prompt actions still need their split callers. Android's generated protobuf and framing classes do not connect its repository to the split front. | Active. Move Android enrollment, discovery and reconnect, and the legacy desktop operations below before removing the monolithic listener. |
| Card bulk projection and document routes | Desktop deck and manuscript paths use `SelectDeck/SelectPaper`, `DeckCardsChanged/Document`, and `/deck/cards`, `/deck/card`, `/deck/prose`, and `/deck/diagnostics`. The pre-71 `Cards` full-body projection is negotiable legacy behavior. Current card and manuscript UI still needs summaries, lazy content, diagnostics, invalidation, save/build/PDF and comments. The `SaveCard` and `SaveFile`/`Saved` retirement candidates depend on the editor and conflict-handling migration. `RemoveComment` is the old desktop fallback for `Trash`; trash, restore and comment updates have current callers. | Retire the full-body projection and direct-delete fallback with the old desktop transport after the corresponding current workflows have working split routes. |
| Workspace browser, sidebar and drafts | Desktop calls `BrowseWorkspace/CompleteWorkspacePath/OpenWorkspace` and older servers get the pre-15 presentation. `ListFolders` covers registered folder discovery and `QueryTarget` covers explicit file targets. Folder registration/browsing, server sidebar row state, local `ImportSidebarRows`, and `WorkspaceRequest` draft recovery still have separate semantics. The `LegacyDesktop` request surface is tied to the path for recovering drafts on the original thread. The `Handoff` screen also has its own requests, history and generated artifacts. | Active. Local closed-row state and drafts must be imported with original IDs, including on an offline device when it next updates. |
| History replay and feed | Desktop `chat_history` and Android `RemoteRepository` use selected-thread tail/pages, sequence/cursor recovery and legacy replay. Reception serves `ReadHistory` and the work-job `Subscribe` stream. | Active for live conversation history, notification invalidation, acknowledgements and approval delivery. See Android assertions 2, 4 and 8 at `d2d3e64:docs/split/android.md` and the feed contract at `9f3569a:docs/split/events.md`. |
| Prompts, attachments, and cancellation | The split transport covers attachment transfer and restored history reads. `Stop` routes a work job cancellation through reception. | Active for `Speak`, model cancellation and ordinary desktop and Android composer integration. |
| Approvals, permissions, account state and settings | Reception exposes known approval IDs and scoped settings overrides. The legacy callers also require approval delivery and decisions, account state and permission management. | Active for the remaining workflows in the endpoint rehearsal. Preserve existing on-disk permissions and credentials through migration. |
| Legacy HTTP bytes and editor routes | Desktop file, image, exploration, source, editor and manuscript callers use the routes inventoried in `crates/secretaire/tests/fixtures/split_inventory_http.txt`. Split `QueryTarget`, `OpenArtifact` and `ReadHistory` expose supported reads. | Active for editor, preview and card/render callers and desktop attachment integration. The server-side migrated attachment read is exercised separately. |
| Desktop and Android update distribution | Desktop `/client/` and Android `/android/{channel}/{asset}` are legacy distribution paths. The split release set is assembled and verified under `docs/split-release-preflight.md`. | Active until signed desktop and Android clients can discover and download their artifacts, including dormant-device recovery and rollback followed by re-cutover. |
| Worker and tool HTTP paths | Legacy `/mcp`, full-approval settings/execution services and the blind-editor route have tool, assistant or review callers beyond the desktop and Android session. | Require caller-level replacement evidence. The split client gate alone cannot retire these paths. |

The public RPC implementation is in
[`front/public.rs`](../../crates/secretaire/src/front/public.rs).
The legacy router and dispatch live in
[`secretaire/src/main.rs`](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/secretaire/src/main.rs). For
Android, compare [`RemoteRepository.kt`](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/android/app/src/main/java/dev/labgui/remote/RemoteRepository.kt)
with the generated split classes and update code. The three-process
rehearsal verifies [reception-side routing](../split-reception-routing.md).

## Existing data and rollback

The release and the offline importer have different entry points. Build
the importer with `offline-migration` and use the pinned snapshot and
mapping with stopped source writers and reserved target identities.
Use the split-store backup/restore and cutover commands for isolated
rehearsals. Admission and restoration verify store identity and
generation. A runtime check must also verify the logical data exposed
after import and restore.

The implementation keeps the existing storage readers and importers.
The W28 fixture specifications D01–D13 still apply. CLI and process
tests can verify the synthetic cases they exercise. Production readiness
also requires a matched rollback revision and restore point for every
participant, including device-local settings, drafts and sidebar state.
An installed Android build and full cross-device rollback require their own
evidence.

## Earlier verification on Linux under WSL2

The feature-enabled server suites passed 46 tests on the implementation
baseline. The ignored work-link helper requires a separate fixture.

| Suite | Passed | Observed behavior |
| --- | ---: | --- |
| `split_local` | 7 | Three independent processes, folder/thread discovery, creation, authorization and restart, plus receipt and store-binding checks. |
| `split_transport` | 18 | Split pairing, stale HTTP/2 route rejection, scoped history and byte grants, upload completion and interrupted recovery. |
| `split_import_front` | 2 | Required CLI options, mapped and unmapped thread ownership, initial focus and imported evidence checks. |
| `split_import_work` | 10 | Import evidence, replay and tampering checks, plus backup and restore of a migrated work store after admission and live uploads. |
| `split_restore` | 6 | Both store roles restore from a live backup, with in-progress writes excluded and invalid witnesses or generations rejected. |
| `split_cutover` | 3 | Ready/commit/ack recovery, selection of the previous release and restored outbox reconciliation. |

```sh
env -u FUZUKUE_SERVICE -u FUZUKUE_SELF_UPDATE_READY -u FUZUKUE_SELF_UPDATE_SOURCE \
  bash scripts/worker-cargo.sh test --locked -p secretaire --features offline-migration \
  --test split_local --test split_transport --test split_import_front \
  --test split_import_work --test split_restore --test split_cutover
```

The desktop headless build used the same reception and two-work-server
fixture. `scripts/shot.sh --split-settings` exercised fresh enrollment
and a saved credential with the pairing code absent. In both cases the
desktop listed the two folders and two owned conversations, populated
the selected folder ID, and read history for the selected conversation.

These runs use synthetic server data. The synchronized rollout gate still
needs signed client runs, per-device local-data migration and a matched
multi-role rollback and re-cutover rehearsal using identified restore points.
