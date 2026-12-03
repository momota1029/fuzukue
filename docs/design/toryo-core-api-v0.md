# toryo-core API v0

[設計案](toryo-core-api.md)（`e216039`）に基づく、承認済みの範囲の API 契約。実装はこれから行う。末尾の確認事項は未決定とする。

対象は一つの Linux ホスト上のワークスペースの登録・取得・一覧・開閉・削除、命令の投入と仕事の状態・結果・中止、ファイルと変更の参照、要求・現況・イベント・成果物の取得。ホストをまたぐ集約は呼び出し側が担う。登録ディレクトリへの書き込み（`save_file`、`apply_result`、直接実行を含む）、取り込みと push 許可、エージェント・子仕事・メッセージ、一時中断・セッション再開・引き継ぎ、skill・モデルは設計案に残す。障害後の命令の照合は v0 に含む。

## 型

Rust の擬似コード。識別子は型ごとにホスト内で一意の値（`RequestId` は呼び出し側が生成し、主体内で一意）。`NonZeroU32` は正の 32 ビット整数、`Stream<T>` は順序付きの逐次応答を表す。`HostPath` はホスト上の絶対パス、`RelPath` は対象ルートからの相対パス。各パスは Linux のバイト列を保持し、正規化済みの相対パスに `..` は含めない。空の相対パスはルートを表す。版は固定した観測の識別子で、同じ基準コミットでも保存済みの変更は異なり得る。

