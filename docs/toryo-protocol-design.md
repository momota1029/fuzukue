# toryo 通信プロトコルの現状と設計案

2026-12-06。実装前の設計。対象は toryo、fuzukue-server、fuzukue-client と周辺 MCP。以下の現状はソース上の公開形であり、すべての操作を server が使用中という意味ではない。互換性と更新順序の規則は [update-design.md](update-design.md) を正とする。

## 現状の棚卸し

数え方は型付きメッセージの variant と名前付き MCP tool を各1種類とし、外側の Agent/OwnerCommand も数える。client/server 114（Request 57、Response 39、EventBody 18）、toryo local 77（Request 18、AgentCall 28、Response 31）、desk MCP 19、git-watch MCP 5、build MCP 1、計 **216 種類**。イベントを包む Response::Event や Agent wrapper は別に数える。以下の名前は Rust variant（wire は snake_case）。共通の構造体の全フィールドはリンク先を正とし、表は識別と用途に必要な主要フィールドを記す。

### client → server、server → client

[wire.rs](../crates/fuzukue/src/client/wire.rs) と [protocol](../crates/fuzukue-server-protocol/src/lib.rs#L159): local TCP、改行区切り JSON。Request は `op`、Response/EventBody は `type`。原則接続上で応答、購読は継続する。

| 送信・種類 | 目的と主要 payload | 受信・応答 |
|---|---|---|
| client: ListThreads, CreateThread, GetThread, GetThreadWithDocumentEvents, RenameThread, SetThreadArchived, SetPermissionMode | スレッド一覧・生成・取得・名前・アーカイブ・権限。thread_id、title、archived、mode | server: Threads, Thread, ThreadRenamed |
| client: PostMessage, ExternalEvent, Subscribe, Answer, Approve, Cancel, GetResult | 発言・外部イベント・再生・質問/承認回答・取消・結果取得。thread_id、client_request_id/idempotency_key、text、attachment_ids、after、prompt_id、approved、result_id | server: Accepted(thread_id,cursor), ExternalEventAccepted, Event(thread_id,event), Result(JSON), Error(code,message) |
| client: ListEditorTabs, OpenEditorTab, OpenCreatedDocument, CloseEditorTab, RestoreEditorTab, RecordEditorTabUse, SetEditorTabPinned | タブの永続集合と操作。tab/target、client_request_id、pinned、生成元 cursor | server: EditorTabs(tabs,pinned), EditorTabChanged(tab), CreatedDocumentTab(tab,focus), EditorTabUseRecorded |
| client: WatchEditorTabDrafts, SyncEditorTabDrafts, CloseEditorTabDraftSession, EditorTabDraftCheck | 窓ごとの未保存保護と確認。window_id、revision、protected(tab,draft,pending_save)、clean | server: EditorTabDraftSession, EditorTabDraftSessionClosed, EditorTabDraftsSynced(reopened), CheckEditorTabDrafts(tabs), EditorTabDraftCheckFinished(changed) |
| client: SubscribeEditorTab, SubscribeEditorTabWithDocumentEvents, WatchEditorTabOpenWork, WatchOpenWork | タブ世代の購読、作業監視。tab、thread_id、after | server: Event、OpenWork(thread_id,work JSON) |
| client: ListSidebarItems, CreateMemo, GetMemo, SaveMemo | 文書・メモ一覧、メモ生成/読取/保存。client_request_id、memo_id、tab、expected_revision、text | server: SidebarItems(documents,memos), Memo(id,text,revision) |
| client: RegisterDocument, GetDocument, ListDocuments, ListDocumentRoots, ListFiles, ListLegacyTabDocuments, MigrateDocument, RenameDocument | 文書登録、所在/移行/改名。document_id、locator(toryo_id,root_id,relative_path)、operation_id、destination、expected_revision | server: Document, Documents, DocumentRoots, FileEntries, LegacyTabDocuments, DocumentRenamed(document_id,operation_id,locator,display_name) |
| client: PostDocumentInstruction, PostDocumentEdit, ReadDocument, GetDocumentEditProposal, PreviewDocumentEdit, WriteDocument, ReadFileChunk, WatchFile | 指示・編集提案・読取・比較保存・変更監視。document_id、route、text、edit/base/proposal、operation_id、expected_revision、offset | server: Accepted, DocumentRead(snapshot), DocumentEditProposal(edit,proposal), DocumentEditPreview(preview), DocumentWrite(outcome), FileChunk(chunk), FileChanged(revision) |
| client: ReconnectDocument, NewDocumentConversation | 文書と会話の親を変更。document_id、client_request_id、expected_parent、thread_id | server: DocumentParentChanged(document_id,thread_id) |
| client: ListAttachments, BeginAttachment, AppendAttachment, FinishAttachment, ReadAttachment, RemoveAttachment | 添付一覧、分割転送、読取、削除。thread_id、attachment_id、name、media_type、size、data、offset | server: Attachments, AttachmentUploadReady, AttachmentChunkAccepted, AttachmentStored, AttachmentChunk(data,end), AttachmentRemoved |

server → client の EventBody は [同定義](../crates/fuzukue-server-protocol/src/lib.rs#L417) の cursor とともに送る。

| event | 意味と payload |
|---|---|
| UserMessage, ReplyDelta, Progress | 発言(client_request_id,text,attachments)、返信差分(text,document_edit)、進捗(text) |
| Question, Approval, Answered, ApprovalDecided, PromptClosed | prompt_id と text または approved。質問と承認の往復・終了 |
| JobLinked, ResultLinked, WorkerStatus, WorkerPrompt, WorkerAnswered, WorkerEvent | job_id、toryo_host/workspace/result_id、status、prompt_id、kind、text。委譲と状態、質問、desk 再起動通知 |
| PermissionModeChanged, AutoApproved, DocumentCreated, TurnFinished | mode、text/prompt_id、creation、outcome。権限、自動承認、生成文書、turn 終了 |

### server ↔ toryo

[local.rs](../crates/toryo-core/src/local.rs#L38)、[local/agent.rs](../crates/toryo-core/src/local/agent.rs#L10)、[bridge.rs](../crates/fuzukue-server/src/bridge.rs): 認証済みローカル接続の改行 JSON。server の bridge は agent または owner_command で包む。Unix socket、Windows pipe、WSL stdio bridge がある。以下は公開 API の棚卸しで、server の呼出範囲より広い。

| 送信・種類 | 目的と主要 payload / 応答 |
|---|---|
| server → toryo: Agent, OwnerCommand | owner 認証と内側 call/command |
| RegisterWorkspace, GetWorkspace, OpenWorkspace, CloseWorkspace, WorkspaceExecution, ApproveWeakIsolation, ObserveWorkspace | request、root/settings、workspace、mode、reviewed policy → Workspace(receipt), WorkspaceInfo, WorkspaceExecution, Version |
| Submit, Status, Events, Result, ReadLog, Cancel | request、workspace/snapshot/command、job、after、artifact/bytes → Accepted, Progress(cursor,event), Result(job,end,output,artifacts,changed), Log, End |
| WriteDocument, RenameDocument, ReadSavedFile | workspace/path、expected_revision/text、request/source/destination、snapshot/path/offset/bytes → DocumentWrite, DocumentRenamed, SavedFile |
| AgentCall: Capabilities, CheckSettings, Selection | runtime/provider、model/effort/fast、job → AgentCapabilities, AgentModel, AgentSelection |
| AgentCall: Submit, SubmitNamed, SubmitModel, Develop, SubmitScoped, SubmitWithSkills, ReconcileSubmission, ReconcileDevelopment | request、AgentRequest、name/selection/test/skills/connection、cancel_pending → AgentSubmission(receipt) |
| AgentCall: Input, SetPermissions, Status, Events, CommonEvents, Result, Cancel | request、job、input/permissions、after → AgentInput, AgentPermissions, AgentStatus, AgentProgress, CommonAgentProgress, AgentResult, End |
| AgentCall: ReadDocument, ListFiles, ReadFileChunk, PublishDocuments, StageAttachment | workspace/path、offset、job/generation、id/size/offset/data → DocumentSnapshot, FileEntries, FileChunk, PublishedDocuments, AttachmentStaged |
| AgentCall: Enqueue, Queue, GitResult, Repair, IntegrateNext | job、workspace、target、test、item → Queue, GitResult または操作結果 |
| AgentCall: ObservePromotion, OrderedIntegration | `job_orchestration` 交渉後。parent → Version、job・config・after・peers → Integration または Pending |
| toryo → server: Authenticated, Error | 認証挨拶、Error(型付き理由)。すべての response は `type` と必要なら `value` |

[AgentEvent](../crates/toryo-core/src/agent.rs#L207) は State(state,slot)、Input(input,delivery)、PermissionChanged、CommandStarted、Question、QuestionClosed、Native(command,method,details)、CommandCompleted(result)。AgentResult は JobResult と要求・command 結果・configured_test を持つ。JobEnd は終了コード、timeout、cancel 等の実行事実であり、作業の意味上の成功報告ではない。[jobs.rs](../crates/fuzukue-server/src/jobs.rs) が worker の状態や prompt を thread event に変換する。

### MCP と経路外

| 送り手 → 受け手 | 名前と目的・主要 payload / 所在 |
|---|---|
| desk agent → server MCP | todo_list/add/edit/set_state/set_spec/remove（todo id、text、state、spec）、delegate（instruction、workspace、after、closes、refs、allow_duplicate 等）、list_jobs、job_status(job_id)、message_worker(job_id,text)、answer_worker(prompt_id,text)、cancel_job(job_id)、retry_integration(job_id, test?, rebase?)。[jobs/tools.rs](../crates/fuzukue-server/src/jobs/tools.rs) |
| desk agent → server MCP | memory_save/list/read/update/delete/condense/restore（scope、id、本文・更新内容・復元先）。[desk/memory.rs](../crates/fuzukue-server/src/desk/memory.rs#L196) |
| agent → git-watch MCP | watch_status、watch_configure(name,thread,repo,remote,branch,interval_seconds 等)、watch_pause(name,paused)、watch_delete(name)、push(workspace,working_directory,remote,branch,commit)。[mcp.rs](../crates/fuzukue-git-watch/src/mcp.rs#L183)。git-watch → server は ExternalEvent(thread_id,idempotency_key,text)、応答 ExternalEventAccepted |
| worker → toryo build MCP | run_tests（設定済みテスト実行）。[build_mcp.rs](../crates/toryo-core/src/build_mcp.rs#L102)。引数は空 object、応答は BuildReport |

経路外には client のローカル draft と旧来のローカル文書、toryo の workspace/成果物と永続状態の直接ファイル操作、git-watch の Git・ローカル DB 読取と定期 polling がある（[watch.rs](../crates/fuzukue-git-watch/src/watch.rs)、[main.rs](../crates/fuzukue-git-watch/src/main.rs#L68)）。server の文書監視も polling に依存する。既存の revision 比較、draft 保護、prompt、worker status はあるが、外部変更と保存競合の統一通知、worker の人間向け節目、意味上の終了結果、通知、更新状態、切断をまたぐ全経路の再生は未統一。現状の progress やプロセス終了を完全な報告とみなさない。worker に節目報告 MCP は現在設定されていない。

## 提案する契約

接続ごとに hello/hello_ack で `protocol_current`, `protocol_min`, `protocol_max`, `capabilities`, `instance_id` を交換し、共通する最高 version と共通 capability を選ぶ。共通版なしは `incompatible_version` で拒否し、必要な中間更新を示す。未対応 capability は送らず、旧相手には既存経路に戻す。許容範囲と更新保証は [更新設計](update-design.md#protocol-互換性と更新順) に従う。現行接続に交渉は未実装。

server は永続 event log の各 stream に単調増加 cursor を付け、保存後に配信する。toryo も job ごとに同様に永続化し、server は受信 cursor と中継イベントを同一 transaction で保存してから ack する。client は適用済み cursor を保持して `subscribe(after)` で再接続し、境界より後を順番に再生する。少なくとも一回配信、event_id で重複排除。履歴保持切れは黙って飛ばさず `cursor_expired` と整合した snapshot と新 cursor を返す。snapshot は未処理の通知、prompt、job/統合状態を含む。stream 間の全順序は保証しない。

全変更要求は scope 内で一意な request_id と同一内容の再試行を使い、受理結果を永続保存して同じ応答を返す。同じ ID で異なる内容は `idempotency_conflict`。job_id、attempt_id、integration_id、event_id を区別し、相関 ID を中継する。エラーは `{code,message,retryable,request_id,details}` とし、競合には現在 revision 等を添える。失敗した副作用の有無が不明なら状態照会で照合し、別 ID で盲目的に再実行しない。

| 新規操作・イベント | 契約 |
|---|---|
| worker → toryo MCP `report_milestone` | job/attempt に束縛した `message`、任意の `step,total`。短い人間向け文、両方ある場合 0 ≤ step ≤ total。toryo が永続化し server が `job.milestone` として再生可能に中継。worker 設定に MCP を明示追加 |
| worker → toryo MCP `report_outcome` | 全 job が終了時に `succeeded / failed / no_change / cancelled` を報告。summary、evidence（commit ID、成果物 ID/path、件数）、failed の reason。ユーザー判断待ちは `needs_user` を追加。toryo が保存、server が `job.outcome` を中継。プロセス exit は別の実行事実。報告なしで終了したら `unreported` とし成功にしない。クラッシュや取消も未報告を隠さない |
| toryo → server → client `notice.created / notice.dismissed` | notice_id、severity、title、body、対象、任意 action と永続状態。ポップアップ表示と既読/消去は client → server の idempotent 要求。切断中も再生 |
| 更新主体 → server → client `update.status` | component、release、phase、progress、reason、timestamp。server 再起動をまたぐ永続状態を再取得し、client は同じ stream で表示。更新自体の手順は更新設計に従う |
| toryo → server → client `document.changed / document.conflict` | document_id、base/current revision、operation_id、競合理由。保存は expected_revision で比較し、失敗時は draft を保持して再読込・比較・解決を促す。既存 WatchFile/WriteDocument と draft session に接続 |
| server ↔ client `prompt.* / draft.*` | 既存の question/approval と window protection を共通 ID・再生契約に載せる。回答は一度だけ確定し、未保存本文はローカルに残す |

例（概念 JSON、実装済み wire ではない）:

```json
{"op":"report_milestone","request_id":"m1","message":"テストを実行中","step":2,"total":3}
{"op":"report_outcome","request_id":"o1","outcome":"succeeded","summary":"修正完了","evidence":[{"kind":"commit","id":"abc123"}],"result":{"commit":"abc123","branch":"refs/jobs/j1","bundle_id":"b1"}}
{"type":"job.milestone","event_id":"e1","cursor":42,"job_id":"j1","attempt_id":"a1","message":"テストを実行中","step":2,"total":3}
{"type":"integration.outcome","event_id":"e2","cursor":43,"integration_id":"i1","job_id":"j1","outcome":"tests_passed","evidence":[{"kind":"test_log","id":"log1"}]}
```

## 自動統合と再作業

`succeeded` かつ commit/branch を生成した job は、toryo が保存した不変 commit ID と完全な Git bundle の artifact ID、到達可能な job ref、base commit を結果に含める。bundle/job-ref package は失敗・needs_user・再作業中だけ保持し、成功反映後（main 昇格は確認後）に削除する。結果 commit は repository に残す。消える作業ディレクトリを参照しない。存在・hash・到達性を検証できなければ統合せず needs_user。各 project は設定で integration branch、明示的な test command（worker と同じ環境、作業ディレクトリ、timeout）、protected paths を持つ。integration branch は任意設定で、未設定なら main を対象にする。設定不足は needs_user。実際の秘密値はイベントやログに載せない。

Toryo は同じ統合先の自動統合を、作業結果の完了順に一件ずつ処理する。再起動時は checkpoint と operation ID で照合して再開し、二重適用しない。隔離候補を main の現 head に適用して設定テストを走らせる。合格後 toryo 自身が main をローカルで compare-and-swap 更新し、直前の main head も記録する。project 設定の integration branch は任意の staging 段階とし、main の検証・昇格を省略しない。テスト後に main が動けば再適用・再テストする。force 更新は禁止。競合は agent 解決 loop へ戻し、試行上限で needs_user。protected paths に触れる候補は停止して needs_user とする。main 昇格は常にローカルのみで、push しない。

toryo は `integration.queued / integration.started / integration.conflict / integration.test_started / integration.outcome` を永続化し、server は同じ ID と証拠を client に中継する。第2の構造化結果は `integrated / promoted / conflict / tests_failed / tests_passed`、summary、base/candidate/result commit、test log artifact、試行番号を含む。`tests_passed` は候補の試験合格、`integrated` は integration branch 更新、`promoted` は main 更新完了を表し、旧 main head・新 head・test evidence を含む。conflict と tests_failed は試行の結果であり自動修復中は最終終了ではない。

失敗時は同じ worker/thread を可能な限り再利用し、新しい job/attempt として自動起動する。元の task、前回結果と commit、対象 integration head、過去の試行要約、テストコマンドと失敗出力（末尾約200行、secret-looking 値を mask）の artifact、または競合ファイルと conflict markers を入力に固定する。worker を再利用できなければ同種の新しい agent job を起動する。競合解決にはさらに元 job の task/summary と integration branch の最近の commit とその意図を渡す。agent は解決理由と変更ファイルを報告し、両側の変更に対する解決を独立したレビュー可能な commit として作る。toryo はその commit と説明、差分、ログへの参照を `integration.resolution` で配信し、その候補で通常のテストを行う。client は要約と完全な log への link、「競合を agent が解決、試行 2/3」などの経過を表示する。テスト失敗も同じ再作業ループに戻る。

初回を含め最大3回の統合候補を試す。各再作業の `job.milestone` と `job.outcome`、`integration.rework_started`（parent job、attempt、原因、入力 artifact）、`integration.resolution`、統合結果を順に記録する。上限、必要な証拠の欠落、報告なし、または解決が project の protected paths に触れる場合は自動反映を止め、`needs_user` と試行履歴・理由・差分/ログ参照を表示する。protected paths は候補の差分で検査し、解決 agent の出力も同様に検査する。人間への通知は通常の競合では progress、上記停止時は notice とする。

push は権限と必要な承認を確認した server が toryo へ送る `push(request_id, workspace, remote, branch, commit, force=false, require_local_tip)` command とする。ここでの `workspace` は Toryo が発行した workspace ID である。agent 自身の `git push` と main 昇格から分離し、既存 git-watch push MCP もこの command に収束させる。同じ `request_id` は一度だけ実行する。指定 commit が branch 上にない場合、non-fast-forward、force は拒否する。`PushOutcome` は `pushed / rejected / failed`、remote ref、要求 commit と remote 前後の commit IDs、理由を持ち、server が永続化して client に中継する。

## 実装順と検証案

1. worker MCP の milestone と必須 outcome、unreported、server/client 中継を追加。実 worker の報告・未報告・切断後再送を試す。
2. 両接続の version/capability 交渉と durable cursor/重複排除を実装。隣接旧新版の組、通信断・再起動・保持切れを試す。
3. 結果 artifact、永続 queue、任意 integration branch、設定テスト、main の CAS 昇格と push command を追加。並行完了、再起動、再送、失敗時の非更新を試す。
4. conflict resolution と test failure の再作業を追加。両側の意図、別 commit、3回上限、protected paths、証拠の欠落を試す。
5. 文書競合、prompt/draft、notice、update status を同じ契約につなぐ。未保存編集と外部変更、承認再送、更新中の再接続を試す。

## 未決事項
- event/log の保持期間と容量上限（期間は30日を提案）。
- protected paths の管理主体と停止後の解除権限、revert UX、promoted / push 通知文言。
- test command の移植性と、worker/thread を再利用できないときの runtime。

## 同じ会話で複数の作業を進める

受付は `delegate` で独立した作業を並行して登録できる。先行作業の結果を使うときは、同じ会話の登録済みジョブ ID を `after` に並べる。未登録の ID、別の会話の ID は受け付けない。登録済みの依存関係は変更しないため、循環しない。

```json
{"instruction":"Verify the updated import and export together.","after":["job-a","job-b"],"closes":[42]}
```

登録時に ID を返す。依存待ちの間は作業コピーを作らず、実行枠を使わない。全件が正常に完了し、Git の取り込み対象がすべて `integrated` になってから作業を開始する。テスト未設定で `not_started` の結果も待機対象になる。同じワークスペースの取り込み済み結果があれば、`observe_promotion` で昇格先の現在の先端を取得する。別ブランチを checkout した作業ツリーでも先行変更を参照できる。

`job_status` と `list_jobs` の `status`、進捗ペインの `OpenWork.jobs[].state` は次の状態を区別する。

| 値 | 意味 |
| --- | --- |
| `queued` | 会話または Toryo の実行枠待ち |
| `waiting_dependency` | 先行作業の完了・取り込み待ち。受付では `after` が指定された全 ID、`blocked_by` が未解決の ID |
| `dependency_held` | 先行作業の失敗、中止、成果未報告、または保留により自動開始を停止 |
| `running` | Toryo が実行を開始 |
| `approval` | フォルダーまたは作業の承認待ち |

保留時には `dependency_held` を受付へ一度通知する。保留は再起動後も維持する。受付は先行作業を調べ、必要なら保留中の依頼を `cancel_job` で取り消し、依存先を選び直して登録する。待機中も `message_worker` で対象を指定できる。

`closes` と `refs` のどちらでも、同じ TODO に未終了のジョブが紐づいていれば、その ID を示して二重登録を拒否する。下書きは開始時にも再確認する。意図して同時に扱う場合に限り `allow_duplicate: true` を指定する。同一ターンで同じ依頼を再送した場合は従来どおり登録済みの ID を返す。

実行開始時、同じ Toryo ホスト・ワークスペースの他の作業と、指示中のファイル名、生成予定パス、編集中のパス、取得済みの結果差分を照合する。重なる可能性があれば、受付の通知と `job_status.overlap_warning` に対象 ID とパスを示す。ファイル名やパス末尾を使う推定なので、検出漏れや誤検出があり得る。作業はそのまま続ける。

`job_orchestration` を client ↔ server と server ↔ Toryo で個別に交渉する。未対応の client には依存待ち・保留を `queued`、再適用待ちを `stopped` として返す。未対応の Toryo には従来の `integration` を使い、最新の昇格先を取得できない依存作業は理由を示して停止する。会話 DB は schema 24 のまま、既存の `worker_jobs.spec`、`remote`、通知記録を利用する。

## ステップ3の設定と運用

書き込み可能な server の Toryo project route で、変更のある job が `succeeded` を報告すると、server は結果を統合キューに送る。候補のテストには route の `test.argv` と `test.timeout`（ミリ秒）を使う。`integration_branch` は任意のローカル staging branch、`protected_paths` はリポジトリ相対のファイル名またはディレクトリ名の配列である。昇格先の `main` と staging branch は、それぞれ元の作業ツリーまたはリンクした作業ツリーで checkout したままにできる。Toryo を再起動した場合、ワークスペースを開くと保留中の統合から再開する。

`integration_checkout_branch` を設定した route は、登録ワークスペースのルートで checkout 中の指定ブランチだけを昇格先とする。job の base がその履歴にあり、ワークツリーが clean であることを検査し、隔離候補のテスト合格後に Git の fast-forward でブランチとワークツリーを更新する。`integration_branch` との併用はできない。Windows/WSL 自己更新の構成では、WSL の登録ブランチをこの方法で更新し、Windows Toryo にはリリースコーディネータが直接ビルドを投入する。

統合予定の job は投入前に `integration_preflight` で取り込み先を確認する。追跡対象ファイルにステージ済み・未ステージの変更がある場合や、merge、rebase、cherry-pick、revert、bisect などの操作中は、受付に理由と手動統合の案内を通知する。インデックスがロックされている場合、同じブランチが複数箇所で checkout されている場合、`assume-unchanged` や `skip-worktree` で変更を確認できない場合も自動昇格を止める。作業コピーでの実装は続行する。

テスト合格後、Toryo は `git update-ref --stdin` の `prepare` で全昇格先の旧 commit ID を照合して参照をロックする。checkout 中の各作業ツリーではインデックスをロックし、更新直前にブランチと作業状態を再確認する。一時的な HEAD とインデックスのコピーを使い、強制オプションを付けずに `git checkout --no-overwrite-ignore` でテスト済みの先端（fast-forward 先またはマージ結果）を反映する。利用者の HEAD は元のブランチを指し続ける。全作業ツリーの更新に成功してから、昇格先の参照と処理済みの印を一つのトランザクションで確定する。checkout されていないブランチは参照だけを更新する。

未追跡ファイルは Git の無視対象も含めて残す。上書きが必要な場合はパスを示して `needs_user`（受付では `stopped`）で停止し、昇格先の参照を動かさない。`job_orchestration` を交渉済みなら、対象パスは `job_status` の `integration.conflicting_paths` からも取得できる。別の作業ツリーを先に更新していた場合も同じ保護付き checkout で元に戻す。自動で stash や強制復元は行わない。利用者が変更を保存するか該当ファイルを移動し、進行中の操作を終えた後、受付から `retry_integration` で再試行できる。

受付の `job_status` では、実装結果を `implementation`、作業役の設定テストを `worker_tests`、統合候補のテストを `integration.tests` で確認する。`integration.status` は実装待ちの `waiting`、統合処理中の `pending`、未開始の `not_started`、競合による再適用待ちの `needs_rebase`、その他の停止中の `stopped`、統合済みの `integrated`、対象外の `not_applicable` を区別する。手動で取り込む場合は `integration.base` と `integration.result.commit` の差分を確認する。`preexisting_paths` は作業開始時点ですでに差分のあったファイル、`changed_paths` は作業役が変更したファイルで、同じファイルが両方に現れることもある。必要な変更だけを取り込み、テストしてから照合する。

既定プロジェクトのない環境や別フォルダーでは job にテストを指定する。指定しなかった場合も保存済みの結果に対して `retry_integration` に `job_id` と `test`（`argv` とミリ秒単位の `timeout_ms`）を渡して統合を開始できる。停止済みの統合は原因を解消してから `job_id` だけで再試行する。どちらも作業役の再実行は伴わない。

作業役の承認依頼はイベントと現在の質問一覧から復元する。「すべて許可」では権限の範囲内でコマンドの一回限りの承認と、選択したフォルダーの実行方針の承認を自動で行う。フォルダーの承認は同じ作業先・ユーザー・ホスト・実行方針に対して次回以降も有効になる。未回答のカードは 10 分経過後に一度だけ受付に通知する。

Toryo は結果の確定時に順序を永続化する。受付は同じ昇格先に自動統合する他のジョブの ID を `ordered_integration` に渡す。先に完了した結果が未登録の場合は `Pending` で待ち、先行結果の登録後に再試行する。再起動時も、同じ Git ディレクトリを共有する作業ツリーの保留中の結果を完了順で処理する。古い記録同士では登録順を使う。

各候補は直前の昇格先に対して `git merge-tree` で作成する。競合時はブランチ、インデックス、作業ツリーを変更せず、元の結果と bundle を保持する。Toryo の結果は `conflict` のまま、交渉済みの相手には `conflicting_paths` を添える。受付では `integration.status = needs_rebase` と `integration.conflicting_paths` を確認できる。

`retry_integration` に元の `job_id` と `rebase: true` を渡すと、現在の昇格先に元のパッチを再適用するジョブを登録し、`resolution_job_id` を返す。登録済みなら同じ ID を返す。元のテスト設定を引き継ぐため `test` は併用できない。既定ではマージ競合で取り込みが止まると、fuzukue-server が同じワークスペースに競合解消ジョブを一度だけ登録する。サーバーの `config.toml` で対象の Toryo route に `auto_resolve_conflicts = false` を指定すると無効にできる。競合解消ジョブがテストを通過して取り込まれると、Toryo は元のジョブも取り込み済みにする。

front desk の `push` は `workspace` で開発環境を選ぶ。省略時は既定の環境を使う。`working_directory` にはその環境上の Git 作業ツリーのルートを絶対パスで指定する。server は Toryo の `open_directory` で作業ツリーの workspace ID を取得する。環境に `project_workspace` が設定されている場合は `working_directory` を省略でき、その ID を使う。Git Watch の `push` は環境名を必須とし、同じ処理に転送する。

ユーザー起点のターンでは、開始時の権限が「すべて許可」なら直接実行する。それ以外の書き込み可能なモードでは、解決した workspace ID、remote 名、branch 名、完全な commit ID を承認に紐づける。作業完了通知のターンでは「すべて許可」で指定コミットがローカルブランチの先端に一致する場合に限り実行する。いずれも結果を記録する。統合結果の `conflict` と `tests_failed` はログと bundle を保持する。再作業の自動起動はステップ4で扱う。


## 会話モデルの選択

client/server の hello で `conversation_model_choices` を双方が提示した場合、client は `{"op":"get_conversation_model_choices","thread_id":"…"}` を送れる。応答は `{"type":"conversation_model_choices","models":["…"],"model":null,"default":"…"}`。各 `models` 要素は表示名と ID を兼ねる。サーバーの `models.front` を先頭に、明示された非空の `models.consult` を重複なく加える。consult の暗黙の既定値や、別 adapter を使う worker のモデルは選択肢に含めない。存在しない thread は error を返す。`model` は保存された上書きであり null は `default` を使う。既存 API で設定済みの値は選択肢外の場合もある。再利用するランタイムのモデルが記録済みの場合は、任意フィールド `current` で返す。画面の現在値は `current`、`model`、`default` の順に使う。

変更は既存の `{"op":"set_conversation_model","thread_id":"…","model":"…"}`、既定に戻すには `model:null` を使う。応答は `conversation_model`。稼働中の turn では変更を拒否し、変更後の次の turn は保存済み会話履歴を新しいモデルのセッションに渡す。上書きは thread ごとに永続化される。既存の get/set の動作は変更しない。capability を提示しない旧サーバーには新操作を送らず、設定 UI で一覧を利用できないと扱う。
