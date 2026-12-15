# Split route matrix: client requests

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

Legacy protocol: `ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995`. Split candidate:
`3e165c3aa149d1b8e441102b53aaf62c685f4a6b`.

This matrix was rebuilt after the original files under `target/` were lost. The
variant list and line numbers come from the source. The ownership group of each
variant follows
`3e165c3:crates/secretaire/tests/fixtures/split_inventory_ws.tsv`. The route,
authorization, proposed split operation and stage are **reconstructed
judgements**. Review them before implementing against them.

## Legend

Route (owner of the effect):

| Code | Meaning |
| --- | --- |
| F | Front database: identity, folder catalog, conversations, transcript, attachments, focus, approvals, receipts |
| W | One work database per physical folder: execution, jobs, artifacts. The filesystem is authoritative for files, Git, cards and builds |
| F→W | Front authorizes, resolves the destination and relays to one work server (or several, for fan-out reads) |
| F⇄W | Correlated records on both sides |

Authorization:

| Code | Meaning |
| --- | --- |
| U | Device and user check |
| T | U plus conversation ownership or capability |
| D | Front folder grant, plus work-side verification of delegation, data generation, canonical path, policy and approval |
| TD | T and D, plus the thread focus fence |
| O | Operator |

Split status at `3e165c3`:

| Status | Meaning |
| --- | --- |
| e2e | The split desktop can perform an equivalent action end to end (possibly narrower; see the note) |
| server | A server path implements the operation, with no split desktop caller |
| wire | A protobuf shape exists, and the server answers `Unsupported` or never emits it |
| none | No split wire shape |
| n/a | Replaced by a structural feature of the split protocol |

A `wire` operation may already have a store-level implementation, such as thread
creation and saved views in the front store
(`3e165c3:crates/secretaire/tests/split_context.rs`). It is still unreachable over
RPC.

Independently of this column, the split desktop connection drains every legacy
`ClientMsg` without sending it
(`3e165c3:crates/fuzukue/src/conn.rs:1115-1124`). The front dispatcher handles
`Register`, `ReadHistory`, `GetApproval`, `OpenArtifact`, `SetFocus`,
`BeginUpload`, `GetUploadPosition` and `CommitUpload`, and answers every other
operation `Unsupported`
(`3e165c3:crates/secretaire/src/front/public.rs:237-365`). The work dispatcher
handles `Health`, `Query`, `OpenArtifact`, `BeginUpload`, `GetUploadPosition` and
`CommitUpload` (`3e165c3:crates/secretaire/src/work/dispatch.rs:360-474`), and
`Query` serves only `CheckDirectory` and `ReadFile` (`:207-270`).

"Split operation" names a `ClientService` operation from
`3e165c3:crates/fuzukue-proto/proto/fuzukue/split/v1/client.proto:13-45`, with the
`WorkQuery` or `WorkOperation` case where relevant
(`work.proto:100-112`, `:275-288`). `+name` marks an operation or field that has to
be added.