```rust
struct ActorId(String);
struct RequestId(String);
struct WorkspaceId(String);
struct RepoId(String);      // 共有する Git 管理領域の識別子
struct JobId(String);
struct SlotId(String);
struct SnapshotId(String);
struct ArtifactId(String);
struct CommitId(String);
struct BranchName(String);
struct HostPath(Vec<u8>);
struct RelPath(Vec<u8>);
struct Cursor(String);
struct PageToken(String);
struct Time(u64);           // UTC の Unix 時刻（ミリ秒）
struct Duration(u64);       // ミリ秒
struct ProtocolVersion(u16); // v0 は 0

enum WorkspaceState { Closed, Opening, Open, Closing, RecoveryRequired }
struct Workspace { id: WorkspaceId, repo: RepoId, root: HostPath,
                   settings: RunSettings, state: WorkspaceState }
struct RunSettings { slots: NonZeroU32, allowed_ignored_inputs: Vec<RelPath> }
struct DeleteConfirmation { confirm_unregister: bool }
struct DeletedWorkspace { id: WorkspaceId, deleted_at: Time }
struct SlotRef { id: SlotId, generation: u64 }
enum SlotState { Idle, Leased, Cleaning, Quarantined }
struct Slot { reference: SlotRef, ws: WorkspaceId, state: SlotState }
enum Placement { Auto, Slot(SlotRef), SharedBuild }
enum Mode { ReadOnly, Writable }
struct Command { argv: Vec<String>, cwd: RelPath, mode: Mode,
                 placement: Placement, timeout: Duration }

enum Source { Registered, Slot(SlotRef), Branch(BranchName), JobOutput(JobId) }
enum View { Current(Source), Fixed(SnapshotId) }
struct Version { id: SnapshotId, ws: WorkspaceId, source: Source,
                 base_commit: Option<CommitId>, expires_at: Time }

enum JobState { Queued, Running, Cancelling, Succeeded, Failed, Cancelled,
                Interrupted, Unknown }
struct Job { id: JobId, ws: WorkspaceId, actor: ActorId, input: Version,
             placement: Placement, slot: Option<SlotRef>, state: JobState }
enum JobEnd { Exit(i32), TimedOut, Cancelled, Interrupted, Unknown,
              StartFailed, SaveFailed, ConditionsChanged }
enum SavedOutput { None, Snapshot { version: Version, complete: bool }, Unavailable }
struct JobResult { job: JobId, end: JobEnd, output: SavedOutput,
                   artifacts: Vec<ArtifactRef>, expires_at: Time }

struct PageArgs { after: Option<PageToken>, limit: NonZeroU32 }
struct Page<T> { items: Vec<T>, next: Option<PageToken> }
struct ByteRange { start: u64, end: u64 }  // 半開区間
enum FileKind { Regular, Directory, Symlink, Gitlink, Other }
struct FileEntry { path: RelPath, kind: FileKind, mode: u32, size: Option<u64> }
struct FileList { version: Version, entries: Page<FileEntry> }
struct FileRead { version: Version, entry: FileEntry, range: ByteRange, bytes: Vec<u8> }
enum ChangeKind { Added, Modified, Deleted }
struct Change { path: RelPath, kind: ChangeKind }
struct Diff { before: Version, after: Version, changes: Page<Change>,
              patch: Option<ArtifactRef> }
enum Attribution { Actor(ActorId), Job { actor: ActorId, job: JobId }, Unknown }
struct ObservedChange { change: Change, attribution: Attribution }
enum Observation { Observed(Version), NotObserved }
struct Changes { base: Version, observed: Observation, entries: Page<ObservedChange> }
enum PathOverlap { Observed(Page<RelPath>), NotObserved }
enum TrialMerge { NotProvided }
enum IntegrationCheck { NotProvided }
struct Overlap { base: Version, left: Observation, right: Observation,
                 paths: PathOverlap, trial_merge: TrialMerge, check: IntegrationCheck }

enum ArtifactKind { Stdout, Stderr, Patch, BuildOutput }
struct ArtifactRef { id: ArtifactId, kind: ArtifactKind, size: u64,
                     sha256: [u8; 32], expires_at: Time }
struct ArtifactRead { reference: ArtifactRef, range: ByteRange, bytes: Vec<u8> }

struct Receipt<T> { id: RequestId, accepted: T, expires_at: Time }
enum Accepted { Register(Workspace), Open(Workspace), Close(Workspace),
                Delete(DeletedWorkspace), Submit(Job), Cancel(Job) }
enum RequestState { Pending, Completed, Failed(Error) }
struct RequestRecord { receipt: Receipt<Accepted>, state: RequestState }
enum Scope { AllAuthorized, Workspaces(Vec<WorkspaceId>) }
struct StatusSnapshot { scope: Scope, workspaces: Vec<Workspace>, slots: Vec<Slot>,
                        jobs: Vec<Job>, cursor: Cursor }
struct RequestCause { actor: ActorId, id: RequestId }
struct Event { cursor: Cursor, ws: WorkspaceId, cause: Option<RequestCause>,
               kind: EventKind }
enum EventKind { WorkspaceChanged(Workspace), WorkspaceDeleted(DeletedWorkspace),
                 SlotChanged(Slot), JobChanged(Job), ResultReady(JobId),
                 ArtifactAvailable { job: JobId, reference: ArtifactRef } }

enum Error {
    InvalidInput, Forbidden, NotFound, Unavailable,
    RequestConflict, RequestExpired,
    InvalidRoot, RootOverlap, RepositoryAlreadyRegistered,
    SandboxUnavailable, RecoveryRequired, WorkspaceBusy, RetainedData,
    WorkspaceClosed, StaleVersion, StaleSlot, SlotBusy,
    Pending, ResultExpired, OutsideWorkspace, VersionExpired,
    InvalidPage, InvalidRange, UnsupportedFileKind, CursorExpired, ScopeChanged,
}
```

## 操作

すべての呼び出しに認証済みの `ActorId` が付く。core は対象と操作の認可を検査する。返り値は `Result<T, Error>` とし、表の `T` は成功型を示す。更新には表の引数に加えて `RequestId` が必要で、`Receipt<T>` を返す。共通エラーは `InvalidInput`（不正な引数）、`Forbidden`（権限不足）、`NotFound`（対象なし）、`Unavailable`（一時的な利用不能）。更新には `RequestConflict` と `RequestExpired` も適用する。

