# Split event matrix: server events

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

Legacy protocol: `ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995`. Split candidate:
`3e165c3aa149d1b8e441102b53aaf62c685f4a6b`.

Rebuilt after the original files under `target/` were lost. Variant names, line
numbers and ownership groups come from source and from
`3e165c3:crates/secretaire/tests/fixtures/split_inventory_ws.tsv`. Owner,
carrier, correlation and stage are **reconstructed judgements**.

## Reading the table

Owner: `F` front database, `W` work database, `W→F` produced by a work server and
relayed through the front. The status codes are those of
[routes.md](routes.md#legend).

Split carrier names a message from
`3e165c3:crates/fuzukue-proto/proto/fuzukue/split/v1/client.proto`: unary
`ClientResult` cases, `ClientFeedSnapshot` projections (`:436-448` and following),
`ClientDelta` cases (`:479-494`) and `RpcError`. `+name` marks a message or field
that has to be added.

Correlation:

| Code | Meaning |
| --- | --- |
| req | Answers one request, by request ID |
| feed | Ordered by feed cursor, bound to view and authorization generations |
| focus | `feed`, and the front emission gate drops frames from an old focus revision |
| local | Connection or device control |

**No split feed exists at `3e165c3`.** `Subscribe` and the `ClientDelta` shapes
are defined on the wire, and neither the front nor the work server handles the
call. Every row with a feed carrier is therefore at most `wire`.

Legacy envelopes carry one per-workspace sequence
(`ae2a59c:crates/fuzukue-proto/src/lib.rs:2451-2457`). The split protocol
replaces it with per-feed cursors (`common.proto`, `Cursor`, `FeedCheckpoint`).

"Decl" is the line in `ae2a59c:crates/fuzukue-proto/src/lib.rs`.

## `ServerEvent` (183 variants)

### Connection (16)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `Welcome` | 3059 | F | `RegisteredDevice.server`; `Subscribe` handshake | local | e2e (registration only) | 0 |
| `Workspaces` | 3082 | F | `ClientFeedSnapshot.catalog`, `ClientDelta.folder` | feed | wire | 1 |
| `WorkspaceSelected` | 3083 | F | `ViewReady` | feed | wire | 1 |
| `WorkspaceSidebar` | 3085 | F | `ClientFeedSnapshot.threads`, `ClientDelta.thread` | feed | wire | 1 |
| `WorkspaceSidebarAttention` | 3094 | F | approval projection `+attention` | feed | wire | 1 |
| `WorkspaceSidebarError` | 3102 | F | `ClientFrame.error` | feed | wire | 1 |
| `WorkspaceError` | 3103 | F | `RpcError` | req | wire | 1 |
| `SidebarRows` | 3095 | F | `+SidebarRows` | feed | none | 4 |
| `SidebarRowsImported` | 3101 | F | `+SidebarRows` receipt | req | none | 4 |
| `WorkspacePaths` | 3104 | W→F | `+HostPathComplete` result | req | none | 4 |
| `WorkspaceDirectory` | 3105 | W→F | `+HostBrowse` result | req | none | 4 |
| `WorkspaceCreated` | 3110 | F | `+CreateFolder` receipt | req | none | 4 |
| `WorkspaceRequests` | 2921 | F | `+WorkspaceRequest` view | feed | none | 4 |
| `WorkspaceRequestDrafts` | 2923 | F | `+WorkspaceRequest` drafts | feed | none | 4 |
| `WorkspaceRequestError` | 2928 | F | `RpcError` | req | none | 4 |
| `ClientUpdateAvailable` | 3078 | F | `+update notice` | local | none | 4 |

### History (23)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `ThreadTail` | 2947 | F | `ClientResult.history` | req | e2e (text; byte bodies show a size) | 1 |
| `ThreadHistoryPage` | 2956 | F | `ClientResult.history` | req | e2e (same limits) | 1 |
| `ThreadHistoryStart` | 2946 | F | `HistoryPage.page` | req | e2e (page token) | 1 |
| `ThreadHistoryFailed` | 3005 | F | `RpcError` | req | e2e | 1 |
| `ThreadHistoryFrom` | 2966 | F | `ClientResult.history` `+ordinal anchor` | req | none | 1 |
| `ThreadRestored` | 2944 | F | `ClientFeedReset` | feed | wire | 1 |
| `ThreadSync` | 3011 | F | `FeedCheckpoint`, `FeedResume` | feed | wire | 1 |
| `ThreadHistoryInvalidated` | 3012 | F | `ClientFeedReset` | feed | wire | 1 |
| `ReplySuperseded` | 3013 | F | `ClientDelta.removed_id` | focus | wire | 1 |
| `Threads` | 3111 | F | `ClientResult.threads`, `ClientFeedSnapshot.threads` | feed | wire | 1 |
| `ThreadCreated` | 3129 | F | `Receipt`, `ClientDelta.thread` | req | wire | 1 |
| `ThreadEditResult` | 3117 | F | `+EditThread` receipt | req | none | 4 |
| `MessageDetails` | 3200 | F | `HistoryItem` `+run details` | focus | none | 1 |
| `ThreadToolDetails` | 2988 | F | `+tool item detail` | req | none | 1 |
| `ThreadJobs` | 3001 | F | `ClientFeedSnapshot.jobs` | feed | wire | 4 |
| `ThreadJobUpdated` | 3003 | W→F | `ClientDelta.job` | focus | wire | 4 |
| `ThreadJobActivity` | 2999 | W→F | `ClientDelta.job` `+tool count` | focus | wire | 4 |
| `ThreadJobDetails` | 2975 | W→F | `ClientResult.job`, `ReadLog` | req | wire | 4 |
| `ThreadJobReport` | 3004 | W→F | `ReadLog` `+report` | req | wire | 4 |
| `ThreadArtifacts` | 3131 | W→F | `+ThreadArtifacts` (`JobSnapshot.artifacts` per job) | req | none | 2 |
| `TrashItems` | 2941 | F | `+Trash` | req | none | 4 |
| `TrashChanged` | 2942 | F | `+Trash` | feed | none | 4 |
| `TrashFailed` | 2943 | F | `RpcError` | req | none | 4 |

### Conversation (20)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `UserPrompt` | 3190 | F | `ClientDelta.item` (user) `+attachment refs` | focus | wire | 1 |
| `TextDelta` | 3196 | W→F | `ClientDelta.append` | focus | wire | 1 |
| `ReplyFinalized` | 3199 | W→F | `ClientDelta.end` | focus | wire | 1 |
| `TurnActivity` | 3282 | F | `ClientDelta.job` | focus | wire | 1 |
| `ChatActivity` | 3284 | F | `ClientFeedSnapshot.jobs` | feed | wire | 1 |
| `TurnEnded` | 3288 | F | `ClientDelta.job` | focus | wire | 1 |
| `SessionStarted` | 3133 | F | `ClientDelta.job` | focus | wire | 1 |
| `DurablePromptReceipt` | 3071 | F | `ClientResult.receipt`, `ClientDelta.receipt` | req | wire | 1 |
| `DurablePromptSnapshot` | 3076 | F | `ClientFeedSnapshot.receipts` | feed | wire | 1 |
| `DurablePromptChanged` | 3077 | F | `ClientDelta.receipt` | feed | wire | 1 |
| `DurablePromptHealth` | 3075 | F | `+outbox health` | local | none | 1 |
| `QuestionAsked` | 3268 | W→F | `+question prompt` | focus | none | 1 |
| `QuestionResolved` | 3274 | F | `+question outcome` | feed | none | 1 |
| `ChatWaiting` | 3359 | F | `ClientDelta.job` `+wait reason` | feed | wire | 1 |
| `Paused` | 3357 | F | `ClientDelta.job` `+wait reason` | feed | wire | 1 |
| `Resumed` | 3358 | F | `ClientDelta.job` | feed | wire | 1 |
| `CompactStatus` | 3132 | F | `+compaction status` | focus | none | 4 |
| `ChatCapabilities` | 3134 | F | `+capabilities` | local | none | 1 |
| `Usage` | 3318 | F | `+usage snapshot` | feed | none | 4 |
| `SessionStats` | 3325 | F | `+session stats` | focus | none | 4 |

### Authority (7)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `ApprovalRequested` | 3243 | W→F | `ClientDelta.approval` | focus | wire | 1 |
| `ApprovalResolved` | 3261 | F | `ClientDelta.approval` | feed | wire | 1 |
| `ApprovalQueue` | 3079 | F | `ClientFeedSnapshot.approvals` | feed | wire | 1 |
| `ApprovalQueueChanged` | 3080 | F | `ClientDelta.approval` | feed | wire | 1 |
| `ApprovalDecisionResult` | 3081 | F | `ClientResult.receipt` | req | wire | 1 |
| `FolderGrants` | 3234 | F | `+FolderGrants` | req | none | 4 |
| `FolderGrantsChanged` | 3240 | F | `ClientDelta.authorization` `+grant detail` | feed | none | 4 |

### Intake (5)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `AttachmentProgress` | 3157 | F or W | `ClientResult.upload` (`UploadPosition`) | req | server | 2 |
| `AttachmentUploaded` | 3158 | F or W | `ClientResult.committed_upload` `+inbox proposal` | req | server | 2 |
| `FolderReferenceUnavailable` | 3156 | W→F | `RpcError` `+folder reference` | req | none | 2 |
| `ClientScreenshotRequested` | 3154 | F | `+screenshot request` | local | none | 4 |
| `ScreenshotSaved` | 3155 | F or W | `+screenshot receipt` | req | none | 4 |

### File (12)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `FileList` | 3106 | W→F | `ClientResult.query` `files` | req | wire | 3 |
| `FileMatches` | 3107 | W→F | `ClientResult.query` `search` | req | wire | 3 |
| `FileResolved` | 3108 | W→F | `+ResolvePath` result | req | none | 3 |
| `DocumentCreated` | 3109 | W→F | `ClientResult.receipt` | req | wire | 3 |
| `Saved` | 3316 | W→F | `ClientResult.receipt`, `ClientDelta.job` | req | wire | 3 |
| `FileChanged` | 3296 | W→F | `+file change delta` | feed | none | 3 |
| `OpenFile` | 3121 | F | `+client open command` | focus | none | 4 |
| `GitChanged` | 3044 | W→F | `+repository change delta` | feed | none | 4 |
| `GitResult` | 3046 | W→F | `ClientResult.query` `git`, or a job | req | wire | 4 |
| `HistoryResult` | 3047 | W→F | `ClientResult.query` `git` | req | wire | 4 |
| `HistoryChanged` | 3055 | W→F | `+history change delta` | feed | none | 4 |
| `BranchReviewResult` | 3048 | W→F | `ClientResult.query` `git`, or a job | req | wire | 4 |

### Manuscript (34)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `SourceSaveResult` | 3020 | W→F | `ClientResult.receipt` `+saved digest and conflict detail` | req | wire | 3 |
| `TexResolved` | 3021 | W→F | `+ResolveTex` result | req | none | 3 |
| `TexBuild` | 3022 | W→F | `ClientDelta.job` | feed | wire | 3 |
| `TexForwardLocation` | 3037 | W→F | `+SyncTeXForward` result | req | none | 3 |
| `Located` | 3314 | W→F | `+SyncTeXInverse` result | req | none | 3 |
| `LspDocument` | 3038 | W→F | `+LSP document delta` | feed | none | 3 |
| `LspResult` | 3039 | W→F | `ClientResult.query` `lsp` | req | wire | 3 |
| `EditorClosed` | 3040 | W→F | `+EditorClosed` | req | none | 3 |
| `BuildStarted` | 3041 | W→F | `Receipt.accepted`, `ClientDelta.job` | feed | wire | 3 |
| `BuildStatus` | 3374 | W→F | `ClientDelta.job` | feed | wire | 3 |
| `BuildResult` | 3362 | W→F | `JobSnapshot` artifacts and failure `+PDF audit` | feed | wire | 3 |
| `PaperPdfMap` | 3371 | W→F | `+PdfMap` | req | none | 3 |
| `PaperJobsReset` | 3372 | W→F | `ClientFeedReset` | feed | wire | 3 |
| `Document` | 3408 | W→F | `ClientResult.query` `document` `+structure and macros` | feed | wire | 3 |
| `CardSaveResult` | 3128 | W→F | `+SaveCard` receipt | req | none | 3 |
| `CardTexBuildResult` | 3370 | W→F | `+card TeX check` | req | none | 3 |
| `Cards` | 3424 | W→F | `+card snapshot` | feed | none | 3 |
| `DeckCardsChanged` | 3420 | W→F | `+card invalidation delta` | feed | none | 3 |
| `Workspace` | 3405 | F | `+deck tabs` | feed | none | 3 |
| `SymbolResults` | 3045 | W→F | `+SymbolLookup` result | req | none | 4 |
| `SourceCards` | 3028 | W→F | `+SourceCards` page | feed | none | 4 |
| `SourceCardDrafts` | 3023 | W→F | `+SourceCardDrafts` | req | none | 4 |
| `OpenPaper` | 3118 | F | `+client open command` | focus | none | 4 |
| `OpenDocument` | 3119 | F | `+client open command` | focus | none | 4 |
| `CommentApplication` | 3130 | F | `+comment application` | focus | none | 4 |
| `Comments` | 3401 | W→F | `+DeckComments` | feed | none | 4 |
| `CommentsSent` | 3403 | F | `+DeckComments` receipt | req | none | 4 |
| `ReviewReports` | 3173 | W→F | `+ReviewReports` | feed | none | 4 |
| `ReviewReportsResult` | 3180 | W→F | `+ReviewReports` receipt | req | none | 4 |
| `ReviewFindings` | 3181 | W→F | `+review findings` | feed | none | 4 |
| `ReviewDecksPruned` | 3373 | W→F | `+review invalidation` | feed | none | 4 |
| `ReviewStatus` | 3384 | W→F | `ClientDelta.job` `+review detail` | feed | wire | 4 |
| `LeanReadingCards` | 3376 | W→F | `+LeanReadingCards` | req | none | 4 |
| `LeanStatus` | 3377 | W→F | `+Lean status` | feed | none | 4 |

### Preferences (13)

`ClientDelta` has no settings case, so a settings change reaches other devices only
through an added delta.

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `ChatSettingsChanged` | 3153 | F | `ClientResult.settings` `+settings delta` | feed | wire | 4 |
| `DelegateSettingsChanged` | 3142 | F | `ClientResult.settings` `+settings delta` | feed | wire | 4 |
| `WorkerApprovalPolicyChanged` | 3143 | F | `ClientResult.settings` `+settings delta and shell rules` | feed | wire | 4 |
| `PartnerDefaultChanged` | 3148 | F | `ClientResult.settings` `+settings delta` | feed | wire | 4 |
| `ReviewSettingsChanged` | 3150 | F | `+ReviewSettings` | feed | none | 4 |
| `AgentModelCapabilities` | 3149 | W→F | `+AgentCatalog` | feed | none | 4 |
| `CodexModels` | 3151 | W→F | `+AgentCatalog` | feed | none | 4 |
| `CodexPartner` | 3152 | F | `+session partner` | focus | none | 4 |
| `Agents` | 3201 | F | `+AgentCatalog` | req | none | 4 |
| `AgentSettingsChanged` | 3202 | F | `+AgentSettings` | feed | none | 4 |
| `AgentStats` | 3203 | F | `+AgentStats` | req | none | 4 |
| `AgentHistory` | 3204 | F | `+AgentHistory` | req | none | 4 |
| `AgentUsageChanged` | 3205 | F | `+AgentStats` invalidation | feed | none | 4 |

### Job (6)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `ToolCall` | 3225 | W→F | `ClientDelta.item` (tool) `+structured input` | focus | wire | 1 |
| `ToolResult` | 3226 | W→F | `ClientDelta.item` (tool) `+images` | focus | wire | 1 |
| `DelegateProgress` | 3206 | W→F | `ClientDelta.job` `progress` | focus | wire | 4 |
| `DelegateRenamed` | 3207 | F | `+JobPresentation` | feed | none | 4 |
| `DelegateDismissed` | 3208 | F | `+JobPresentation` | feed | none | 4 |
| `Artifacts` | 3299 | W→F | `JobSnapshot.artifacts` `+folder PDF list` | feed | wire | 3 |

### Plan (3)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `Consulting` | 2934 | F | `+consulting state` | focus | none | 4 |
| `PlanChanged` | 3209 | F | `+plan delta` | feed | none | 4 |
| `TodoChanged` | 3218 | F | `+TODO delta` | feed | none | 4 |

### Library (6)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `LibraryResults` | 3166 | F | `ClientResult.search` `+hit kinds` | req | wire | 4 |
| `DeckSearchResults` | 3182 | F | `ClientResult.search` `+deck hit` | req | wire | 4 |
| `InboxFiled` | 3163 | W→F | `+FileAttachment` receipt | req | none | 2 |
| `MemoResult` | 3172 | F | `+Memo` receipt | req | none | 4 |
| `LedgerResult` | 3164 | W→F | `+Ledger` | req | none | 4 |
| `LedgerChanged` | 3165 | W→F | `+Ledger` invalidation | feed | none | 4 |

### Tests (3)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `TestSuites` | 3042 | W→F | `ClientResult.query` `suites` | req | wire | 4 |
| `TestRun` | 3043 | W→F | `ClientDelta.job` `+test counts` | feed | wire | 4 |
| `BackgroundCommands` | 3361 | W→F | `ClientFeedSnapshot.jobs` | feed | wire | 4 |

### Extension (6)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `Extensions` | 3014 | W→F | `+Extensions` | req | none | 4 |
| `ExtensionPermissionPrompt` | 3015 | F | `+Extensions` | local | none | 4 |
| `ExtensionView` | 3016 | W→F | `+Extensions` | req | none | 4 |
| `ExtensionError` | 3017 | W→F | `RpcError` | req | none | 4 |
| `ExtensionsChanged` | 3018 | W→F | `+Extensions` invalidation | feed | none | 4 |
| `ExtensionUpdated` | 3019 | W→F | `+Extensions` | req | none | 4 |

### Maintenance (6)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `SelfUpdateStatus` | 2935 | F | `+Maintenance` | feed | none | 4 |
| `SelfUpdateError` | 2940 | F | `RpcError` | req | none | 4 |
| `DrainStatus` | 2936 | F | `+Maintenance` | feed | none | 4 |
| `ShutdownWork` | 2937 | F | `+Maintenance` | feed | none | 4 |
| `ShutdownError` | 2938 | F | `RpcError` | req | none | 4 |
| `ServerSwapNotice` | 2939 | F | `+Maintenance` | local | none | 4 |

### Account (18)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `GitHubReportResult` | 2929 | F | `+GitHubReport` | req | none | 4 |
| `GitHubAccountChanged` | 2930 | F | `+GitHub account` | feed | none | 4 |
| `GitHubAvatar` | 2931 | F | `+GitHub account` | local | none | 4 |
| `GitHubConnectCard` | 2932 | F | `+GitHub account` | focus | none | 4 |
| `Handoffs` | 3049 | F | `+Handoff` | req | none | 4 |
| `HandoffOpened` | 3050 | F | `+Handoff` | req | none | 4 |
| `HandoffGenerated` | 3051 | W→F | `+Handoff` | req | none | 4 |
| `HandoffFailed` | 3052 | F | `RpcError` | req | none | 4 |
| `HandoffDetail` | 3053 | F | `+Handoff` | req | none | 4 |
| `HandoffWorkerUpdated` | 3054 | W→F | `+Handoff` | feed | none | 4 |
| `Issues` | 3305 | F | `+Issues` | feed | none | 4 |
| `ResearchIssues` | 3306 | F | `+ResearchIssues` | feed | none | 4 |
| `GitHubItems` | 3307 | F | `+Issues` | feed | none | 4 |
| `GitHubActivity` | 3308 | F | `+Issues` activity | focus | none | 4 |
| `IssueIntakeMove` | 3309 | F | `+IssueThreads` | focus | none | 4 |
| `IssueIntakeRepos` | 3310 | F | `+IssueThreads` | req | none | 4 |
| `GitHubReply` | 3311 | F | `+IssueThreads` | req | none | 4 |
| `GitHubRespond` | 3312 | F | `+IssueThreads` | req | none | 4 |

### Notice (5)

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `Error` | 3297 | F or W→F | `RpcError` | req | e2e (supported operations only) | 1 |
| `Notify` | 3289 | F | `+notification delta` | feed | none | 1 |
| `LocalNotice` | 3183 | F | `+local notice` | focus | none | 1 |
| `ResponseTooLarge` | 3422 | F | `RpcError` `+size code`, or a byte handle | req | none | 1 |
| `ClientCommand` | 2933 | F | `+client command` | local | none | 4 |

## Server-to-client commands: `ClientCommand` (2 variants)

`ServerEvent::ClientCommand` carries these. The front desk MCP tool emits them
(`ae2a59c:crates/secretaire/src/mcp/desk.rs:339-343`).

| Variant | Decl | Owner | Split carrier | Corr. | 3e165c3 | Stage |
| --- | --- | --- | --- | --- | --- | --- |
| `ReorderThread` | 2908 | F | `+client command` | local | none | 4 |
| `SetGroupState` | 2909 | F | `+client command` | local | none | 4 |

## Totals

| Group | Count |
| --- | --- |
| connection | 16 |
| history | 23 |
| conversation | 20 |
| authority | 7 |
| intake | 5 |
| file | 12 |
| manuscript | 34 |
| preferences | 13 |
| job | 6 |
| plan | 3 |
| library | 6 |
| tests | 3 |
| extension | 6 |
| maintenance | 6 |
| account | 18 |
| notice | 5 |
| **total** | **183** |

The split desktop can show equivalents of `Welcome` (at registration),
`ThreadTail`, `ThreadHistoryPage`, `ThreadHistoryStart`, `ThreadHistoryFailed` and
`Error`. Everything else, including all live events, is unavailable at `3e165c3`.
