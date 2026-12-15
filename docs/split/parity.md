# Parity inventory: legacy `ae2a59c` against split `3e165c3`

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

The original inventory under `target/` was lost. Its surviving excerpt supplied the
classification below. Each entry was checked again against source, and corrections
are marked. Paths are under `crates/` unless noted.

## Works end to end in the split desktop

| Capability | Split evidence (`3e165c3`) | Legacy counterpart (`ae2a59c`) | Limits |
| --- | --- | --- | --- |
| Read history of a known thread | `fuzukue/src/split_conversation.rs:138-207`; `secretaire/src/front/public.rs:272`; `front/public/history.rs`; test `secretaire/tests/split_transport/public_upload.rs:500` | `GetThreadTail`, `GetThreadHistory` (`secretaire/src/main.rs:3496`, `:3499`) | The thread ID is typed in. No list, no live updates; byte bodies show only a size |
| Look up an approval by known ID | `front/public.rs:276`; split desktop `Approval` action | approval queue (`main.rs:2563`) | No discovery and no decision |
| Open a registered work artifact by known ID, including the fixture PDF | `front/public.rs:281-285`; `front/public_directory.rs:187-212`; `fuzukue/src/conn/split.rs:222-286`; W28 report | `GET /file` (`main.rs:992`), PDF view | By owner folder, artifact, revision and digest. Needs a bulk URL. Download, verify, text preview and save-as; not a PDF view |
| Enroll and reconnect the desktop | `fuzukue/src/conn/split.rs:66-150`; `front/public.rs:246-267`; test `public_upload.rs:608`; test `fuzukue/src/conn.rs:231` | `Hello` and device bearer | Pairing code or saved device file |
| Set or clear the focus of a thread | `front/public.rs:286`; `front/public_directory.rs:241-268`, `:294-340`; split desktop `Focus` action; test `public_upload.rs:1313`; W28 report | none (new in split) | **Addition:** not in the excerpt's list. Found in source and exercised in W28 |

**Correction.** The excerpt says history is read "by explicit work+thread id". At
`3e165c3` the request carries only a thread ID
(`fuzukue-proto/proto/fuzukue/split/v1/client.proto:206-209`;
`fuzukue/src/split_conversation.rs:147-169`). The excerpt may describe the design
intent or an older candidate. Neither can be confirmed from the surviving material.

## Server only

| Capability | Evidence | Missing piece |
| --- | --- | --- |
| New attachment upload | `secretaire/src/front/public.rs:287-362` (`BeginUpload`, `GetUploadPosition`, `CommitUpload`), `:389-447` (bytes); W28 report: upload replay with one owner receipt | No upload caller in `fuzukue/src/conn/split.rs` or `split_conversation.rs` |

## Missing