| 操作 | 引数 | 成功型・返す内容 | 固有の失敗 |
| --- | --- | --- | --- |
| `register_workspace` | `HostPath, RunSettings` | `Workspace`（`Closed`） | `InvalidRoot`、`RootOverlap`、`RepositoryAlreadyRegistered` |
| `get_workspace` | `WorkspaceId` | `Workspace` | — |
| `list_workspaces` | `PageArgs` | 認可済みの `Page<Workspace>` | `InvalidPage` |
| `open_workspace` | `WorkspaceId` | `Workspace`（`Opening` または `Open`） | `SandboxUnavailable`、`WorkspaceBusy`、`RecoveryRequired` |
| `close_workspace` | `WorkspaceId` | `Workspace`（`Closing` または `Closed`） | `WorkspaceBusy`、`RecoveryRequired` |
| `delete_workspace` | `WorkspaceId, DeleteConfirmation` | `DeletedWorkspace` | `WorkspaceBusy`、`RetainedData` |
| `submit_command` | `WorkspaceId, SnapshotId, Command` | `Job`（入力を固定し `Queued` で受理） | `WorkspaceClosed`、`RecoveryRequired`、`StaleVersion`、`VersionExpired`、`StaleSlot`、`SlotBusy`、`OutsideWorkspace` |
| `get_job` | `JobId` | `Job`（現在の状態） | — |
| `get_job_result` | `JobId` | `JobResult`（終了理由・ログと成果の参照） | `Pending`、`ResultExpired` |
| `cancel_job` | `JobId` | `Job`（中止要求受理時、または確定済みの終状態） | — |
| `list_files` | `WorkspaceId, View, prefix: RelPath, PageArgs` | `FileList`（指定範囲の一覧） | `OutsideWorkspace`、`VersionExpired`、`StaleSlot`、`Pending`、`InvalidPage` |
| `read_file` | `WorkspaceId, View, RelPath, Option<ByteRange>` | `FileRead` | `OutsideWorkspace`、`VersionExpired`、`StaleSlot`、`Pending`、`InvalidRange`、`UnsupportedFileKind` |
| `diff` | `WorkspaceId, before: SnapshotId, after: SnapshotId, prefix: RelPath, PageArgs` | `Diff`（両版と変更一覧。パッチを生成できる変更には参照を付す） | `OutsideWorkspace`、`VersionExpired`、`InvalidPage` |
| `list_changes` | `WorkspaceId, base: SnapshotId, target: View, PageArgs` | `Changes`（起点に対する保存済み変更と主体・仕事） | `VersionExpired`、`StaleSlot`、`InvalidPage` |
| `get_overlap` | `WorkspaceId, base: SnapshotId, left: View, right: View, PageArgs` | `Overlap`（共通の起点から双方が変更したパス） | `VersionExpired`、`StaleSlot`、`InvalidPage` |
| `get_request` | `RequestId` | `RequestRecord`（自分の要求の受理時の応答と処理状態） | `RequestExpired` |
| `get_status_snapshot` | `Scope` | `StatusSnapshot`（ワークスペース、枠、保持中の仕事の現況） | — |
| `subscribe` | `Scope, after: Cursor` | `Stream<Result<Event, Error>>`（`after` の次から） | `CursorExpired`、`ScopeChanged` |
| `get_artifact` | `ArtifactId, Option<ByteRange>` | `ArtifactRead`（全体のサイズ・ハッシュ・期限と指定範囲の内容） | `ResultExpired`、`InvalidRange` |

登録では通常の Git 作業ディレクトリを実体パスで識別する。登録先そのものがシンボリックリンクである場合、実体パスが別の登録先と同一・親子の場合、Git 管理領域を共有する場合は拒否する。登録解除は `Closed` のときに明示確認を受け付け、未解決の変更や未退避の成果があれば `RetainedData` とする。利用者のディレクトリは登録解除後も保持する。

