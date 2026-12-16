# toryo-core API 設計案

> 履歴注記（2026-12-16 / TODO 204）。旧サーバー、旧クライアントとそのビルド手順に関する記述は当時の記録です。

本書は [Toryo（棟梁）構想](toryo.md) と [分離設計](fuzukue-client-server-toryo.md) を具体化する提案である。「決定」と記した方針を除き、型、操作名、既定値、実装順は案である。決定を含め、実装済みの仕様を示すものではない。

確定範囲は [toryo-core API v0](toryo-core-api-v0.md) を参照。v0 の対象について本書と記述が異なる場合は、v0 文書を優先する。

## 1. 責務と境界

最初に作る `toryo-core` は、一つの Toryo ホスト上でワークスペースの登録と開閉、サンドボックス、作業枠と共有資源、仕事と成果、取り込み列、許可と Git 転送を管理する。登録ディレクトリは利用者の普段の編集場所とし、Toryo の管理領域に作業枠、ビルド環境、記録を置く。登録・実行の権限を core で検査し、どの入口からも同じ制約を適用する。

画面と編集体験は fuzukue、会話・応対役・承認の提示と記録・仮想ワークスペースは fuzukue-server が担う。fuzukue-server は一つの仮想ワークスペースに複数の `(ToryoHostId, WorkspaceId)` を束ねる。命令ごとに実行先を選び、チャットから仕事の実行先と結果をたどれるようにする。core の操作は一つの Toryo の一つのワークスペースを対象とし、ホストをまたぐ集約は fuzukue-server が行う。通信の待ち受けやエージェント提供元ごとの接続アダプターは core の外に置く。core は許可・予算・記録を管理し、ホスト側アダプターが API キー型の認証付き中継を提供する。公式 CLI 自身のログインは CLI が扱う。既存 Secretaire の worktree・サンドボックスなどは部品ごとに再利用を検討し、公開契約は独立に定義する。

## 2. 主な型

```rust
struct Workspace { id: WorkspaceId, repo: RepoId, root: HostPath, state: WorkspaceState }
struct Job { id: JobId, ws: WorkspaceId, actor: ActorId, input: SnapshotId,
             root: JobId, parent: Option<JobId>, slot: Option<SlotLease>,
             state: JobState, result: Option<ResultRef> }
struct Command { argv: Vec<String>, cwd: RelPath, mode: ReadOnly | Writable,
                 placement: Auto | Slot(SlotId) | SharedBuild,
                 timeout: Duration, skills: Vec<SkillRef> }
struct Slot { id: SlotId, ws: WorkspaceId, generation: u64, state: SlotState }
struct QueueItem { id: ItemId, target: Target, source: CommitId, generation: u64,
                   expected_head: Option<CommitId>, candidate: Option<CommitId>,
                   checks: Option<CheckReportRef>, state: QueueState }
struct Target { repo: RepoId, remote: Option<RemoteId>, branch: BranchName }
enum PermitScope { Once { target: RemoteTarget, commit: CommitId },
                   Auto { target: RemoteTarget } }
struct Permit { id: PermitId, scope: PermitScope, issuer: ActorId,
                expires_at: Time, state: PermitState }
struct JobTree { root: JobId, limits: TreeLimits, used: TreeUsage, state: TreeState }
struct SkillRef { name: SkillName, version: Version, digest: Digest }
struct SkillManifest { bundles: Vec<SkillBundleManifest> } // ファイルごとの相対パスとハッシュを含む
struct ModelChoice { provider: ProviderId, model: ModelId, settings: ModelSettings }
struct ResolvedModelSet { id: ModelSetId, version: Version, roles: Map<Role, ModelRoute> }
struct ModelRoute { primary: ModelChoice, alternatives: Vec<ModelChoice>, required: Capabilities }
struct Handoff { job: JobId, revision: u64, base: CommitId, slot_ref: RefId,
                 skills: Vec<SkillRef>, remaining: TreeBudget, record: HandoffRecord }
struct SessionRef { harness: HarnessId, version: Version, session: SessionId }
struct JobMessage { id: MessageId, job: JobId, sender: ActorId,
                    reply_to: Option<MessageId>, body: MessageKind }
struct Event { cursor: Cursor, ws: WorkspaceId, cause: Option<RequestId>,
               payload: EventKind }
```

`RepoId` はホスト上の Git 管理領域を識別する。ファイルの参照元は登録ディレクトリ・作業枠・ブランチのいずれかで、応答には固定したスナップショット ID と基準コミットを付ける。作業枠の参照には世代も付け、再利用済みの枠への操作を拒む。リモートの許可はホストが登録した接続先の識別子に結び付け、同じ名前でも接続先の変更後は旧許可を使えないようにする。

## 3. 操作

表では認証済みの呼び出し主体を省略する。更新操作には呼び出し側が生成した `RequestId` が必要になる。共通エラーは `InvalidInput`、`Forbidden`、`NotFound`、`Unavailable` とし、下表には主な固有エラーを示す。受理済みの仕事の終了コード、タイムアウト、中止、結果不明は結果または状態で返す。開始や保存の権限は対象と操作ごとに検査する。

