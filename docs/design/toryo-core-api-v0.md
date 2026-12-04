# toryo-core API v0

[設計案](toryo-core-api.md)（`e216039`）に基づく v0 の API 契約。第1段階の実装と未完了項目は[照合記録](toryo-core-v0-read-reconciliation.md)を参照。

対象は Windows、macOS、Linux の各ホスト上のワークスペースの登録・取得・一覧・開閉・削除、命令の投入と仕事の状態・結果・中止、ファイルと変更の参照、要求・現況・イベント・成果物の取得。ホストをまたぐ集約は呼び出し側が担う。登録ディレクトリへの書き込み（`save_file`、`apply_result`、直接実行を含む）、取り込みと push 許可、エージェント・子仕事・メッセージ、一時中断・セッション再開・引き継ぎ、skill・モデルは設計案に残す。障害後の命令の照合は v0 に含む。

v0 は Windows、macOS、Linux で操作できる。Linux では、仕事ごとの実行を OS が強制する実隔離の境界内で動かす。作業ディレクトリを分けるだけの分離は実隔離とみなさない。Windows と macOS では v0 の隔離に未対応の部分があること、その範囲と影響を利用者に開示したうえで、そのワークスペースと実行モードについて明示承認を得る。承認はワークスペースと実行モードに結び付けて保持し、同じ組の各仕事で繰り返し求めない。承認がない間は仕事を開始しない。

ワークスペースのネットワーク設定は `allow_network`（runner が提供する通常のネットワーク許可）と `allow_local_connections`（macOS の IP ループバック許可）。どちらも既定は `false`。保存済み設定・実行方針のフィールドがなければ `false` とし、旧キー `network_access` の真偽値および `Denied` / `Full` を `allow_network` に読み替える。runner が要求された許可に対応しなければ `SandboxUnavailable` を返す。

登録時に両方の値を指定できる。閉鎖中は所有者が `set_workspace_network_access` で `allow_network` を変更できる（`Denied` は `false`、`Full` は `true`）。この操作は `allow_local_connections` を保持する。同じ値の再指定では承認を保持し、変更すると保存済みの承認をすべて失効させる。以前の承認要求を再送しても承認は復活しない。

所有者は `workspace_execution` が示す対象モードの現在の `ExecutionPolicy` を確認し、必要な承認を閉鎖中に `approve_weak_isolation` で記録する。承認が必要なモードでは、同一方針の承認がある場合に限り命令を受理する。方針には両設定値と制約・理由が含まれる。実行結果には起動に使った方針を記録する。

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
struct RunSettings {
    slots: NonZeroU32,
    allowed_ignored_inputs: Vec<RelPath>,
    excluded_inputs: Vec<RelPath>,
    allow_network: bool,
    allow_local_connections: bool,
}
enum NetworkAccess { Denied, Full }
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

すべての呼び出しに認証済みの `ActorId` が付くことを契約上の前提とし、core は対象と操作の認可を検査する。現段階の core は呼び出し元を認証せず、渡された ID と仕事の所有者を照合する。呼び出し側が ID を認証して安全に渡す必要があり、権限の変更・取消を扱う仕組みとその検証は未実装である。返り値は `Result<T, Error>` とし、表の `T` は成功型を示す。更新には表の引数に加えて `RequestId` が必要で、`Receipt<T>` を返す。共通エラーは `InvalidInput`（不正な引数）、`Forbidden`（権限不足）、`NotFound`（対象なし）、`Unavailable`（一時的な利用不能）。更新には `RequestConflict` と `RequestExpired` も適用する。

| 操作 | 引数 | 成功型・返す内容 | 固有の失敗 |
| --- | --- | --- | --- |
| `register_workspace` | `HostPath, RunSettings` | `Workspace`（`Closed`） | `InvalidRoot`、`RootOverlap`、`RepositoryAlreadyRegistered` |
| `get_workspace` | `WorkspaceId` | `Workspace` | — |
| `list_workspaces` | `PageArgs` | 認可済みの `Page<Workspace>` | `InvalidPage` |
| `open_workspace` | `WorkspaceId` | `Workspace`（`Opening` または `Open`） | `SandboxUnavailable`、`WorkspaceBusy`、`RecoveryRequired` |
| `close_workspace` | `WorkspaceId` | `Workspace`（`Closing` または `Closed`） | `WorkspaceBusy`、`RecoveryRequired` |
| `delete_workspace` | `WorkspaceId, DeleteConfirmation` | `DeletedWorkspace` | `WorkspaceBusy`、`RetainedData` |
| `set_workspace_network_access` | `WorkspaceId, NetworkAccess` | `Workspace`（`Closed`） | `WorkspaceBusy` |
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