Stages follow [design.md](design.md#stages): 0 contracts, 1 conversation,
2 attachments, 3 files/editor/PDF, 4 remaining desktop and operator flows,
5 Android daily use, 6 migration rehearsal and release readiness.

Columns: "Decl" is the line in `ae2a59c:crates/fuzukue-proto/src/lib.rs`.
"Handler" is the first reference in `ae2a59c:crates/secretaire/src/main.rs`; for
some variants it is a shared admission check ahead of the handling arm.

## `ClientMsg` (152 variants)

### Connection (16)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Hello` | 1306 | 1195 | F | U | `Register`, then `Subscribe` with `FeedHello` | e2e for `Register`; `Subscribe` wire | 0 |
| `InWorkspace` | 1361 | 2488 | per inner request | per inner request | explicit `DirectoryRef` / `WorkScope` on each request | n/a | 0 |
| `SetLocale` | 1329 | 2699 | F | U | `+SettingKey` locale or `FeedHello` field | none | 1 |
| `ListWorkspaces` | 1332 | 2811 | F | U | `ListFolders` | wire | 1 |
| `SwitchWorkspace` | 1340 | 2951 | F | U | `ListViews` / `OpenView` / `ListThreads` | wire | 1 |
| `WatchWorkspaceSidebars` | 1342 | 2942 | F | U | `Subscribe` with `ViewSelection` | wire | 1 |
| `OpenWorkspace` | 1339 | 2951 | F→W | U, D | `+RegisterFolder` (path verified by the work host) | none | 4 |
| `RemoveWorkspace` | 1333 | 2801 | F | U, D | `+UnregisterFolder` | none | 4 |
| `CreateWorkspace` | 1359 | 2877 | F⇄W | U, D | `+CreateFolder` on the host, then register | none | 4 |
| `CompleteWorkspacePath` | 1346 | 2814 | F→W | U, D | `+HostPathComplete` | none | 4 |
| `BrowseWorkspace` | 1347 | 2823 | F→W | U, D | `+HostBrowse` (`list_files` needs a registered directory) | none | 4 |
| `SetSidebarRows` | 1343 | 2906 | F | U | `+SidebarRows` (`SaveView` holds only a name and folder IDs) | none | 4 |
| `ReopenSidebarMemos` | 1344 | 2906 | F | U | `+SidebarRows` | none | 4 |
| `ImportSidebarRows` | 1345 | 2907 | F | U | `+SidebarRows` or offline import | none | 4 |
| `WorkspaceRequest` | 1288 | 2557 | F | U | `+WorkspaceRequest` | none | 4 |
| `WorkspaceRequestSurface` | 1290 | 2547 | F | U | `+WorkspaceRequest` surface state | none | 4 |

### History (18)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `NewThread` | 1449 | 3360 | F | U | `CreateThread` | wire | 1 |
| `GetThreadTail` | 1559 | 3496 | F | T | `ReadHistory` | e2e (thread ID typed by hand; byte bodies show only a size) | 1 |
| `GetThreadHistory` | 1575 | 3499 | F | T | `ReadHistory` with a page token | e2e (same limits) | 1 |
| `GetThreadHistoryFrom` | 1566 | 3504 | F | T | `ReadHistory` `+ordinal anchor` | none | 1 |
| `GetThreadToolDetails` | 1564 | 3487 | F | T | `ReadHistory` body handle `+tool item detail` | none | 1 |
| `NewAttachedThread` | 1450 | 3360 | F | U, D | `CreateThread` with `initial_focus` `+deck attachment` | wire (focus only) | 4 |
| `AttachThread` | 1451 | 4698 | F | T, D | `+ThreadAttachments` | none | 4 |
| `DetachThread` | 1452 | 4699 | F | T, D | `+ThreadAttachments` | none | 4 |
| `EditThread` | 1453 | 2884 | F | T | `+EditThread` with a base revision | none | 4 |
| `RenameThread` | 1462 | 4697 | F | T | `+EditThread` | none | 4 |
| `ArchiveThread` | 1463 | 3540 | F | T | `+EditThread` | none | 4 |
| `PinThread` | 1464 | 3545 | F | T | `+EditThread` | none | 4 |
| `Trash` | 1334 | 2795 | F⇄W | U, T | `+Trash` (conversations at front; folder artifacts at work) | none | 4 |
| `RewriteReply` | 1335 | 2806 | F | T | `+RewriteReply` | none | 4 |
| `GetThreadArtifacts` | 1557 | 3533 | F→W | T | `+ThreadArtifacts`, then `OpenArtifact` | none | 2 |
| `GetThreadJobs` | 1561 | 3467 | F | T | `Subscribe` job projection | wire | 4 |
| `GetThreadJob` | 1568 | 3509 | F⇄W | T | `GetJob`, `ReadLog`, `Subscribe` | wire | 4 |
| `GetThreadJobReport` | 1562 | 3480 | F⇄W | T | `GetJob`, `ReadLog` | wire | 4 |

### Conversation (10)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Prompt` | 1363 | 2509 | F⇄W | TD | `Speak` `+focus_revision` | wire | 1 |
| `DurablePrompt` | 1364 | 2498 | F | TD | `Speak` with stable message and request IDs; `+revise/cancel` | wire (send only) | 1 |
| `ListDurablePrompts` | 1365 | 2534 | F | U | `GetRequest`, receipt projection | wire | 1 |
| `Interrupt` | 1466 | 3076 | F⇄W | T | `Stop` | wire | 1 |
| `StopThread` | 1467 | 4917 | F⇄W | T | `Stop`, `Cancel` | wire | 1 |
| `AnswerQuestion` | 1587 | 2602 | F⇄W | T | `+AnswerQuestion` (`ResolveApproval` is allow/deny only) | none | 1 |
| `PromptWithAttachments` | 1448 | 3370 | F⇄W | TD | `Speak.attachments` `+focus_revision` | wire | 2 |
| `RolePrompt` | 1416 | 3609 | F⇄W | TD | `Speak` `+role and worker target` | none | 4 |
| `CompactSession` | 1582 | 3550 | F | T | `+Compact` | none | 4 |
| `ResumeNow` | 1584 | 5015 | F | T | `+Resume` | none | 4 |

### Authority (9)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ListPendingApprovals` | 1330 | 2563 | F | U | `Subscribe` approval projection | wire (`GetApproval` by known ID is e2e) | 1 |
| `DecideApproval` | 1331 | 2570 | F⇄W | T | `ResolveApproval`; work consumes via `ApplyDecision` | wire | 1 |
| `Resolve` | 1586 | 5027 | F⇄W | T | `ResolveApproval` | wire | 1 |
| `DecideFolderAccess` | 1383 | 2577 | F⇄W | T, D | `+FolderAccessDecision` | none | 1 |
| `ListFolderGrants` | 1370 | 2576 | F | T | `+FolderGrants` | none | 4 |
| `AddFolderGrant` | 1374 | 2576 | F⇄W | T, D | `+FolderGrants` | none | 4 |
| `RevokeFolderGrant` | 1379 | 2577 | F⇄W | T | `+FolderGrants` | none | 4 |
| `RememberShellApproval` | 1387 | 3575 | F⇄W | T, D | `+ShellRules` | none | 4 |
| `RevokeShellApproval` | 1392 | 3575 | F⇄W | U, D | `+ShellRules` | none | 4 |

### Intake (6)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `UploadAttachment` | 1419 | 2999 | F | T | `BeginUpload` (conversation), bytes `PUT`, `GetUploadPosition`, `CommitUpload` | server | 2 |
| `CancelAttachment` | 1445 | 3350 | F | T | `+AbortUpload` | none | 2 |
| `FolderAttachment` | 1426 | 2979 | F⇄W | TD | `BeginUpload` (directory target); `+manifest and folder reference` | server (single file only) | 2 |
| `FileInbox` | 1427 | 3032 | F⇄W | TD | `+FileAttachment` (front blob to work directory) | none | 2 |
| `SaveScreenshot` | 1446 | 2679 | F⇄W | TD | `+SaveScreenshot` | none | 4 |
| `ClientScreenshotResponse` | 1447 | 2676 | F | U | `+ScreenshotResponse` | none | 4 |

### File (9)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ListFiles` | 1348 | 2847 | W | D | `QueryTarget` `list_files` | wire | 3 |
| `ListWorkspaceFiles` | 1349 | 2830 | F→W | D | `QueryTarget` `list_files` `+document filter` | wire | 3 |
| `FindFiles` | 1356 | 2847 | W | D | `QueryTarget` `search_files` | wire | 3 |
| `ResolveFile` | 1357 | 2847 | W | D | `+ResolvePath` (path and deck to `FileRef`) | none | 3 |
| `NewDocument` | 1358 | 2870 | W | D | `SubmitTarget` `write` `+create` (`ScopedWrite` needs a base digest) | wire | 3 |
| `SaveFile` | 1484 | 4977 | W | D | `SubmitTarget` `write` | wire | 3 |
| `Git` | 1336 | 3447 | W | D | `QueryTarget` `git`; `PrepareTarget` / `SubmitTarget` `git` | wire | 4 |
| `History` | 1337 | 3444 | W | D | `QueryTarget` `git` history | wire | 4 |
| `BranchReview` | 1338 | 3434 | F⇄W | D | `QueryTarget` `git`; `SubmitTarget` `git` merge | wire | 4 |

### Manuscript (27)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SaveSource` | 1485 | 3271 | W | D | `SubmitTarget` `write` `+shared source-save handler` (format, history, auto-build) | wire | 3 |
| `ResolveTex` | 1486 | 3231 | W | D | `+ResolveTex` query | none | 3 |
| `LspBuffer` | 1504 | 3218 | W | D | `+LspBuffer` (unsaved overlay) | none | 3 |
| `LspRequest` | 1505 | 3221 | W | D | `QueryTarget` `lsp` | wire | 3 |
| `EditorClosed` | 1506 | 3293 | W | D | `+EditorClosed` | none | 3 |
| `TexForwardSync` | 1503 | 3224 | W | D | `+SyncTeXForward` query | none | 3 |
| `LocatePdf` | 1481 | 3191 | W | D | `+SyncTeXInverse` query | none | 3 |
| `GetPaperPdfMap` | 1482 | 3208 | W | D | `+PdfMap` query | none | 3 |
| `SelectDeck` | 1508 | 3182 | F→W | D | explicit directory on each request `+deck snapshot query` | none | 3 |
| `BuildPaper` | 1516 | 4927 | W | D | `PrepareTarget` / `SubmitTarget` `build`; publish the PDF as a work artifact | wire | 3 |
| `CancelBuild` | 1517 | 4936 | W | D | `Cancel` | wire | 3 |
| `SaveCard` | 1513 | 3301 | W | D | `+SaveCard` (card part, base digest, TeX check) | none | 3 |
| `OpenSourceCards` | 1487 | 3242 | W | D | `+SourceCards` query | none | 4 |
| `ReadSourceCards` | 1494 | 3253 | W | D | `+SourceCards` page query | none | 4 |
| `SourceCardDrafts` | 1502 | 3264 | W | TD | `+SourceCardDrafts` | none | 4 |
| `SelectPaper` | 1510 | 3166 | F→W | D | `+PaperSnapshot` query | none | 4 |
| `LookupSymbol` | 1511 | 3156 | W | D | `+SymbolLookup` query | none | 4 |
| `RecordSourceFingerprint` | 1514 | 3329 | W | D | `+RecordFingerprint` | none | 4 |
| `CheckLean` | 1523 | 4938 | W | D | `+CheckLean` operation | none | 4 |
| `GetLeanReadingCards` | 1527 | 3146 | W | D | `+LeanReadingCards` query | none | 4 |
| `RequestReview` | 1533 | 4941 | W | D | `SubmitTarget` `review` | wire | 4 |
| `CancelReview` | 1534 | 4937 | W | D | `Cancel` | wire | 4 |
| `ReviewReports` | 1443 | 3134 | W | D | `+ReviewReports` | none | 4 |
| `AddComment` | 1536 | 4946 | W | D | `+DeckComments` | none | 4 |
| `RemoveComment` | 1547 | 4954 | W | D | `+DeckComments` | none | 4 |
| `SendComments` | 1549 | 3553 | F⇄W | TD | `+SendComments` (work comments into a front turn) | none | 4 |
| `ApplyComments` | 1556 | 3426 | F⇄W | TD | `+ApplyComments` | none | 4 |

### Preferences (18)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SetChatSettings` | 1417 | 3609 | F | T | `UpdateSettings` thread scope | wire | 4 |
| `SetThreadWorker` | 1395 | 4729 | F | T | `UpdateSettings` thread scope | wire | 4 |
| `UseDefaultThreadModel` | 1405 | 3075 | F | T | `UpdateSettings` inherit | wire | 4 |
| `SetPartnerDefault` | 1393 | 4720 | F | U | `UpdateSettings` user scope | wire | 4 |
| `SetDelegateSettings` | 1366 | 4700 | F | U | `UpdateSettings` worker model and effort | wire | 4 |
| `SetWorkerApprovalPolicy` | 1367 | 3568 | F | U | `UpdateSettings` approval policy | wire | 4 |
| `SetPermissionMode` | 1369 | 3570 | F | U, T | `UpdateSettings` `+permission mode` | wire (no matching key) | 4 |
| `SetSummaryModel` | 1403 | 3069 | F | U | `UpdateSettings` `+summary model` | wire (no matching key) | 4 |
| `SetReviewSettings` | 1394 | 3567 | F | U | `+ReviewSettings` | none | 4 |
| `ListAgents` | 1396 | 3062 | F→W | U | `+AgentCatalog` | none | 4 |
| `SetAgentPolicy` | 1397 | 3043 | F | U | `+AgentSettings` | none | 4 |
| `SetAgentCaller` | 1398 | 3043 | F | U | `+AgentSettings` | none | 4 |
| `GetAgentStats` | 1399 | 3043 | F | U | `+AgentStats` | none | 4 |
| `GetAgentHistory` | 1400 | 3043 | F | U, T | `+AgentHistory` | none | 4 |
| `SetAgentOverride` | 1401 | 3068 | F | U | `+AgentSettings` | none | 4 |
| `SetThreadAgentOverride` | 1402 | 3068 | F | T | `+AgentSettings` | none | 4 |
| `SetAgentRoleModel` | 1404 | 3073 | F | U | `+AgentSettings` | none | 4 |
| `SetAgentFallback` | 1406 | 3041 | F | U | `+AgentSettings` | none | 4 |

### Plan (4)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SetTodoState` | 1411 | 3040 | F | T | `UpdateTodo` | wire | 4 |
| `PauseGoal` | 1409 | 3039 | F | T | `UpdatePlan` `paused_by_user` | wire | 4 |
| `Replan` | 1407 | 3041 | F | T | `+Replan` | none | 4 |
| `SetGoalPace` | 1408 | 3041 | F | T | `+GoalPace` | none | 4 |

### Job (4)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `WorkerPrompt` | 1412 | 3069 | F⇄W | TD | `+JobInput` (`delegate` only starts a job) | none | 4 |
| `StopWorker` | 1413 | 3069 | F⇄W | T | `Cancel` | wire | 4 |
| `RenameJob` | 1414 | 3071 | F | T | `+JobPresentation` | none | 4 |
| `DismissJob` | 1415 | 3072 | F | T | `+JobPresentation` | none | 4 |

### Library (6)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SearchLibrary` | 1429 | 3102 | F→W | U, D | `Search` `+deck, memo and reference kinds` | wire (conversation and file kinds only) | 4 |
| `SearchDecks` | 1444 | 3082 | F→W | D | `Search` `+deck kind` | wire | 4 |
| `Ledger` | 1428 | 3089 | W | D | `+Ledger` query and operation | none | 4 |
| `AddMemo` | 1441 | 3126 | F | U | `+Memo` | none | 4 |
| `MoveMemo` | 1442 | 3130 | F⇄W | U, D | `+Memo` move into a folder | none | 4 |
| `SetDiaryPrivate` | 1287 | 2946 | F | U | `+Memo` privacy | none | 4 |

### Account (8)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `WorkIssue` | 1469 | 3603 | F⇄W | U, D | `+IssueWork` | none | 4 |
| `IssueThreads` | 1470 | 2656 | F⇄W | U, D | `+IssueThreads` | none | 4 |
| `GitHubReport` | 1471 | 2721 | F | U | See the action inventory below | none | 4 |
| `Handoff` | 1472 | 2711 | F⇄W | T, D | `+Handoff` | none | 4 |
| `SetIssueLabels` | 1474 | 4993 | F | U | `+Issues` (external write with approval) | none | 4 |
| `RefreshIssues` | 1476 | 4920 | F | U | `+Issues` | none | 4 |
| `StartResearchIssue` | 1477 | 3579 | F⇄W | U, D | `+ResearchIssues` | none | 4 |
| `AcceptResearchIssue` | 1478 | 3579 | F⇄W | U, D | `+ResearchIssues` | none | 4 |

The four `GitHubReportAction` variants share one legacy request.
`split_inventory_ws.tsv` enumerates them independently. At the production
baseline `c7ee2c3f5b061ba4d31f934e4b9fc1f8ba346047`, all four split routes
were missing. Reception now dispatches each one directly.

| Action | Legacy behavior | Public split route |
| --- | --- | --- |
| `Status` | Report the configured capability and connected identity to the desktop. | `GitHubStatus` reads the account for the configured reception user. The initiating device can also read the pending challenge. |
| `Connect` | Start device authorization and deliver the device challenge and subsequent account state. | `GitHubConnect` prepares a confirmation. Allow starts the device flow. `GitHubStatus` supplies subsequent state. |
| `Disconnect` | Clear the reception-owned GitHub connection and cancel any pending device flow. | `GitHubDisconnect` prepares a confirmation. Allow clears the split credential and cancels a pending flow. |
| `Submit` | Submit a GitHub report under the selected account and repository policy. | `GitHubSubmit` prepares the exact draft against the reception-configured repository and connected login. Allow publishes the issue and returns its URL. |

Reception configures the owner as one registered user. The credential is
shared by that user's reception contexts. Approval IDs and device challenges
are bound to the initiating device credential. The split credential is
independent of the legacy connection. See [public requests](public-requests.md#github-account-and-reports)
for the client contract.

### Tests (3)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ListTests` | 1518 | 2777 | W | D | `QueryTarget` `list_suites` | wire | 4 |
| `RunTests` | 1519 | 2788 | W | D | `SubmitTarget` `verify` | wire | 4 |
| `StopTests` | 1520 | 2793 | W | D | `Cancel` | wire | 4 |

### Extension (6)

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ListExtensions` | 1300 | 2702 | F→W | D | `+Extensions` | none | 4 |
| `GrantExtension` | 1301 | 2702 | F⇄W | D | `+Extensions` | none | 4 |
| `SetExtensionEnabled` | 1302 | 2703 | F⇄W | D | `+Extensions` | none | 4 |
| `UpdateExtension` | 1303 | 2703 | F→W | D | `+Extensions` | none | 4 |
| `RenderExtension` | 1304 | 2704 | F→W | D | `+Extensions` | none | 4 |
| `ExtensionUiEvent` | 1305 | 2704 | F→W | D | `+Extensions` | none | 4 |

### Maintenance (8)

In `3e165c3`, cutover, backup and restore are local operator commands
(`3e165c3:docs/split-operations.md`). No client wire shape covers these messages.

| Variant | Decl | Handler | Route | Auth | Split operation | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SelfUpdateStatus` | 1291 | 2603 | F→W | O | `+Maintenance` status per service | none | 4 |
| `RequestDrain` | 1292 | 2618 | F⇄W | O | `+Maintenance` | none | 4 |
| `CancelDrain` | 1293 | 2627 | F⇄W | O | `+Maintenance` | none | 4 |
| `ForceShutdown` | 1295 | 2636 | F⇄W | O | `+Maintenance` | none | 4 |
| `StartSelfUpdate` | 1296 | 2666 | F⇄W | O | `+Maintenance` (signed split release set) | none | 4 |
| `RollbackServer` | 1297 | 2666 | F⇄W | O | `+Maintenance` | none | 6 |
| `SelfUpdateCanary` | 1298 | 2606 | F⇄W | O | `+Maintenance` | none | 4 |
| `SelfUpdateWait` | 1299 | 2649 | F⇄W | O | `+Maintenance` | none | 4 |

## Split operations without a one-to-one legacy request

| Split operation | Route | Auth | 3e165c3 | Notes |
| --- | --- | --- | --- | --- |
| `SetFocus` | F (validates through W) | TD | e2e | Compare-and-set on `focus_revision`; see [design.md](design.md#setfocus-and-the-focus-fence) |
| `GetApproval` | F | T | e2e | Lookup by known ID |
| `OpenArtifact` | F→W | D | e2e | By owner folder, artifact, revision and digest. Needs a bulk URL to download. Front-owned attachments cannot be opened (`front/public_directory.rs:187-212`) |
| `BeginUpload`, `GetUploadPosition`, `CommitUpload` | F, or F→W for a directory target | T, D | server | `front/public.rs:287-362` |
| `ListViews`, `SaveView`, `OpenView`, `DeleteView` | F | U | wire | Saved folder sets |
| `ListThreads` | F | U, D | wire | Per folder |
| `QueryTarget`, `PrepareTarget`, `SubmitTarget` | F→W | D, TD | wire | Generic work operations |
| `GetRequest`, `Ack` | F, F→W | U | wire | Receipts and cursors |
| `GetJob`, `Cancel`, `ReadLog` | F→W | T, D | wire | |
| `GetSettings`, `UpdateSettings` | F | U, T | wire | |
| `Search` | F→W | U, D | wire | |
| `Subscribe` | F, aggregating W feeds | U | wire | No handler at the front or the work server |

## HTTP routes (23 registrations at `ae2a59c`)

Router: `ae2a59c:crates/secretaire/src/main.rs:980-1006`. The list matches
`3e165c3:crates/secretaire/tests/fixtures/split_inventory_http.txt`. The split
public listener answers `/ws`, `/client/` and `/android/` with upgrade-required
(`3e165c3:crates/secretaire/src/front/accept.rs:137`).

| Method and path | Line | Route | Auth | Split carrier | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| GET `/ws` | 985 | F | U | unary RPC plus `Subscribe` | n/a (upgrade required) | 0 |
| GET `/file/{*path}` | 992 | W, or F for conversation and memo references | D, T | `QueryTarget` `read_file`; conversation blobs `+front handle` | wire | 2, 3 |
| GET `/file` | 993 | W, or F | D, T | same | wire | 2, 3 |
| GET `/editor/{*path}` | 1002 | W | D | `QueryTarget` `read_file` `+base digest and editor policy` | wire | 3 |
| GET `/source/{*path}` | 1001 | W | D | `+source query` | none | 3 |
| GET `/cards-for-file/{*path}` | 1000 | W | D | `+cards query` | none | 3 |
| GET `/deck/cards` | 996 | W | D | `QueryTarget` `document` `+card summaries` | wire | 3 |
| GET `/deck/card` | 997 | W | D | `QueryTarget` `document` | wire | 3 |
| GET `/deck/prose` | 998 | W | D | `QueryTarget` `document` | wire | 3 |
| GET `/deck/diagnostics` | 999 | W | D | `+diagnostics query` | none | 3 |
| GET `/exploration` | 995 | W | D | `+exploration query` | none | 4 |
| GET `/tool-image` | 994 | F, or W for job output | T | `OpenArtifact` or `+front handle` | none | 2 |
| GET `/self-update/health` | 986 | F and W | O | `WorkService.Health`; `+front health` | server (work only) | 4 |
| GET `/self-update/wait` | 987 | F | O | operator tooling | none | 4 |
| POST `/self-update/wait` | 987 | F | O | operator tooling | none | 4 |
| POST `/self-update/package-shutdown` | 983 | per service | O | operator tooling | none | 4 |
| GET `/client/{platform}/manifest` | 988 | F | U | signed split release distribution | none (upgrade required) | 4 |
| GET `/client/{platform}` | 989 | F | U | same | none (upgrade required) | 4 |
| POST `/client/notify` | 990 | F | O | `+update notice` | none | 4 |
| GET `/android/{channel}/{asset}` | 991 | F | U | split Android distribution | none (upgrade required) | 5 |
| POST `/mcp` | 1003 | F and W | session or job credential | split front MCP and job-scoped work MCP | none | 4 |
| GET `/settings/full-approval` | 1004 | F | U | `GetSettings` `+full approval` | none | 4 |
| POST `/settings/full-approval` | 1004 | F | U | `UpdateSettings` `+full approval` | none | 4 |
| GET `/settings/worker-execution` | 1005 | F | U | `GetSettings` `+execution policy` | none | 4 |
| POST `/settings/worker-execution` | 1005 | F | U | `UpdateSettings` `+execution policy` | none | 4 |
| POST `/section-review/editor` | 1006 | W | D (review editor principal) | `+section review` | none | 4 |

The 23 registrations expand to 26 method rows here, because three of them register
both GET and POST.

## Totals for `ClientMsg`

| Group | Count |
| --- | --- |
| connection | 16 |
| history | 18 |
| conversation | 10 |
| authority | 9 |
| intake | 6 |
| file | 9 |
| manuscript | 27 |
| preferences | 18 |
| plan | 4 |
| job | 4 |
| library | 6 |
| account | 8 |
| tests | 3 |
| extension | 6 |
| maintenance | 8 |
| **total** | **152** |

Apart from enrollment (`Hello` replaced by `Register`), only two legacy requests
have an end-to-end split equivalent: `GetThreadTail` and `GetThreadHistory`. Run
`python3 -I scripts/split-matrix-coverage.py <revision>` after each integration to
find variants without a row.