| 操作 | 入力 | 成功時の返り値 | 主な固有の失敗・保留 |
| --- | --- | --- | --- |
| `register_workspace` | ホスト上の Git 作業ディレクトリ、実行設定 | 閉じた `Workspace` | `RootOverlap`（同一・親子）、`RepositoryAlreadyRegistered`（Git 管理領域の共有）、`InvalidRoot`（登録先自体がシンボリックリンクなど） |
| `get_workspace` / `list_workspaces` | ID、またはページ位置 | ワークスペースの状態、または認可された一覧 | `InvalidPage` |
| `open_workspace` / `close_workspace` | ワークスペース ID | 現在または遷移中の状態 | `SandboxUnavailable`、`RecoveryRequired` |
| `delete_workspace` | 閉じたワークスペース ID、保持対象の確認 | 登録解除の記録 | `WorkspaceBusy`、`RetainedData`（未解決の書き込みや未退避の成果） |
| `submit_command` | ワークスペース ID、起点の版、`Command` | 入力を固定した `Job` | `WorkspaceClosed`、`StaleVersion`、`SlotBusy`、`SkillUnavailable` |
| `start_agent_job` | ワークスペース ID、起点の版、役割、版付き `ResolvedModelSet`、初回指示、スキル参照、木全体の任意の予算 | セットを固定した根の `Job` と `JobTree` | `AgentUnavailable`、`ProviderDenied`、`ModelUnavailable`、`CredentialUnavailable`、`BudgetExceeded`、`WorkspaceClosed` |
| `spawn_child_job` | 親の仕事 ID、工程 ID、役割、起点の版、指示、委譲する権限と任意の予算 | 版を固定した子の `Job` | `DelegationDenied`、`DepthLimitExceeded`、`JobCountLimitExceeded`、`BudgetExceeded`、`DelegationCycle` |
| `await_children` / `get_job_tree` / `resume_job_tree` | 親の仕事 ID と直接の子 ID 一覧／根の仕事 ID／根の仕事 ID と設定時の有効な予算 | 枠を手放した待機状態と再開条件／系譜・状態・上限と消費量／保存地点から再開した木の状態 | `NotAChild`、`CheckpointUnavailable`、`BudgetExceeded`、`RecoveryRequired` |
| `get_job` / `get_job_result` / `cancel_job` | 仕事 ID、結果取得では必要に応じログ位置 | 状態／終了理由とログ・成果参照／中止要求を受けた仕事または木の状態（先に確定した場合はその終状態） | 結果未確定は `Pending`、保持期限切れは `ResultExpired` |
| `list_files` / `read_file` / `diff` | ワークスペース ID、参照元と相対パス／比較する二つの版、ページ位置または範囲 | 参照元と版付きの一覧／内容／差分 | `OutsideWorkspace`、`VersionExpired` |
| `list_changes` / `get_overlap` | ワークスペース ID、観測対象または比較する版の組 | 主体・仕事 ID・変更パス・観測版／パスの重複、試しの統合による行衝突、統合結果の検査状態 | `VersionExpired`。未観測・未検査は応答内で明示 |
| `save_file` / `apply_result` | ワークスペース ID、相対パス・読み取り時の版・新しい内容／成果 ID・返却形式（差分またはブランチ） | 新しい版、または `Deferred`（衝突箇所・理由と差分またはブランチの参照） | `OutsideWorkspace`、`ResultExpired`、`RecoveryRequired` |
| `enqueue_integration` / `get_integration_queue` / `remove_integration` | ワークスペース ID、対象と固定した成果コミット／対象とページ位置／項目 ID | 項目／順序と各項目の状態／除外後の状態 | `UntrustedSource`、`TargetUnavailable`、`PublicationInProgress` |
| `publish_verified` | 取り込み項目 ID、検査済みコミット、リモート向けの場合は許可 ID | ローカル ref 更新または push の状態、実際に反映したコミット | `NotQueueHead`、`NotVerified`、`PermitDenied`、`TargetMoved`。応答不明は照合待ち |
| `grant_push_permit` / `list_push_permits` / `revoke_push_permit` | 対象・許可範囲・期限・承認の証跡／対象とページ位置／許可 ID | 許可／許可一覧／失効済みの状態 | `InvalidApproval`、`TargetChanged` |
| `compare_skill_manifest` / `put_skill_files` / `seal_skill_bundle` | ワークスペース ID と `SkillManifest`／不足ファイルのハッシュと内容／名前・版と一覧 | 不足ハッシュ一覧／保存済みハッシュ／検証・固定した `SkillRef` | `DigestMismatch`、`InvalidBundle`、`VersionConflict`、`MissingSkillFiles` |
| `pause_job_tree` / `get_handoff` | 根の仕事 ID と停止理由／仕事 ID | 区切りで停止する木の状態／版付き `Handoff` | `CheckpointUnavailable`、`RecoveryRequired` |
| `resume_session` / `start_from_handoff` | 仕事 ID・`SessionRef`／`Handoff` の版・移行先と役割 | 同じセッションの再開状態／引き継いだ仕事 | `SessionUnavailable`、`HarnessIncompatible`、`SkillUnavailable`、`RecoveryRequired`、`BudgetExceeded` |
| `set_workspace_providers` / `resolve_model` | ワークスペースと許可する provider 集合／ワークスペース・役割・必要能力 | 保存した方針／`ModelChoice` と能力・設定時の予算の確認結果 | `ProviderDenied`、`ModelUnavailable`、`CapabilityUnavailable`、`BudgetExceeded` |
| `get_artifact` | ログ・差分・ビルド成果などの参照、必要に応じバイト範囲 | 内容、サイズ、整合性検証用ハッシュ、保持期限 | `ResultExpired`、`InvalidRange` |
| `post_job_message` / `read_job_messages` / `ack_job_message` | 仕事 ID とメッセージ／仕事 ID と受信位置／仕事 ID と提示済みの受信位置 | 保存したメッセージ ID／順序付きの受信分と次の位置／確認済みの位置 | `DirectionDenied`、`JobClosed`、`BudgetExceeded` |
| `request_check` | 自分の仕事 ID、固定した版、許可済みの検査定義 ID | 実行待ちの検査仕事 ID | `CheckNotAllowed`、`BudgetExceeded` |
| `get_request` / `get_status_snapshot` / `subscribe` | 要求 ID／認可済みの対象範囲／同じ範囲と最後に処理したカーソル | 受理の記録／現況と整合したカーソル／その続きのイベント列 | `RequestExpired`、`CursorExpired`、`ScopeChanged` |