登録では通常の Git 作業ディレクトリを実体パスで識別する。登録先そのものがシンボリックリンクである場合、実体パスが別の登録先と同一・親子の場合、Git 管理領域を共有する場合は拒否する。登録解除は `Closed` のときに明示確認を受け付け、未解決の変更がある場合や成果を残したと確認できない場合は `RetainedData` とし、成果を残したと確認できてから登録解除する。利用者のディレクトリは登録解除後も保持する。

開く際は登録時の実体と隔離を再確認する。命令は `Open` で受理し、そのサンドボックスでのみ開始する。受理時に入力を固定し、指定版の参照元を照合して基準コミットまたは観測内容が変わっていれば `StaleVersion` とする。受理から実行・回復に必要な間は入力を保持し、その後に参照元が変わっても入力は差し替えない。タイムアウトは実行開始から数える。既定の `Auto` は適合する枠が空くまで受付順に待つ。指定枠は対象ワークスペース内の現世代に限り、使用中なら `SlotBusy`、世代違いなら `StaleSlot`。共有ビルド環境の使用は排他とし、使用中なら共有ビルド専用の先着順の列で待つ。命令の書き込みは専用作業領域に限り、登録先、他の枠や元の Git 管理領域への書き込みを許さない。書き込み命令の成果は Toryo 管理領域に保存した固定版と成果物の参照で取得できる範囲までとし、登録先の内容・index・ブランチには反映しない。読み取り専用の命令や未実行の仕事の `output` は `None`、実行済みの書き込み命令で成果を保全できなければ `Unavailable` とする。作業枠の複製、マウント、キャッシュの方式は公開型に含めない。

## 実行境界と承認

設計上の書き込み境界は、シンボリックリンク、別名、一時領域を経由する場合も、解決先がその仕事の専用領域に収まることを要件とする。各 runner で検証した範囲は受け入れチェックに記す。

参照 API はパスと所有者を照合する。命令のホスト読み取り範囲は runner と OS の権限で決まり、特に macOS では OS が許す範囲でワークスペース外も広く読める。ワークスペース外の秘密が守られる保証はない。Linux のマウント境界、既知の保存先からの入力除外、環境変数・継承ハンドル・既存接続の制御は個別に評価する。Windows では Credential Manager の合成資格情報へのアクセス拒否を確認した一方、読み取れる同一ユーザーの DPAPI 暗号文は復号できた。固定入力と書き込みは各 runner が報告する制約に従う。詳細は[受け入れチェック](toryo-core-v0-first-stage-acceptance.md)を参照。

ネットワークの opt-in は既定で無効。仕事内の通信やホストへの到達範囲は OS ごとの規則に従う。許可された通信経路があれば、命令が読める情報を外部へ送信し得る。

起動前にファイル、ネットワーク、環境、子孫停止の能力を検査し、成立・欠落・未検証と影響を提示する。Windows と macOS では開示した不足を承認できる。Linux のネットワーク opt-in には、ネットワークを緩和する前の隔離が成立し、緩和後の方針について承認が必要となる。承認はワークスペース、ホスト・利用者、バックエンド、runner、モード、方針の版、設定および理由文を含む制御レポートに結び付く。一致しない新しい方針には再承認を要する。呼び出し側が承認を提示し、core が対象と内容を照合する。通常の命令承認や再送から承認を推定せず、起動失敗時に暗黙に制限なしへ移行しない。