開く際は登録時の実体と隔離を再確認する。命令は `Open` で受理し、そのサンドボックスでのみ開始する。受理時に入力を固定し、指定版の参照元を照合して基準コミットまたは観測内容が変わっていれば `StaleVersion` とする。受理から実行・回復に必要な間は入力を保持し、その後に参照元が変わっても入力は差し替えない。タイムアウトは実行開始から数える。既定の `Auto` は適合する枠が空くまで受付順に待つ。指定枠は対象ワークスペース内の現世代に限り、使用中なら `SlotBusy`、世代違いなら `StaleSlot`。共有ビルド環境の使用は排他とする。命令に登録先や他の作業領域への書き込み、元の Git 管理領域、Git・モデル認証情報を許さない。書き込み命令の成果は Toryo 管理領域に保存した固定版と成果物の参照で取得できる範囲までとし、登録先の内容・index・ブランチには反映しない。読み取り専用の命令や未実行の仕事の `output` は `None`、実行済みの書き込み命令で成果を保全できなければ `Unavailable` とする。作業枠の複製、マウント、キャッシュの方式は公開型に含めない。

## 参照と観測

ファイル参照は登録先・枠・ブランチの固定した観測、または保存済みの仕事の成果版に対して行う。登録先・ブランチ・固定版の参照は `Closed` でも可能。現在の参照元が未観測なら `list_files` と `read_file` は `Pending` を返す。基準コミットが存在しない場合だけ `base_commit` は `None`。現世代を指す枠の照会と、枠の再利用後も期限まで読める固定版を区別する。ページ位置は主体・認可範囲・操作引数と最初に固定した一覧に結び付ける。次のページでも版を固定し、期限切れの版や無効なページ位置を明示する。`read_file` は通常ファイルを読み、ほかの種類は `UnsupportedFileKind` とする。バイト範囲は対象のサイズ内に限り、省略すると全体を返す。ハッシュは成果物全体に対する値とする。

保存済みの追跡ファイルと許可済みの未追跡ファイルを観測し、認可範囲外・未保存の編集・秘密情報は一覧、内容、差分、イベント、成果物に含めない。無視ファイルは既定で入力にも応答にも含めない。個別に許可した非機密の無視ファイルは命令の入力にだけ渡せる。ワークスペース外を指すリンクはたどらず、パス逸脱は `OutsideWorkspace`。変更はパスごとの有無・内容・種別・モードで比較し、外部変更の主体が確定できなければ `Unknown` とする。片側でも未観測なら重なりは `NotObserved`。双方を観測して重なりがなければ空の一覧を返す。試し統合、行の衝突判定、統合後の検査とその状態は v0 では提供しない（`NotProvided`）。

## 状態と回復

- ワークスペースは `Closed → Opening → Open → Closing → Closed` と遷移する。同方向への再要求は現在の状態を返し、逆方向の遷移中は `WorkspaceBusy`。隔離の準備に失敗し安全に片付けられれば `Closed` に戻る。残留処理や成果を照合できない場合は `RecoveryRequired` とし、照合後に安全な状態へ戻す。
- 閉じ始めたら新規受付と待機分の開始を止め、実行中の仕事は子プロセスまで停止し、確保できた成果と記録を退避して資源を返す。待機分は `Queued` のまま保留し、次回の `Open` で認可・隔離・実行条件を再評価する。条件を満たせなくなった仕事は `Failed`（`ConditionsChanged`）。登録先、保存済みの作業データ、未コミット変更、未 push コミットを閉じる操作で破棄しない。
- 仕事は `Queued → Running → Succeeded / Failed` が基本。終了コード 0 と結果の保存を確認して `Succeeded`、非ゼロ・タイムアウト・実行準備や結果保存の失敗は `Failed`。待機中の中止は `Cancelled`、実行中の中止は `Cancelling` を経てプロセス群の終了を確認して `Cancelled`。先に終状態が確定した場合はそれを返す。閉じる操作や停止による終了を確認できれば `Interrupted`、照合不能なら `Unknown`。いずれも終状態とし、保存済みの成果は参照でき、途中の固定版は `complete: false` と示す。
- 管理領域ごとに core は一つ。受理記録・入力版・実行主体・runner 識別子・枠の世代・ログ位置・成果を永続化する。枠は `Idle → Leased → Cleaning → Idle` と遷移し、成果保全と残留プロセスの掃除を確認して再利用前に世代を進める。照合不能なら `Quarantined`。再起動時は runner と成果を照合し、確定済みの結果や確認できた実行状態を回復する。開始前と確認できた待機分だけを開閉状態と認可・隔離の再確認後に開始できる。結果不明の仕事は自動再実行しない。単独起動ではクライアントの切断後も継続し、内蔵起動では親の終了に伴って実行を止め、次回起動で同じ照合を行う。