**命令の実行。** `Auto` は適合する枠が空くまで受付順に待つ。指定枠はそのワークスペースに属するものに限り、使用中なら `SlotBusy` を返す。共有ビルド環境は排他で利用し、開発用と統合検査用の書き込み可能なキャッシュを分ける。すべて開いたワークスペースのサンドボックス内で実行する。起点は受付時に固定し、書き込み可能な枠には追跡ファイルと許可された保存済みの未追跡ファイルを写す。無視ファイルは個別に指定した非機密入力だけを渡す。登録ディレクトリの Git 管理領域は命令に公開せず、命令のサンドボックスには Git・モデル双方の認証情報を入れない。エージェント本体のモデル認証は第 4 節で扱う。

**観測と反映。** 利用者の保存済み変更と仕事の変更を観測し、主体が特定できない外部変更は「主体不明」とする。エディタの未保存バッファは観測範囲外である。照会は認可された範囲に限り、無視ファイルと秘密入力は既定で公開しない。登録ディレクトリへの反映は直列化し、変更対象の内容・種類・モード・有無を起点と照合する。反映直前の照合で一致すれば自動反映し、相違があれば上書きせず差分かブランチを保存して返す。複数ファイルで条件を満たせない場合は書き込み前に保留する。利用者は、確認と書き込みの間にエディタが保存するとその内容を上書きし得ることの説明を受け、このリスクを受け入れた。隙間を小さくする未検証の案として、Linux でファイルを原子的に入れ替え（例えば `renameat2` の `RENAME_EXCHANGE`）、退避された内容を照合し、違えば戻す方法があるが、競合を完全には防げない。反映前の内容を回復できるよう保存する案も検討する。利用者の Git index と現在のブランチは保持する。ブランチで返すときは Toryo の管理する ref を使う。

**取り込み列と push。** リポジトリー・対象ブランチ単位に反映を直列化する。検証する一時統合コミットには最新の対象先端と列の先行項目を含め、コミット ID と検査設定を固定してサンドボックスでテストと秘密情報検査を行う。先行項目の検査または採用を待つ間、後続の失敗判定は保留する。失敗・衝突・除外が確定した項目を列から外したら、影響を受けた後続の候補を再生成して再検査する。複数の Toryo が同じリモートブランチを扱う場合も列は独立する。non-fast-forward で拒否されたら先端を取得し直し、新しい先端から候補を作り直して再検査する。列の先頭に来た項目だけ、期待した先端から fast-forward で検査済みのコミットそのものを反映できる。先行候補が想定どおり反映された後は、それを含む同一コミットの検査結果を使える。失敗や承認拒否の候補 ref とログを保持し、修正は新しい項目として受け付ける。

リモートへの反映は core がサンドボックスの外で行い、force push は提供しない。個別許可はリポジトリー・remote・対象ブランチ・送信コミットに結び付け、一回限りとする。候補の再生成で送信コミットが変われば再承認を得る。継続許可はリポジトリー・remote・対象ブランチの組に限定する。列から自動で発行する場合も `publish_verified` と同じ経路を使い、送信直前に認可、検査結果、対象先端、許可の有効性を照合する。失効は以後の送信を防ぎ、すでに送信した更新は照会で追跡する。

**スキルの受け渡し案。** 一つの bundle は `SKILL.md` と参照ファイル・スクリプトを含むディレクトリーとする。fuzukue-server は名前・版・bundle と各ファイルの内容ハッシュを含む一覧を送り、Toryo は不足ファイルのみ受け取る。相対パス、ファイル種別、サイズとハッシュを検証し、範囲外へのリンクやパス逸脱、版と内容の不一致を拒否してから固定する。仕事開始時に `SkillRef` を固定し、リポジトリー外の読み取り専用領域から仕事ごとに隔離した HOME などの読み込み位置へ配る。再開・引き継ぎでも同じ版を使い、欠けていれば停止して通知する。子に渡す skill は親に固定されたものの部分集合とする。個人の好みなど私的情報は worker への共有可と明示されたものだけを渡す。