中止、タイムアウト、通常終了、閉鎖、監督側消失では、適用した強制境界の停止手順に従って子孫を停止し、成果とログを保全して掃除する。停止手順で残留を解消できない場合や検査に失敗した場合は `Unknown` とし、枠を `Quarantined`、必要に応じてワークスペースを `RecoveryRequired` とする。再起動後も runner、残留処理、成果を照合し、安全を確認するまで隔離を維持する。Linux は PID namespace で `setsid` した子孫も追跡する。Windows は所属プロセスを Job Object で追跡する。Job 外から起動されたプロセスや、macOS で初期プロセスグループから離脱した子孫の停止は保証しない。

macOS の初期プロセスグループの掃除はベストエフォートで行う。リーダーを回収した後の `getpriority(PRIO_PGRP, …)` が `ESRCH` を返すと、その時点の検査ではメンバーが見つからなかったものとして掃除を終える。まれに、処理中だった初期グループへの加入が検査後に成立して、仕事の完了を報告した後も子孫が残る。書き込みモードでは、成果が保存されて枠が再利用された後も、残った子孫がワークスペース内の書き込み可能なファイルを変更し続けることがある。Seatbelt の継承規則から、その子孫にも元のサンドボックス制約が適用されると見込む。この競合での継承は実機で個別に検証していない。[macOS の受け入れチェック](toryo-core-v0-first-stage-acceptance.md#macos-の起動前検査とプロセス群の掃除)

### Linux のネットワーク境界とシステムコール

既定（`allow_network: false`、旧 `Denied`）では Bubblewrap が専用の network namespace を作る。仕事は namespace 内で IPv4、IPv6、Unix、netlink の socket を使い、自分で起動した loopback の listener に接続できる。ホストの loopback は namespace の外にある。

`allow_network: true`（setter の `Full`）を承認すると、Bubblewrap を起動する Linux ホストの network namespace を共有する。ホストの loopback、private network、経路のある外部ネットワークへ接続でき、到達可能な場所で待ち受けられる。abstract Unix socket も、接続先のアクセス制御が許す範囲で共有する。IP アドレス、ポート、宛先、方向への追加制限はない。ファイル、環境、権限、プロセスの制約は維持する。ホストの DNS 設定はマウントしない。

network namespace は VM socket（`AF_VSOCK`）を区切らず、io_uring は `socket` を呼ばずに socket を作れる。また、`request_key` は仕事の network namespace の外で通信する host の helper を起動しうる。このため runner は seccomp filter を併用する。

| 呼び出し | 結果 |
| --- | --- |
| `AF_VSOCK` を指定した `socket` / `socketpair` | `EPERM` |
| `io_uring_setup` / `io_uring_enter` / `io_uring_register` | `EPERM` |
| `request_key` | `EPERM` |
| x86_64 の x32 番号による上記の呼び出し | `EPERM` |
| ほかの architecture の呼び出し口（x86_64 上の 32-bit x86、aarch64 上の 32-bit Arm） | process を `SIGSYS` で終了する。32-bit の実行ファイルは仕事内で動かない |
| 上記以外のアドレスファミリーとシステムコール | この filter は制限しない |

filter は Bubblewrap を起動する直前に導入し、サンドボックス内の全 process が引き継ぐ。導入できなければ何も実行しない。runner の起動前検査に失敗するホストでは隔離を提供できず、開く操作は `SandboxUnavailable` 系のエラーとなる。検査後の起動で失敗した仕事は `StartFailed` となる。filter なしの実行には移らない。対象は x86_64 と little-endian の 64-bit aarch64 で、ほかの architecture では起動しない。適用した制約は `system call filter` として実行方針と結果に記録する。

既定と `Full` の両方で `AF_VSOCK`、io_uring、`request_key` を拒否する。これらの制約はホストの network namespace を共有しても適用される。

規則は [Codex の `seccomp.rs`](https://github.com/openai/codex/blob/b5f14a17b37bfe554022d900ba130227377fc5f1/codex-rs/linux-sandbox/src/seccomp.rs)（Apache-2.0）の `VmSocketRestricted` から VM socket と io_uring の部分を移植した。実測した範囲と残る制限は[受け入れチェック](toryo-core-v0-first-stage-acceptance.md#linux-のシステムコール境界の実測)に記録する。

#### Ubuntu で Bubblewrap が起動できない場合

Ubuntu のカーネル設定や AppArmor が非特権ユーザー名前空間の利用を制限し、Bubblewrap の起動前検査が失敗すると、Toryo は命令を開始しない。Rust API の `open_workspace` と、開いているワークスペースでの `submit_command` は、runner に起動不能の理由がある場合に `Error::SandboxUnavailableWithReason` を返す。エラーの表示と `workspace_execution` の `policy.unavailable` には、起動前検査で得た Bubblewrap の標準エラー出力の抜粋が含まれる。たとえば、ループバックの設定が拒否された場合は `bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted` が表示される。

管理者はホストの方針に合わせて、実際に使う Bubblewrap の実行ファイルに適用する AppArmor プロファイルに `userns,` を許可できる。この許可はそのプロファイルの対象に限られる。カーネル自体が非特権ユーザー名前空間の作成を禁止している場合は、該当するキーがあるホストで `kernel.unprivileged_userns_clone=1` を選べる。AppArmor によるこの制限をホスト全体で解除する選択肢は `kernel.apparmor_restrict_unprivileged_userns=0`。いずれの sysctl も対象ホスト全体に作用する。Toryo は sysctl や AppArmor プロファイルを変更しない。管理者が設定を変更した場合は、Toryo Core を開き直すと起動前検査が再実行される。[Ubuntu 24.04 LTS リリースノート](https://documentation.ubuntu.com/release-notes/24.04/)

### macOS と Windows の接続範囲

macOS の Seatbelt runner は既定で仕事が起動したサーバーも含め IP ループバックを拒否する。`allow_local_connections` は IPv4 / IPv6 のループバックでの待ち受けと接続を許可し、Mac ホストのループバック上のサービスにも到達し得る。ローカルプロキシは外部に通信を中継できる。`allow_network` は通常の IP 通信とループバックを含む。ポート単位の権限は対象外とする。[macOS 接続権限の受け入れチェック](toryo-core-macos-network-acceptance.md)

Windows の AppContainer は既定でネットワーク capability を持たず、`allow_network` は外向きの `internetClient` だけを付与する。仕事内で起動した TCP listener には両設定で接続できた。ホスト側のループバックは opt-in 後も拒否され、WSL・LAN の private network を許可する capability は付けない。ファイアウォールやホスト設定の制約は残る。標準ユーザーの対話デスクトップでの適合は未検証。[Windows の先行検証](../experiments/toryo-windows-public-api-verification.md)

## 参照と観測

ファイル参照は登録先・枠・ブランチの固定した観測、または保存済みの仕事の成果版に対して行う。登録先・ブランチ・固定版の参照は `Closed` でも可能。現在の参照元が未観測なら `list_files` と `read_file` は `Pending` を返す。基準コミットが存在しない場合だけ `base_commit` は `None`。現世代を指す枠の照会と、枠の再利用後も期限まで読める固定版を区別する。ページ位置は主体・認可範囲・操作引数と最初に固定した一覧に結び付ける。次のページでも版を固定し、期限切れの版や無効なページ位置を明示する。`read_file` は通常ファイルを読み、ほかの種類は `UnsupportedFileKind` とする。バイト範囲は対象のサイズ内に限り、省略すると全体を返す。ハッシュは成果物全体に対する値とする。認可済み主体には保存成果とログの元のバイトを返し、内容に基づく伏字は行わない。`get_artifact` は成果物の認可と期限を再検査する。範囲は半開区間 `[start, end)` で、空範囲を許し、逆順またはサイズを超える終端を拒否する。ログ全体のサイズと SHA-256 を参照に保持する。第1段階の読み取り経路ではハッシュの再検証は行わない。

第1段階の `read_saved_file` は主体 ID と仕事の所有者を照合し、期限とパスを検査して、成果版の通常ファイル全体を返す。範囲指定と `FileRead` メタデータを備える `read_file` は後段で扱う。対象には登録先、枠、ブランチ、`View::Current(Source::JobOutput(job))`、`View::Fixed(snapshot)` が含まれる。

観測の読み取り中に外部の保存を検知したら取り直し、安定した状態が取れなければ `Unavailable` を返す。保存済みの追跡ファイルと許可済みの未追跡ファイルを観測し、認可範囲外のファイル・未保存の編集・下記の除外規則に該当するファイルは観測に含めない。コマンドが生成した成果とログの内容は除去しない。無視ファイルは既定で入力にも応答にも含めない。個別に許可した非機密の無視ファイルは命令の入力にだけ渡せる。ワークスペース外を指すリンクはたどらず、パス逸脱は `OutsideWorkspace`。変更はパスごとの有無・内容・種別・モードで比較し、外部変更の主体が確定できなければ `Unknown` とする。片側でも未観測なら重なりは `NotObserved`。双方を観測して重なりがなければ空の一覧を返す。試し統合、行の衝突判定、統合後の検査とその状態は v0 では提供しない（`NotProvided`）。

入力時に除外する秘密情報は、`.gitconfig`、`.git-credentials`、`.env`、`.ssh`、`.codex/auth.json` など、core が認証情報の保存場所として扱う名前・パス、および登録時に `excluded_inputs` で Git の表記どおりの相対パスを指定したファイルを指す。指定したディレクトリの配下も対象とする。Git の追跡状態や `allowed_ignored_inputs` にかかわらず、除外を優先する。v0 はファイルの内容から秘密情報を判定せず、任意の名前で置いた秘密情報は登録時に除外するか、観測元から外す必要がある。runner が別経路で得た情報や生成した出力・ログに対する内容の除去も行わない。

プロセスを開始した仕事では標準出力と標準エラーを個別に保存し、空のストリームにもサイズ 0 の参照を付ける。終了コードによる結果を返すには両方の保存が必要。保存できなかった場合は `SaveFailed` とし、保存できた側の参照は結果に残す。停止を確認できた中止・閉鎖でも、保存できた側の参照は結果に残す。

## 状態と回復

- ワークスペースは `Closed → Opening → Open → Closing → Closed` と遷移する。同方向への再要求は現在の状態を返し、逆方向の遷移中は `WorkspaceBusy`。隔離の準備に失敗し安全に片付けられれば `Closed` に戻る。残留処理や成果を照合できない場合は `RecoveryRequired` とし、照合後に安全な状態へ戻す。
- 閉じ始めたら新規受付と待機分の開始を止め、実行中の仕事は適用された強制境界内の子孫を停止・確認し、確保できた成果と記録を退避して資源を返す。確認不能なら隔離と回復を維持する。待機分は `Queued` のまま保留し、次回の `Open` で認可・隔離・実行条件を再評価する。条件を満たせなくなった仕事は `Failed`（`ConditionsChanged`）。登録先、保存済みの作業データ、未コミット変更、未 push コミットを閉じる操作で破棄しない。

待機中の仕事は、受付時の実行方針を再起動後も保持する。ワークスペースを再度開いて仕事を開始する前に、現在の方針と照合する。制約の追加・強化や、制約レポートの理由文だけの変更でも、方針が一致しなければ仕事を `Failed`（`ConditionsChanged`）として確定する。命令は起動せず、枠の貸し出し、成果やログの保存も行わない。更新後の方針で実行するには、新しい要求として投入する。

- 仕事は `Queued → Running → Succeeded / Failed` が基本。終了コード 0 と結果の保存を確認して `Succeeded`、非ゼロ・タイムアウト・実行準備や結果保存の失敗は `Failed`。待機中の中止は `Cancelled`、実行中の中止は `Cancelling` を経て適用された強制境界内の子孫の終了を確認して `Cancelled`。確認できなければ `Unknown` とし枠を隔離する。先に終状態が確定した場合はそれを返す。閉じる操作や停止による終了を確認できれば `Interrupted`、照合不能なら `Unknown`。いずれも終状態とし、保存済みの成果は参照でき、途中の固定版は `complete: false` と示す。
- 管理領域ごとに core は一つ。受理記録・入力版・実行主体・runner 識別子・枠の世代・ログ位置・成果を永続化する。枠は `Idle → Leased → Cleaning → Idle` と遷移し、成果保全と残留プロセスの掃除を確認して再利用前に世代を進める。照合不能なら `Quarantined`。再起動時は runner と成果を照合し、確定済みの結果や確認できた実行状態を回復する。開始前と確認できた待機分だけを開閉状態と認可・隔離の再確認後に開始できる。結果不明の仕事は自動再実行しない。クライアントの切断後も実行を継続する。toryo 自体の再起動時は同じ照合を行う。

起動時の照合には、開いたときと同じ識別子の workspace backend を使う。プロセスの停止が未確認の仕事では、実行時と同じ識別子の runner がその仕事と子プロセスの停止を確認する。backend が隔離された各仕事の資源とワークスペース全体の片付けを確認できれば、隔離していた枠の世代を進めて `Idle` に戻し、ワークスペースを `Closed` に戻す。照合できなければ `RecoveryRequired` と `Quarantined` を維持し、次の起動で再試行する。確定済みの成果と `Unknown` を含む終状態は保持し、新たに開いたときに待機分だけを固定済み入力で開始する。

## 保持期間

要求・イベント・版・成果など、記録の種類ごとに保持期間を決める。実行や回復に必要なデータは保護し、具体的な日数は容量の実測後に決める。

## 再送・購読・呼び出し方式

更新の受理を `(ActorId, RequestId)` で永続化する。同じ操作と同じ引数の再送は、現在も認可される場合、期限まで元の受理応答と同じ識別子を返す。操作または引数が違えば `RequestConflict`。未受理の要求には受理記録がなく、`get_request` は `NotFound`。応答消失時は同じ ID で照会または再送する。応答の保持期限は `Receipt.expires_at` で示す。受理記録を期限後に整理しても、使用済みの期限切れ ID は識別して `RequestExpired` を返し、新規要求として扱わない。受理後に進む開閉は `get_request` で結果を照会し、命令の実行結果は仕事 ID で照会する。

状態更新と対応するイベントを一緒に永続化し、結果や成果の参照は保存が確定してから公開する。`get_status_snapshot` は同じ時点の現況とカーソルを返す。`subscribe` は同じ主体・対象範囲・認可で、その位置の次からホスト内の確定順に配信する。再接続時は再認証して最後に処理したカーソルを渡し、重複をカーソルで除く。保持期限切れなら `CursorExpired`、対象範囲や認可の変更なら `ScopeChanged`。どちらも現在の認可範囲で現況とカーソルを取り直す。配信中も認可を適用し、閲覧権限のあるイベントと要求原因だけを返す。

toryo のサーバーと非同期クライアントライブラリは、ローカル、WSL、リモート、CLI/MCP アダプターで同じ操作、認可、エラー、イベントの契約を使う。通信アダプターは接続時に認証結果を `ActorId` に変換し、`ProtocolVersion` と v0 操作への対応を照合する。サーバーの待ち受けは既定でローカルに限り、外部公開には認証を必須とする。

## 受け入れ条件

- 同一・親子の実体パス、登録先のリンク、Git 管理領域の重複を拒否する。開閉後も登録先と保存済みデータが残り、実行中や未退避の成果があるワークスペースの削除を拒否する。
- 固定入力で実行し、既定の受付順、指定枠の競合と世代違い、共有ビルドの排他を再現できる。広い読み取り、書き込み境界、認証情報の保護限界、ネットワークの既定拒否と明示許可、隔離不足の承認と開示、強制境界内の子孫の停止を検証する。書き込み成果を枠再利用後も期限内は参照でき、登録先には反映されない。
- 保存済みの変更だけが版付きで見え、主体不明と未観測を空の結果から区別できる。認可、既知の秘密情報パスと無視ファイルの入力時の扱い、差分の両版、重複パス、認可済み成果・ログの無加工の範囲取得とハッシュを検証する。
- 受理・開始・成果保存の前後で停止させ、再送が二重実行にならず、異なる引数の再送と期限切れ ID を拒否し、確定結果と退避成果が回復し、結果不明が自動再実行されないことを確かめる。購読の再開と重複排除、期限切れ・認可変更時の再取得、中止と完了の競合、接続経路間で同じ操作契約を検証する。