## 再送・購読・呼び出し方式

更新の受理を `(ActorId, RequestId)` で永続化する。同じ操作と同じ引数の再送は、現在も認可される場合、期限まで元の受理応答と同じ識別子を返す。操作または引数が違えば `RequestConflict`。未受理の要求には受理記録がなく、`get_request` は `NotFound`。応答消失時は同じ ID で照会または再送する。応答の保持期限は `Receipt.expires_at` で示す。受理記録を期限後に整理しても、使用済みの期限切れ ID は識別して `RequestExpired` を返し、新規要求として扱わない。受理後に進む開閉は `get_request` で結果を照会し、命令の実行結果は仕事 ID で照会する。

状態更新と対応するイベントを一緒に永続化し、結果や成果の参照は保存が確定してから公開する。`get_status_snapshot` は同じ時点の現況とカーソルを返す。`subscribe` は同じ主体・対象範囲・認可で、その位置の次からホスト内の確定順に配信する。再接続時は再認証して最後に処理したカーソルを渡し、重複をカーソルで除く。保持期限切れなら `CursorExpired`、対象範囲や認可の変更なら `ScopeChanged`。どちらも現在の認可範囲で現況とカーソルを取り直す。配信中も認可を適用し、閲覧権限のあるイベントと要求原因だけを返す。

core はプロセス内、単独サーバー、CLI/MCP アダプターで同じ型、操作実装、認可、エラー、イベントを使う。通信アダプターは接続時に認証結果を `ActorId` に変換し、`ProtocolVersion` と v0 操作への対応を照合する。内蔵の待ち受けは既定でローカルに限り、外部公開には認証を必須とする。

## 受け入れ条件

- 同一・親子の実体パス、登録先のリンク、Git 管理領域の重複を拒否する。開閉後も登録先と保存済みデータが残り、実行中や未退避の成果があるワークスペースの削除を拒否する。
- 固定入力で実行し、既定の受付順、指定枠の競合と世代違い、共有ビルドの排他を再現できる。範囲外リンク、別の枠・認証情報・未許可のネットワークへのアクセスを隔離し、閉鎖や中止で子プロセスまで停止する。書き込み成果を枠再利用後も期限内は参照でき、登録先には反映されない。
- 保存済みの変更だけが版付きで見え、主体不明と未観測を空の結果から区別できる。認可外・無視ファイル・秘密情報の除外と、差分の両版、重複パス、成果物の範囲取得とハッシュを検証する。
- 受理・開始・成果保存の前後で停止させ、再送が二重実行にならず、異なる引数の再送と期限切れ ID を拒否し、確定結果と退避成果が回復し、結果不明が自動再実行されないことを確かめる。購読の再開と重複排除、期限切れ・認可変更時の再取得、中止と完了の競合、内蔵と単独での同じ操作契約を検証する。

## 利用者の確認が必要な点

1. **保持期間と登録解除。** 元の案に期限の長さや成果の退避確認手段はない。要求・イベント・版・成果ごとに期限を設定し、実行や回復に必要なデータは保護する運用を推奨する。退避確認の方法が決まるまでは、未退避の成果がある登録の解除は拒否する。
2. **観測中の外部保存。** 複数ファイルの保存が重なった際に、どの整合性まで保証するかは未定。検出した変更で取り直し、固定できなければ `Unavailable`、根拠のない主体は `Unknown` とする案を推奨する。
3. **共有ビルドの待機。** 元の案は排他を求めるが、使用中の明示指定を待たせるか失敗させるかは定めていない。まず共有ビルド専用の受付順で待機させる案を推奨する。