ハーネスの読み込み先は [Codex の公式資料](https://developers.openai.com/blog/skills-agents-sdk) がリポジトリーの `.agents/skills/` を示し、[Codex の公式ソース](https://github.com/openai/codex/blob/main/codex-rs/ext/skills/src/host_roots.rs) では利用者 HOME の `.agents/skills/` と旧 `CODEX_HOME/skills` を扱う。[Claude Code の公式資料](https://code.claude.com/docs/en/skills) は HOME の `.claude/skills/`、プロジェクト内、および `--add-dir` で指定したディレクトリー内の `.claude/skills/` を挙げる。初期案は隔離 HOME の各読み込み位置に読み取り専用でマウントする。プロジェクト・親ディレクトリー・管理者設定・組み込み skill など他の探索先から想定外の skill が入らないことをハーネスの版ごとに検証し、制御できなければ開始を拒む。スクリプトは命令と同じサンドボックスで実行し、skill 自体は実行、ファイル、ネットワーク、認証情報の権限を増やさない。

**再送と再接続。** 更新操作は主体と `RequestId` の組で記録し、同じ ID・同じ入力には同じ受理結果と識別子を返す。入力が異なる場合は `RequestConflict` とする。期限を過ぎた ID は再利用せず `RequestExpired` を返す。状態更新と再開可能なイベントを対応付けて永続化する。再接続時は再認証し、応答を失った要求は同じ ID で照会または再送する。購読は最後に処理したカーソルの次から再開し、重複はカーソルで除く。カーソル期限切れや範囲変更時は、現在の認可範囲でスナップショットと同時点のカーソルを取り直す。実行中・成果確定・失敗のほか、作業枠、取り込み、許可の更新も通知する。

## 4. fuzukue-server と作業エージェントの連携案

Toryo 内の Codex / Claude Code に、仕事ごとの資格で Toryo の MCP を接続する。fuzukue-server からエージェントには初回指示・追加指示・質問への回答・中止を届ける。初回指示は `start_agent_job` に含め、中止は `cancel_job` で実行状態にも反映する。エージェントから fuzukue-server には進捗・質問・依頼・結果を送る。MCP は認証済みの主体から方向を決め、Toryo は利用者が許したワークスペースと操作の範囲を検査する。エージェントからの依頼はデータとして保存し、依頼を受けた側で新たな実行や認可が必要なら別個に判断する。

エージェント用 MCP では自分の仕事への送信と受信、認可された範囲のファイルと重なりの参照、許可済み検査の実行待ちへの登録と結果照会、自分の成果の取り込み列への投入を許す。push と許可管理の操作は資格の対象外とする。委譲を許可されたエージェントは、自分の仕事を親とする `spawn_child_job` も呼べる。方向別のメッセージ上限を設け、仕事の終端でその資格を失効させる。

Toryo は送信の受理と同時にメッセージを永続化し、fuzukue-server が不在でも保持する。再接続時は受信位置から読み直せる。MCP からはエージェントが読みに行くため、保存・提示済み・応答済みは区別する。実行中の追加指示をいつ提示できるかは、Codex / Claude Code ごとの接続方式で検証する。hooks、app-server、セッション再開を候補とし、実行中に届けられるまでの時間と、中止時の挙動を確認する。

**モデル認証の決定（未実装）。** 認証の種類に応じて次の二つを使い分ける。従来の「認証付き中継を先に検証し、使えなければ二段隔離を検証する」という順序は、公式 CLI 自身のログインと API キー型の違いを踏まえ、この使い分けに置き換える。

- **公式 CLI 自身のログイン。** Toryo は改変していない公式 Codex / Claude Code をそのまま起動し、CLI 自身が提供元と通信する。サブスクリプションなどのログインは利用者本人が各 CLI の公式手順で行う。Toryo はそのトークンを読まず、コピー、中継、差し替えもしない。仕事ごとの HOME に認証ファイルを複製せず、各 CLI が提供する設定場所の指定方法を使う。エージェント本体は自身のログインを読めるが、起動する命令は必ず内側の隔離を通し、環境変数・ファイル・プロセス・接続を通じて認証情報にアクセスできないようにする。Git 認証はエージェント本体にも渡さない。両 CLI の版と対象環境ごとに、ログインを維持したまま全命令経路で隔離を強制できるか実機確認が必要であり、未確認の構成では安全に使えるとみなさない。
- **API キー型の認証付き中継。** OpenRouter などのキーを Toryo に一度登録し、エージェントは限定された中継用の資格で呼び出し、ホスト側が提供元の認証を付ける。提供元のキーはエージェントや命令に渡さない。中継の認可と接続互換性は別途検証する。

[Claude Code の認証・利用条件](https://code.claude.com/docs/en/legal-and-compliance) は、ホストされた場合も含め、改変していない Claude Code に利用者本人が自分のサブスクリプションでサインインすることを妨げない一方、開発者による Claude.ai の認証情報やセッショントークンの収集・保存・仲介、利用者に代わる購読認証での要求の中継を認めていない。公開配布する Toryo について、製品・サービス内で Claude Code を実行・提供する場合は、同資料が別途合意のない限り商用規約への同意、バイナリを改変せず組み込みの認証方法を制限しないこと、利用者の利用を代理支払い・再販・仲介しないことを求めている点に注意し、提供形態と適用条件を確認する。これは法的判断ではない。

[Codex の認証資料](https://developers.openai.com/codex/auth/) は ChatGPT サインインと API キーによる認証を説明する。[設定リファレンス](https://developers.openai.com/ja-JP/docs/config-file/config-reference) は `CODEX_HOME` を使う認証保存先を記載する。[Claude Code の設定資料](https://code.claude.com/docs/en/settings) は `CLAUDE_CONFIG_DIR` を設定場所の指定方法として記載する。実際の認証保存先や OS の資格情報ストアを含む隔離の成立は未確認である。Codex を公開製品に組み込み・ホストする場合の適用条件はここでは未確認とし、Claude と同じ条件だとは推定しない。

### OpenRouter とモデル選択の案

**必須要件。** fuzukue-server の応対役と Toryo の作業エージェントの両方が OpenRouter を使える構成を最初の実装に含める。小説など長い文章の非コード作業も対象とする。API キー型の OpenRouter は認証付き中継の対象とし、中継へのアクセスを呼び出し主体・送信先に縛る。ワークスペースごとに内容を送ってよい provider を許可し、OpenRouter の下流の提供先やルーティングも許可範囲に含める。自動ルーティングやフォールバックで未許可先へ送らない。金額の費用上限は必須とせず、既定は上限なしとする。任意に設定する場合の予約・使用量照合と不明時の扱いは別途検討する。残高切れや提供元の利用量上限で停止した場合は仕事の木全体の状態を保存し、補充やリセット後に再開できるようにする。OpenRouter の自動チャージが有効な場合、残高が尽きて止まる前提は成り立たない（[OpenRouter 利用規約](https://openrouter.ai/terms/)）。

**モデルセットの案。** fuzukue-server がチャットごとにセットを定義・選択・管理する。セットは応対、設計、執筆、推敲などの役割を provider・モデル・設定・必要能力と明示した代替候補の組へ対応付ける。fuzukue-server は仕事投入時に解決済みの版付き `ResolvedModelSet` を渡し、Toryo はセットを固定して provider の許可、モデル能力、設定された場合の予算、キーの有無を検査する。子仕事は同じセットの版を引き継ぎ、権限と、設定された場合の予算の親の範囲内で役割を選ぶ。セット変更は以後の仕事に適用し、実行中の切り替えは明示的な引き継ぎとして扱う。モデルが使えないとき、許可・能力と設定された場合の予算を満たす明記済み代替だけを選び、変更を通知する。代替がなければ通知して保留する。応対役にも同じ代替と通知の規則を適用する。

**決定（未実装）。** OpenRouter キーを Toryo に一度だけ登録し、fuzukue-server の応対役も認証付き中継を使う。別プロセスの toryo がキーを保持し、fuzukue-server は認可された中継を使う。中継不能時は応対のモデル呼び出しも保留し、障害を知らせ、既存の会話表示などローカル操作を残す。キーを作業エージェントや命令へ渡さない。

公式資料の調査（2026-12-04）では、[OpenRouter の Codex CLI 案内](https://openrouter.ai/blog/tutorials/codex-cli-openrouter/) はカスタム provider と Responses API による接続を示す。[OpenRouter の Claude Code 案内](https://openrouter.ai/docs/cookbook/coding-agents/claude-code-integration) は Anthropic Messages 互換 endpoint を示す一方、Anthropic 自社 provider 以外での動作は保証しないと明記する。両者とも設定例は直接接続であり、Toryo 中継、任意モデルのツール呼び出し、セッション再開、予算強制は未検証である。まず両ハーネスと対象モデルの組で実験する。推奨は初期段階では既存ハーネスを先に評価し、自前の最小ループを最初から必須にしないことだが、長文執筆で分量・継続性・文体・分割と再開・ツール呼び出し・費用を実測し、必要な体験を満たせない場合は初期提供に間に合うよう最小ループを作る。現時点で既存ハーネスが小説執筆に十分かは未検証である。

既存 `crates/secretaire` に OpenRouter の記述は見つからなかった。`src/isolated_model.rs` は OpenAI Responses と Anthropic Messages のルートを持つが、固定 endpoint へのツールなし一回限りの要求であり、汎用 provider 切替やエージェントループではない。入力整形・使用量記録などの部品は流用を検討できるが、認証中継、能力検査、送信先の強制と任意の予算管理は別途必要である。

### 入れ子の仕事

**決定（未実装）。** Toryo 内のエージェントから Toryo のエージェントを子仕事として起動できる。既定は深さ 2（根 → 子 → 孫）、木全体で 16 件（根を含む）、同時に動くエージェントは木全体で 4 件とする。必要に応じて Toryo の設定で引き上げ、ホスト側の上限に従う。深さに加え、仕事数と同時実行数を制限する。子に渡す権限は親の許可範囲の一部とする。親は子を待つ間、エージェント枠と計算枠を手放す。役割とモデルの対応は fuzukue-server が管理する版付きモデルセットに置き、中止と中断は木単位で扱う。

**API 案。** 子仕事は親と同じワークスペースで実行する。任意に予算を設定する場合は子への割り当てを親の残りの範囲とする。深さ・件数の超過は型付きエラーで返し、同時実行枠が埋まっている場合は待機理由を状態に付ける。工程 ID と仕事の系譜を記録し、祖先と同じ工程の再入を `DelegationCycle` として返す。同じ親の同じ工程を同じ入力で再送した場合は既存の子 ID を返し、入力が異なれば `RequestConflict` を返す。利用量の上限に達したら木全体を中断し、系譜・消費量・会話の再開位置・成果を保存する。補充やリセット後に認可と資源を確認し保存地点から再開し、完了済みの工程は再実行しない。

親が `await_children` を呼ぶと、再開に必要な状態を保存し、両方の枠を解放してから子の終了を待つ。必要な子が終了すると、親は枠を取り直して再開する。木に属する仕事への中止要求は根にひも付け、親から子孫へ中止を伝える。中止後に残った成果も参照できる。

スキルは工程と役割（設計・執筆・推敲など）を記述し、モデルを指定できる範囲は設定で許された集合に限る。本の例では一つのまとめ役が Sol に設計、Luna に執筆、Terra に推敲を順に委譲すれば、深さ 1 で足りる。子の成果は基準コミット付きの差分かコミットとして親に返し、順番のある工程では前の成果から作った版を次の起点にする。並列の子が同じ箇所を変更した場合は、親が差分を照合して解消する。

### 中断・再開・引き継ぎの案

- **一時停止**: 利用量上限や指示によって木全体を `Pausing` にし、安全な区切りまで進めて保存し、エージェント枠・計算枠・作業枠を返す。区切りに到達できない突然停止では回復処理に入り、未確定の操作を残す。残高切れや提供元の利用量上限では木全体を停止し、補充やリセット後に認可と資源を確認して再開する。
- **同じセッションの再開**: Codex / Claude Code 固有の resume を使い、セッション識別子・必要な保存データ・ハーネスの版を Toryo 管理領域に保持する。再開可否や保存形式はハーネスごとに検証し、復元できなければ引き継ぎ記録を提示し、利用者が移行先を選ぶ。
- **別のエージェント・モデル・マシンへの引き継ぎ**: ハーネス非依存の `Handoff` を用い、新しいセッションとして開始する。目的、完了条件、決定、進捗、残り、基準コミット、作業枠の写しの Git ref、固定した skill の版とハッシュ、未回答の質問、実行中だった命令、結果不明の外部操作、設定時の残予算を含める。マシン間は記録と作業枠の写しを Git ref 経由で渡し、送信前に対象・内容を確認して既存の許可経路を通す。秘密や非共有情報は含めず、取り込み先でも認可とハッシュを検証する。

引き継ぎ記録は終了時にエージェントに書かせるだけでなく、Toryo が指示・決定・進捗・操作の意図と結果・成果参照を逐次永続化し、必要に応じエージェントの要約を補う。突然停止後は最後に確定した記録と成果から復元し、不明な情報を不明のまま提示する。実行中の命令や結果不明の push 等は第 5 節の照合を先に行い、未実行と確認できる場合だけ権限と条件を再確認して再試行する。照合不能なら自動再試行せず保留する。

## 5. 状態遷移と回復

| 対象 | 遷移案 |
| --- | --- |
| ワークスペース | `Closed → Opening → Open → Closing → Closed`。開くときに隔離を確認し、閉じると新規受付を止め、受付済みの待機分を保留し、実行を停止する。未完の成果を退避して資源を返し、保留分は次の開操作で再評価する。登録解除は閉じてから行い、利用者のディレクトリは保持する。 |
| 仕事 | `Queued → Running → Succeeded / Failed`。子を待つ親は `WaitingForChildren` を経て再び `Queued` に入る。木の中断中は `Paused`。待機中の中止は `Cancelled`。実行中は `Cancelling` を経てプロセス群の終了を確認し、先に確定した結果があればそれを返す。強制終了の結果を確認できた停止は `Interrupted`、照合不能は `Unknown`。 |
| 仕事の木 | `Active → Pausing → Paused → Active`、中止は `Cancelling → Cancelled`。すべての仕事が確定すれば `Finished`。再開時に未確定の実行は第 5 節の照合に従う。 |
| 作業枠 | `Idle → Leased → Cleaning → Idle`。成果を保存して残留プロセスと一時データを回収してから世代を更新する。照合できない枠は `Quarantined` に置く。 |
| 取り込み項目 | `Queued → Checking → Verified → Publishing → Published`。失敗・除外は記録を残して列から外す。候補を作り直すと世代を進めて `Queued` に戻り、旧世代の検査応答を破棄する。反映先を照合できない間は `Reconciling` で対象の列を止める。 |

管理領域ごとに一つの core がロックを持つ。受理、入力版、実行主体、runner の識別子、作業枠の世代、ログ位置、成果とメッセージの受信位置を永続化する。外部に作用する処理は実行前に意図と条件を記録する。再起動時は runner と成果を照合して確定した状態を回復し、開始前と確定できる待機分だけを認可と隔離の再確認後に再開する。途中のファイル反映は記録と現物を突き合わせ、条件が確認できないものは差分を保持して利用者に返す。

push の応答が失われた場合は認証済みの経路で実際の remote ref を取得し、記録した旧先端・送信先端と照合する。送信先端との一致を確認できれば反映済みとする。旧先端のままで未反映と確定できれば、許可を再確認したうえで同じ要求の送信判断に戻せる。それ以外は列を停止したまま利用者に判断を返す。fuzukue-server が切断しても toryo は仕事を継続する。toryo の再起動時は同じ回復手順を使う。

## 6. サーバーとクライアントで共有する定義

`toryo-core` が型付き要求・応答・エラー・イベントと一つの操作実装を持つ。`toryo-server` が操作を実行し、fuzukue-server の非同期クライアントライブラリはローカル、WSL、リモートで共通の操作契約を使う。アダプターは認証結果を core の呼び出し主体に変換し、接続時にプロトコル版と能力を照合する。CLI と MCP はこの操作定義を薄く包み、同じ要求 ID、状態、エラーコードと購読カーソルを利用する。サーバーはローカル接続を既定にし、外部公開時は認証を必須とする。

Toryo が扱う Git 認証情報や API キーはホスト側で管理し、操作の結果だけを返す。公式 CLI 自身のログインは CLI が管理する。toryo は別プロセスで動き、Git 認証情報を命令とエージェントから隔離し、その隔離を強制できる環境でのみ自動 push を有効にする。モデル認証の扱いは第 4 節の選択に従う。

## 7. 最小の実装順と受け入れ条件

| 順 | 動作を確かめる単位 | 受け入れ条件 |
| --- | --- | --- |
| 1 | core の登録・開閉と単一枠の隔離実行 | 重複登録を拒否し、指定版で実行して終了理由を取得できる。登録ディレクトリ、ほかの枠、認証情報に命令から書き込めず、範囲外リンクをたどれない。閉じると子プロセスまで止まる。 |
| 2 | 複数枠・共有ビルド・成果照会と反映 | 未指定の要求は順番を守り、枠指定の競合は型付きで返る。保存済みの変更と主体が見え、直前の照合で一致した場合の自動反映と、照合時に外部保存を検出した場合の差分返却を確かめる。 |
| 3 | 永続化、別プロセスのサーバーと CLI / MCP の最小経路 | 同じ要求に同じ意味の応答が返り、切断・再送しても実行は一件である。停止点を変え、イベント再開、結果不明、成果保全を確かめる。スキルの版検証と権限の据え置きも確認する。 |
| 4 | OpenRouter・モデルセットと仕事ごとのエージェント用 MCP | 両クライアントで追加指示の到達点を確認し、fuzukue-server 停止中のメッセージを再取得できる。fuzukue-server の応対役と Toryo の作業エージェントがともに OpenRouter を利用し、長文の非コード執筆と継続・再開を評価する。チャット別セットの固定・子への継承・以後の仕事への変更適用・明記済み代替の通知を確かめる。中継断・キー欠落・未許可 provider・能力不足・残高切れや提供元の利用量上限を検出し、方向違い、他の仕事への操作、権限拡大、上限超過を拒み、命令からモデル認証にアクセスできないことを確かめる。親の待機で子が枠を確保できること、権限と仕事数の共有上限、木単位の中止と残高補充・リセット後の保存・再開も検証する。 |
| 5 | 取り込み列と許可付き push | ローカルのテスト用 remote で先行失敗時の後続再検査、先端の外部更新、許可の範囲違いと失効、応答消失後の照合を再現する。実際に採用・送信したコミットが検査したものと一致する。 |

追加の実装順案として、順 3 で skill 一覧・不足分同期・固定と隔離、突然停止からの逐次記録回復を検証する。順 4 で同一セッション再開と異なるエージェントへの引き継ぎ、上限リセット後の木全体の再開を検証する。順 5 の許可付き転送を土台に、別マシンへの Git ref 引き継ぎと応答不明の照合を検証する。順 4 の OpenRouter は必須とし、明記されていない代替への切り替えがなく、キーが命令から見えないことを確かめる。skill では不足ファイルだけが転送され、ハッシュ不一致、子への権限拡大、再開時の版欠落、想定外の読み込みを拒否できることを受け入れ条件とする。

## 8. 初期方針の決定

利用者の判断が必要な点（推奨はいずれも提案）:

1. 別マシンへの引き継ぎ送信は、推奨として通常の push と同じ対象・コミットに結び付く一回限りの許可から始める。記録に含める情報の共有範囲も送信前に確認する。
**決定（未実装）。** OpenRouter のキーは Toryo に一度登録し、fuzukue-server の応対役も中継を使う。接続先はワークスペースごとに明示許可し、下流 provider も制限できない経路は使わない。金額の費用上限は既定で設けない。

**決定（未実装）。** 会話を復元できないときは引き継ぎ記録を提示し、利用者が移行先を選ぶ。通常のモデル不在時の代替は、固定されたセットで明示された候補だけを使い通知する。

**第1段階の決定。** Linux は Bubblewrap、Windows は AppContainer と Job Object、macOS は Seatbelt で命令を実行する。Windows と macOS では利用可能な OS 境界と残る不足を開示し、同じワークスペース・実行モード・方針に対する明示承認がある場合に実行する。Linux のホストネットワーク共有にも明示承認を要する。設定、読み取りと認証情報の限界、検証状況は [API v0 契約](toryo-core-api-v0.md) と [受け入れチェック](toryo-core-v0-first-stage-acceptance.md) に記す。

**v2 のディレクトリ指定のエージェント仕事。** 利用者が直接依頼し、現在の権限が「全て許可」で、ローカルの `this_pc` 接続を使う場合に限り、fuzukue-server は `directory_job` 対応の Toryo に仕事単位の実行方針を渡せる。対象は macOS の `copy` / `macos-seatbelt` の Writable で、外部 IP 通信とループバックの両方が無効な場合に限る。統合テストを伴う `develop` は対象外。

サーバーは権限の変更履歴、却下、中止を照合し、`AutoApproved` と投入内容を同時に保存する。Toryo は所有者、依頼のパスと登録時の実体、方針全体、隔離の可用性、取消を再検査する。`submit_directory_job` は入力を固定して待機し、サーバーが権限の世代を再確認して `start_directory_job` を送ると実行できる。Toryo 再起動後も待機中の仕事にはこの再確認が必要となる。この判断は `workspace_execution.approved` を変更せず、別の仕事、通常の命令投入、push に流用できない。

**決定（未実装）。** 登録ディレクトリへの反映は、直前に照合して元が変わっていなければ自動反映する。競合と回復の扱いは「観測と反映」に記す。登録ディレクトリでの直接実行を初期対象に含めるかと、その条件は引き続き検討する。

**決定（未実装）。** モデル認証は、公式 CLI 自身のログインと API キー型の中継を第 4 節のとおり使い分ける。命令の隔離と各接続方式は実機で検証する。

**決定（未実装）。** push の検査と照合はローカルのテスト用 remote で確かめ、実運用は一回ごとの許可から始める。継続許可の範囲は既定どおりリポジトリー・remote・対象ブランチの組とする。

## 9. 並列作業のキャッシュと資源の節約案

**提案・効果未測定。** 並列編集で作業ツリーやビルド生成物を仕事ごとに複製し、ディスクとメモリを消費する問題を扱う。以下は Linux 向けの候補であり、実装済みの保証や節約量を示さない。[Toryo 構想](toryo.md) の固定数の作業枠と永続的な共有ビルド環境、および[分離設計](fuzukue-client-server-toryo.md)の写し取りと成果保全を具体化する。

### 作業枠と基準世代

- 登録ディレクトリを直接下層にせず、保存済みの未コミット変更を含む対象状態を Toryo 管理領域に固定した基準世代として用意する。既存の写し取り対象、秘密情報の除外、反映時の照合は維持する。同じ状態の枠は世代を共有し、異なる状態は別世代にする。使用中の下層は書き換えず、新しい状態には新世代を作り、参照中の世代は回収しない。
- 固定数の枠それぞれで基準を OverlayFS の下層とし、専用の上層と workdir に変更を持つ。仕事ごとにツリーを丸ごと複製せず、成果と必要な記録の保全を確認してから枠を初期化する。下層は複数マウントで共有できるが、上層と workdir は重複させない。初回書き込みではファイル単位の copy-up が起きるため、大きな変更では差分以上の容量と時間が必要になり得る。[Linux カーネルの OverlayFS 文書](https://docs.kernel.org/filesystems/overlayfs.html)
- [Linux man-pages](https://man7.org/linux/man-pages/man7/user_namespaces.7.html) によれば Linux 5.11 以降、マウント名前空間を所有する user namespace 内の `CAP_SYS_ADMIN` で OverlayFS をマウントできる。非特権ユーザーでも user namespace を作れる構成なら候補になるが、カーネル設定、配布環境の制限、下層・上層の対応や権限に依存する。起動時に能力を確認し、使えなければ理由を示して安全な代替を選ぶ。対象 WSL2 を含む実環境での可否は未確認である。
- [Docker の OverlayFS 説明](https://docs.docker.com/engine/storage/drivers/overlayfs-driver/) は、同じ下層ファイルを読む複数コンテナーが page cache を共有できると記す。別々に実体を複製したツリーは別ファイルとして通常別々にキャッシュされる。copy-up 後は上層側の別ファイルになるため、全内容の共有や削減量は保証できない。
- WSL2 の通常の配布環境の VHD は [Microsoft の説明](https://learn.microsoft.com/en-us/windows/wsl/vhd-size) では ext4 である。通常の ext4 は reflink を利用できず、reflink による安価な複製を前提にしない（[EOFS の reflink 資料](https://www.eofs.eu/wp-content/uploads/2024/03/lustre_reflink.pdf)）。[FICLONE の仕様](https://man7.org/linux/man-pages/man2/FICLONE.2const.html) も対応はファイルシステム次第としている。個別の WSL 環境・別ファイルシステムでの対応は未確認であり、使用時に確認する。

### ビルド、メモリ、ディスク

サンドボックス内では各枠のソースとビルド先を共通のパスに見せ、パス違いによるキャッシュ無効化を減らす。ただし同じパスだけで再利用の正しさは保証されない。ツールチェーン、依存関係、設定、対象プラットフォーム、入力世代を適合条件に含め、異なる入力による汚染を防ぐ。依存取得キャッシュは共有の読み取り専用とし、取得・更新は別の管理操作で行う。

仕事ごとに永続的な `target` を増やさない候補を比較する。

1. **温めた基準世代と差分:** ビルド成果の不変の基準世代を共有し、枠ごとの書き込み差分を終了時に破棄する。並列実行できる一方、copy-up と差分が増え、世代の更新・互換性管理が必要になる。
2. **直列の共有 target:** リポジトリの共有ビルド環境に要求を並べ、単一の書き込み可能な `target` を排他的に再利用する。差分の重複を抑えやすい一方、待ち時間が生じる。共有環境では対象の変更を検証用ツリーに反映して実行する。

開発用と検証用は資源と書き込み先を分離し、検証結果を開発枠の変更やキャッシュ汚染から守る。どちらの方式が適切か、再利用の正しさと効果は実測で決める。

仕事ごとに cgroup v2 の `memory.high` と `memory.max` を設定し、page cache を含むメモリを管理する。`memory.high` は回収圧力と実行抑制の閾値で厳密な上限ではなく、`memory.max` は回収できなければ cgroup 内の OOM を招き得る。共有ページの課金は単純な均等配分ではないため、仕事別とホスト全体の両方を観測する。[カーネルの cgroup v2 文書](https://docs.kernel.org/admin-guide/cgroup-v2.html) を参照。見積もりと空き資源から同時ビルド数を制限し、言語サーバーは少数を貸し出す案とする。貸し出し時は対象世代と状態を切り替え、仕事間の情報混入を防ぐ。

ディスクはワークスペース別・基準世代／差分／ビルド／依存取得キャッシュ／記録などの分類別に使用量と上限を表示する。開始前に見積もりと空き容量を確認し、足りなければ待機または理由を返す。参照されていない再生成可能なものから古い順に回収する。未 push の成果、未反映の変更、保存が確認できないデータ、使用中の世代は回収しない。保存不能や判定不能なら枠を隔離し、利用者に知らせる。

WSL2 では Linux 内での回収と Windows ホストへの返却は同一ではない。[Microsoft の設定文書](https://learn.microsoft.com/en-us/windows/wsl/wsl-config) の `autoMemoryReclaim` は `disabled`、`gradual`、`dropCache` を選べる実験的設定で、WSL2 全体に作用する。版や設定によって挙動が変わり、キャッシュ回収は再読み込みやビルド時間にも影響し得る。Toryo が自動変更せず、利用者に条件と影響を示す。

### 早期の受け入れ条件

実装順の順 1〜2 で小規模な比較を行い、同じ入力・ツールチェーン・作業内容について、作業ツリー複製と OverlayFS を比較する。並列数 2、3、4 で、基準世代の作成とウォームアップ費用、作業中および終了後のディスク増分、ホスト全体と仕事別のピークメモリ、ビルド時間と待ち時間を記録する。冷えた状態と温まった状態、copy-up が多い場合も区別し、測定環境、反復回数、失敗と回収後の状態を残す。共有 target と基準世代方式の正しさ、容量、時間を比較し、隔離と成果保全を確認した上で採否を判断する。数値目標は測定前に決めつけず、結果と採用理由を記録する。