| Capability | Evidence | Minimum to close |
| --- | --- | --- |
| Migrated attachment download | `front/public_directory.rs:187-212` routes every `OpenArtifact` to a work server (`:277-292`); `HistoryItem` has no attachment field (`client.proto:218-226`); imported attachments live in front tables (`docs/split-import-front.md`). W28 report, not passed (1) | Attachment references in split history; a short-lived front handle issued after an ownership check; download over the existing bulk transfer; verify the digest for the owner and refusal for another user, both by ID and by handle |
| Live event subscription and notifications | `Subscribe` is defined (`client.proto:45`, `:405-436`); neither `front/public.rs:271-363` nor `work/dispatch.rs:360-474` handles it | Front feed aggregating work feeds, with reset, replay, ack and the focus emission gate |
| Android split connection | `android/app/src/main/java/dev/labgui/remote/split/v1/` holds only `SplitWire.kt` and `SplitValidation.kt`, plus two fixture tests | Connection, enrollment and screens (stage 5) |
| Focus fence beyond compare-and-set (**addition**) | `SetFocus` commits a revision, but no one-shot focus claim, cancellation of unclaimed work or emission gate was found (`store/work/jobs.rs:199`) | See [design.md](design.md#setfocus-and-the-focus-fence) |

## Discarded by the split desktop connection

The connection drains legacy messages
(`fuzukue/src/conn.rs:1115-1124`), and the front answers unlisted operations
`Unsupported` (`secretaire/src/front/public.rs:271-363`). "Wire" means a protobuf
shape exists.

| Capability | Legacy requests (`ae2a59c`, see [routes.md](routes.md)) | Wire at `3e165c3` | Stage |
| --- | --- | --- | --- |
| Chat send, interrupt, streaming | `Prompt`, `DurablePrompt`, `Interrupt`, `StopThread`; `TextDelta` | `Speak`, `Stop`, `ClientDelta` | 1 |
| Thread list and create | `NewThread`; `Threads` | `ListThreads`, `CreateThread` | 1 |
| Thread rename, archive, pin, search | `RenameThread`, `ArchiveThread`, `PinThread`, `EditThread`, `SearchLibrary` | `Search` only | 4 |
| Approval discovery and decision; questions | `ListPendingApprovals`, `DecideApproval`, `Resolve`, `AnswerQuestion` | `ResolveApproval`; none for questions | 1 |
| Jobs, workers, plans, TODOs | `GetThreadJob*`, `WorkerPrompt`, `StopWorker`, `Replan`, `PauseGoal`, `SetTodoState` | `GetJob`, `Cancel`, `ReadLog`, `UpdateTodo`, `UpdatePlan` (partial) | 4 |
| Cards, decks, papers, library | `SelectDeck`, `SaveCard`, `OpenSourceCards`, `SearchLibrary`, `Ledger`; `/deck/*` | `QueryTarget` `document` (partial) | 3, 4 |
| Source edit, save, LSP | `SaveSource`, `SaveFile`, `LspBuffer`, `LspRequest`; `/editor` | `SubmitTarget` `write`, `QueryTarget` `lsp` (partial) | 3 |
| PDF build, cancel, SyncTeX | `BuildPaper`, `CancelBuild`, `TexForwardSync`, `LocatePdf`, `GetPaperPdfMap` | `SubmitTarget` `build`, `Cancel`; none for SyncTeX or the PDF map | 3 |
| Git, history, branch review | `Git`, `History`, `BranchReview` | `QueryTarget` `git`, `SubmitTarget` `git` | 4 |
| Settings, models, permissions, grants | preferences group; folder grants and shell rules; `/settings/*` | `GetSettings`, `UpdateSettings` (nine keys, `client.proto:356-366`); none for grants | 4 |
| Self-update and rollback controls | maintenance group | none | 4, 6 |
| Workspace, files, sidebar | connection group; `ListFiles`, `FindFiles`, `ResolveFile`, `NewDocument` | `ListFolders`, saved views, `QueryTarget` (partial) | 3, 4 |
| Tests, GitHub issues, research | tests and account groups | `QueryTarget` `list_suites`, `SubmitTarget` `verify`; none for GitHub | 4 |
| Extensions, screenshots, questions, session controls | extension group; `SaveScreenshot`, `ClientScreenshotResponse`, `AnswerQuestion`, `CompactSession`, `ResumeNow` | none | 1, 4 |

## Desktop edit and build

W28 report, not passed (2): `SaveSource` and `BuildPaper` are drained by the split
connection, and neither the front nor the work dispatch can save, build or publish.
The path and the minimum slice are in [desktop-paths.md](desktop-paths.md).

## Drift from main that a split integration has to absorb

The split candidate branched from `fa3e05ac0e6294c0bc5cb6b02ddba04ee346df9f`.
Textual merges of `3e165c3` with `ae2a59c` and with `1bcc0b4` are clean
(`git merge-tree`). **Neither merge was compiled or tested.**

| Change on main | Evidence (`ae2a59c`) | Effect on split |
| --- | --- | --- |
| Legacy protocol advanced | `fuzukue-proto/src/lib.rs:102-103` (`WORKSPACE_FILE_REFERENCE_PROTOCOL = 96`) | Shared seams and the inventory fixtures have to be regenerated |
| New thread storage: append log and history index | `secretaire/src/threads.rs:24`, `:26`; `threads/append_log.rs`, `threads/history_index.rs`; append saving opt-in through `FUZUKUE_THREAD_APPEND=1` (`threads.rs:2283`) | The migration planner has to read the new format, or refuse it explicitly. Not verified |
| Approval requester description | `fuzukue-proto/src/approvals.rs` | The split approval prompt has to carry or drop it deliberately |

## Verification not run

No test suite was run for this inventory. It rests on source reading, textual
merges, the coverage script and the recovered
[W28 rehearsal report](w28-rehearsal-report.md).
