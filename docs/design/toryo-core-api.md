# toryo-core API 設計案

本書は [Toryo（棟梁）構想](toryo.md) と [分離設計](fuzukue-tebunko-toryo.md) を具体化する提案である。「決定」と記した入れ子の運用方針を除き、型、操作名、既定値、実装順は案である。決定を含め、実装済みの仕様を示すものではない。

## 1. 責務と境界

最初に作る `toryo-core` は、一つの Toryo ホスト上でワークスペースの登録と開閉、サンドボックス、作業枠と共有資源、仕事と成果、取り込み列、許可と Git 転送を管理する。登録ディレクトリは利用者の普段の編集場所とし、Toryo の管理領域に作業枠、ビルド環境、記録を置く。登録・実行の権限を core で検査し、どの入口からも同じ制約を適用する。

画面と編集体験は fuzukue、会話・応対役・承認の提示と記録・仮想ワークスペースは tebunko が担う。tebunko は一つの仮想ワークスペースに複数の `(ToryoHostId, WorkspaceId)` を束ねる。命令ごとに実行先を選び、チャットから仕事の実行先と結果をたどれるようにする。core の操作は一つの Toryo の一つのワークスペースを対象とし、ホストをまたぐ集約は tebunko が行う。通信の待ち受けやエージェント提供元ごとの接続アダプターは core の外に置く。core は許可・予算・記録を管理し、ホスト側アダプターが認証付き中継を提供する。既存 Secretaire の worktree・サンドボックスなどは部品ごとに再利用を検討し、公開契約は独立に定義する。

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
| `start_agent_job` | ワークスペース ID、起点の版、役割、版付き `ResolvedModelSet`、初回指示、スキル参照、木全体の予算 | セットを固定した根の `Job` と `JobTree` | `AgentUnavailable`、`ProviderDenied`、`ModelUnavailable`、`CredentialUnavailable`、`BudgetExceeded`、`WorkspaceClosed` |
| `spawn_child_job` | 親の仕事 ID、工程 ID、役割、起点の版、指示、委譲する権限と予算 | 版を固定した子の `Job` | `DelegationDenied`、`DepthLimitExceeded`、`JobCountLimitExceeded`、`BudgetExceeded`、`DelegationCycle` |
| `await_children` / `get_job_tree` / `resume_job_tree` | 親の仕事 ID と直接の子 ID 一覧／根の仕事 ID／根の仕事 ID と有効な予算 | 枠を手放した待機状態と再開条件／系譜・状態・上限と消費量／保存地点から再開した木の状態 | `NotAChild`、`CheckpointUnavailable`、`BudgetExceeded`、`RecoveryRequired` |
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
| `set_workspace_providers` / `resolve_model` | ワークスペースと許可する provider 集合／ワークスペース・役割・必要能力 | 保存した方針／`ModelChoice` と能力・予算の確認結果 | `ProviderDenied`、`ModelUnavailable`、`CapabilityUnavailable`、`BudgetExceeded` |
| `get_artifact` | ログ・差分・ビルド成果などの参照、必要に応じバイト範囲 | 内容、サイズ、整合性検証用ハッシュ、保持期限 | `ResultExpired`、`InvalidRange` |
| `post_job_message` / `read_job_messages` / `ack_job_message` | 仕事 ID とメッセージ／仕事 ID と受信位置／仕事 ID と提示済みの受信位置 | 保存したメッセージ ID／順序付きの受信分と次の位置／確認済みの位置 | `DirectionDenied`、`JobClosed`、`BudgetExceeded` |
| `request_check` | 自分の仕事 ID、固定した版、許可済みの検査定義 ID | 実行待ちの検査仕事 ID | `CheckNotAllowed`、`BudgetExceeded` |
| `get_request` / `get_status_snapshot` / `subscribe` | 要求 ID／認可済みの対象範囲／同じ範囲と最後に処理したカーソル | 受理の記録／現況と整合したカーソル／その続きのイベント列 | `RequestExpired`、`CursorExpired`、`ScopeChanged` |

**命令の実行。** `Auto` は適合する枠が空くまで受付順に待つ。指定枠はそのワークスペースに属するものに限り、使用中なら `SlotBusy` を返す。共有ビルド環境は排他で利用し、開発用と統合検査用の書き込み可能なキャッシュを分ける。すべて開いたワークスペースのサンドボックス内で実行する。起点は受付時に固定し、書き込み可能な枠には追跡ファイルと許可された保存済みの未追跡ファイルを写す。無視ファイルは個別に指定した非機密入力だけを渡す。登録ディレクトリの Git 管理領域は命令に公開せず、命令のサンドボックスには Git・モデル双方の認証情報を入れない。エージェント本体のモデル認証は第 4 節で扱う。

**観測と反映。** 利用者の保存済み変更と仕事の変更を観測し、主体が特定できない外部変更は「主体不明」とする。エディタの未保存バッファは観測範囲外である。照会は認可された範囲に限り、無視ファイルと秘密入力は既定で公開しない。登録ディレクトリへの反映は直列化し、変更対象の内容・種類・モード・有無を起点と照合する。反映直前の照合で一致すれば自動反映し、相違があれば上書きせず差分かブランチを保存して返す。複数ファイルで条件を満たせない場合は書き込み前に保留する。利用者は、確認と書き込みの間にエディタが保存するとその内容を上書きし得ることの説明を受け、このリスクを受け入れた。隙間を小さくする未検証の案として、Linux でファイルを原子的に入れ替え（例えば `renameat2` の `RENAME_EXCHANGE`）、退避された内容を照合し、違えば戻す方法があるが、競合を完全には防げない。反映前の内容を回復できるよう保存する案も検討する。利用者の Git index と現在のブランチは保持する。ブランチで返すときは Toryo の管理する ref を使う。

**取り込み列と push。** リポジトリー・対象ブランチ単位に反映を直列化する。検証する一時統合コミットには最新の対象先端と列の先行項目を含め、コミット ID と検査設定を固定してサンドボックスでテストと秘密情報検査を行う。先行項目の検査または採用を待つ間、後続の失敗判定は保留する。失敗・衝突・除外が確定した項目を列から外したら、影響を受けた後続の候補を再生成して再検査する。複数の Toryo が同じリモートブランチを扱う場合も列は独立する。non-fast-forward で拒否されたら先端を取得し直し、新しい先端から候補を作り直して再検査する。列の先頭に来た項目だけ、期待した先端から fast-forward で検査済みのコミットそのものを反映できる。先行候補が想定どおり反映された後は、それを含む同一コミットの検査結果を使える。失敗や承認拒否の候補 ref とログを保持し、修正は新しい項目として受け付ける。

リモートへの反映は core がサンドボックスの外で行い、force push は提供しない。個別許可はリポジトリー・remote・対象ブランチ・送信コミットに結び付け、一回限りとする。候補の再生成で送信コミットが変われば再承認を得る。継続許可はリポジトリー・remote・対象ブランチの組に限定する。列から自動で発行する場合も `publish_verified` と同じ経路を使い、送信直前に認可、検査結果、対象先端、許可の有効性を照合する。失効は以後の送信を防ぎ、すでに送信した更新は照会で追跡する。

**スキルの受け渡し案。** 一つの bundle は `SKILL.md` と参照ファイル・スクリプトを含むディレクトリーとする。tebunko は名前・版・bundle と各ファイルの内容ハッシュを含む一覧を送り、Toryo は不足ファイルのみ受け取る。相対パス、ファイル種別、サイズとハッシュを検証し、範囲外へのリンクやパス逸脱、版と内容の不一致を拒否してから固定する。仕事開始時に `SkillRef` を固定し、リポジトリー外の読み取り専用領域から仕事ごとに隔離した HOME などの読み込み位置へ配る。再開・引き継ぎでも同じ版を使い、欠けていれば停止して通知する。子に渡す skill は親に固定されたものの部分集合とする。個人の好みなど私的情報は worker への共有可と明示されたものだけを渡す。

ハーネスの読み込み先は [Codex の公式資料](https://developers.openai.com/blog/skills-agents-sdk) がリポジトリーの `.agents/skills/` を示し、[Codex の公式ソース](https://github.com/openai/codex/blob/main/codex-rs/ext/skills/src/host_roots.rs) では利用者 HOME の `.agents/skills/` と旧 `CODEX_HOME/skills` を扱う。[Claude Code の公式資料](https://code.claude.com/docs/en/skills) は HOME の `.claude/skills/`、プロジェクト内、および `--add-dir` で指定したディレクトリー内の `.claude/skills/` を挙げる。初期案は隔離 HOME の各読み込み位置に読み取り専用でマウントする。プロジェクト・親ディレクトリー・管理者設定・組み込み skill など他の探索先から想定外の skill が入らないことをハーネスの版ごとに検証し、制御できなければ開始を拒む。スクリプトは命令と同じサンドボックスで実行し、skill 自体は実行、ファイル、ネットワーク、認証情報の権限を増やさない。

**再送と再接続。** 更新操作は主体と `RequestId` の組で記録し、同じ ID・同じ入力には同じ受理結果と識別子を返す。入力が異なる場合は `RequestConflict` とする。期限を過ぎた ID は再利用せず `RequestExpired` を返す。状態更新と再開可能なイベントを対応付けて永続化する。再接続時は再認証し、応答を失った要求は同じ ID で照会または再送する。購読は最後に処理したカーソルの次から再開し、重複はカーソルで除く。カーソル期限切れや範囲変更時は、現在の認可範囲でスナップショットと同時点のカーソルを取り直す。実行中・成果確定・失敗のほか、作業枠、取り込み、許可の更新も通知する。

## 4. tebunko と作業エージェントの連携案

Toryo 内の Codex / Claude Code に、仕事ごとの資格で Toryo の MCP を接続する。tebunko からエージェントには初回指示・追加指示・質問への回答・中止を届ける。初回指示は `start_agent_job` に含め、中止は `cancel_job` で実行状態にも反映する。エージェントから tebunko には進捗・質問・依頼・結果を送る。MCP は認証済みの主体から方向を決め、Toryo は利用者が許したワークスペースと操作の範囲を検査する。エージェントからの依頼はデータとして保存し、依頼を受けた側で新たな実行や認可が必要なら別個に判断する。

エージェント用 MCP では自分の仕事への送信と受信、認可された範囲のファイルと重なりの参照、許可済み検査の実行待ちへの登録と結果照会、自分の成果の取り込み列への投入を許す。push と許可管理の操作は資格の対象外とする。委譲を許可されたエージェントは、自分の仕事を親とする `spawn_child_job` も呼べる。方向別のメッセージ上限を設け、仕事の終端でその資格を失効させる。

Toryo は送信の受理と同時にメッセージを永続化し、tebunko が不在でも保持する。再接続時は受信位置から読み直せる。MCP からはエージェントが読みに行くため、保存・提示済み・応答済みは区別する。実行中の追加指示をいつ提示できるかは、Codex / Claude Code ごとの接続方式で検証する。hooks、app-server、セッション再開を候補とし、実行中に届けられるまでの時間と、中止時の挙動を確認する。

**モデル認証の決定（未実装）。** Codex / Claude Code がモデルを呼び出すための認証と命令の隔離を両立させるため、認証付き中継 A を先に検証し、使えなければ二段隔離 B の検証へ進む。方式の採用は両クライアントの認証と命令隔離を確認した後に判断する。

- **A. Toryo 側の認証付き中継。** エージェントは中継にモデル呼び出しを依頼し、Toryo が認証を付ける。Git とモデルの認証情報を命令の隔離領域の外に置ける構成を第一候補とする。サブスクリプション型ログインで両クライアントがこの経路を使えるか、供給元が認める方式かは要検証。
- **B. エージェント本体と命令の二段隔離。** エージェント本体にだけモデル認証を渡す。エージェントが起動する命令は内側のサンドボックスを必ず通し、環境変数・ファイル・プロセス・接続を通じた認証情報へのアクセスを遮断する。Git 認証は外側のエージェントにも渡さない。中継が使えない場合に検証し、両クライアントで命令経路を強制できることを確認してから採用を判断する。

### OpenRouter とモデル選択の案

**必須要件。** tebunko の応対役と Toryo の作業エージェントの両方が OpenRouter を使える構成を最初の実装に含める。小説など長い文章の非コード作業も対象とする。API キー型の OpenRouter は認証付き中継 A の対象とし、中継へのアクセスを呼び出し主体・送信先・予算に縛る。ワークスペースごとに内容を送ってよい provider を許可し、OpenRouter の下流の提供先やルーティングも許可範囲に含める。自動ルーティングやフォールバックで未許可先へ送らない。木全体と仕事ごとに通貨・金額の上限を置き、要求前の予約と確定使用量の照合を行う。応対役にもチャット単位の上限を適用する。料金や使用量が確定できない場合は安全側に保留し、並行要求や実際の課金との差を検証する。

**モデルセットの案。** tebunko がチャットごとにセットを定義・選択・管理する。セットは応対、設計、執筆、推敲などの役割を provider・モデル・設定・必要能力と明示した代替候補の組へ対応付ける。tebunko は仕事投入時に解決済みの版付き `ResolvedModelSet` を渡し、Toryo はセットを固定して provider の許可、モデル能力、予算、キーの有無を検査する。子仕事は同じセットの版を引き継ぎ、権限と予算の親の範囲内で役割を選ぶ。セット変更は以後の仕事に適用し、実行中の切り替えは明示的な引き継ぎとして扱う。モデルが使えないとき、許可・能力・予算を満たす明記済み代替だけを選び、変更を通知する。代替がなければ通知して保留する。応対役にも同じ代替と通知の規則を適用する。

**キーの置き場所の判断案。** 推奨は OpenRouter キーを Toryo に一度だけ登録し、tebunko の応対役も認証付き中継を使う構成である。内蔵起動では tebunko 内の core が保持し、同一プロセスのメモリは分離されない。単独起動なら tebunko はキー自体ではなく認可された中継を使う。中継不能時は応対のモデル呼び出しも保留し、障害を知らせ、既存の会話表示などローカル操作を残す。別案は tebunko が応対用キーを別に持ち直接接続する方法で、Toryo が停止しても応対を続けられるが、キー管理・送信先許可・金額上限を両側で整合させる必要がある。どちらもキーを作業エージェントや命令へ渡さない。

公式資料の調査（2026-12-04）では、[OpenRouter の Codex CLI 案内](https://openrouter.ai/blog/tutorials/codex-cli-openrouter/) はカスタム provider と Responses API による接続を示す。[OpenRouter の Claude Code 案内](https://openrouter.ai/docs/cookbook/coding-agents/claude-code-integration) は Anthropic Messages 互換 endpoint を示す一方、Anthropic 自社 provider 以外での動作は保証しないと明記する。両者とも設定例は直接接続であり、Toryo 中継、任意モデルのツール呼び出し、セッション再開、予算強制は未検証である。まず両ハーネスと対象モデルの組で実験する。推奨は初期段階では既存ハーネスを先に評価し、自前の最小ループを最初から必須にしないことだが、長文執筆で分量・継続性・文体・分割と再開・ツール呼び出し・費用を実測し、必要な体験を満たせない場合は初期提供に間に合うよう最小ループを作る。現時点で既存ハーネスが小説執筆に十分かは未検証である。

既存 `crates/secretaire` に OpenRouter の記述は見つからなかった。`src/isolated_model.rs` は OpenAI Responses と Anthropic Messages のルートを持つが、固定 endpoint へのツールなし一回限りの要求であり、汎用 provider 切替やエージェントループではない。入力整形・使用量記録などの部品は流用を検討できるが、認証中継、能力検査、予算・送信先の強制は別途必要である。

### 入れ子の仕事

**決定（未実装）。** Toryo 内のエージェントから Toryo のエージェントを子仕事として起動できる。既定は深さ 2（根 → 子 → 孫）、木全体で 16 件（根を含む）、同時に動くエージェントは木全体で 4 件とする。必要に応じて Toryo の設定で引き上げ、ホスト側の上限に従う。深さに加え、木全体の合計予算、仕事数、同時実行数を制限する。子に渡す権限は親の許可範囲の一部とし、予算は親の残りから割り当てる。親は子を待つ間、エージェント枠と計算枠を手放す。役割とモデルの対応は tebunko が管理する版付きモデルセットに置き、中止と中断は木単位で扱う。

**API 案。** 子仕事は親と同じワークスペースで実行する。子に予算を確保すると親と兄弟が使える残量が減り、未使用分は終了時に戻す。深さ・件数・予算の超過は型付きエラーで返し、同時実行枠が埋まっている場合は待機理由を状態に付ける。工程 ID と仕事の系譜を記録し、祖先と同じ工程の再入を `DelegationCycle` として返す。同じ親の同じ工程を同じ入力で再送した場合は既存の子 ID を返し、入力が異なれば `RequestConflict` を返す。利用量の上限に達したら木全体を中断し、系譜・消費量・会話の再開位置・成果を保存する。認可と予算の確認後に保存地点から再開し、完了済みの工程は再実行しない。

親が `await_children` を呼ぶと、再開に必要な状態を保存し、両方の枠を解放してから子の終了を待つ。必要な子が終了すると、親は枠を取り直して再開する。木に属する仕事への中止要求は根にひも付け、親から子孫へ中止を伝える。中止後に残った成果も参照できる。

スキルは工程と役割（設計・執筆・推敲など）を記述し、モデルを指定できる範囲は設定で許された集合に限る。本の例では一つのまとめ役が Sol に設計、Luna に執筆、Terra に推敲を順に委譲すれば、深さ 1 で足りる。子の成果は基準コミット付きの差分かコミットとして親に返し、順番のある工程では前の成果から作った版を次の起点にする。並列の子が同じ箇所を変更した場合は、親が差分を照合して解消する。

### 中断・再開・引き継ぎの案

- **一時停止**: 利用量上限や指示によって木全体を `Pausing` にし、安全な区切りまで進めて保存し、エージェント枠・計算枠・作業枠を返す。区切りに到達できない突然停止では回復処理に入り、未確定の操作を残す。利用量上限は木全体を停止し、リセット後に認可・残予算・資源を確認して再開する。
- **同じセッションの再開**: Codex / Claude Code 固有の resume を使い、セッション識別子・必要な保存データ・ハーネスの版を Toryo 管理領域に保持する。再開可否や保存形式はハーネスごとに検証し、使えなければ引き継ぎに切り替える判断を通知する。
- **別のエージェント・モデル・マシンへの引き継ぎ**: ハーネス非依存の `Handoff` を用い、新しいセッションとして開始する。目的、完了条件、決定、進捗、残り、基準コミット、作業枠の写しの Git ref、固定した skill の版とハッシュ、未回答の質問、実行中だった命令、結果不明の外部操作、残予算を含める。マシン間は記録と作業枠の写しを Git ref 経由で渡し、送信前に対象・内容を確認して既存の許可経路を通す。秘密や非共有情報は含めず、取り込み先でも認可とハッシュを検証する。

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

push の応答が失われた場合は認証済みの経路で実際の remote ref を取得し、記録した旧先端・送信先端と照合する。送信先端との一致を確認できれば反映済みとする。旧先端のままで未反映と確定できれば、許可を再確認したうえで同じ要求の送信判断に戻せる。それ以外は列を停止したまま利用者に判断を返す。単独起動では tebunko が切断しても仕事は継続する。内蔵起動では tebunko の終了に合わせて仕事を止め、次回起動時に同じ回復手順を使う。

## 6. プロセス内と通信で共有する定義

`toryo-core` が型付き要求・応答・エラー・イベントと一つの操作実装を持つ。tebunko の内蔵起動は同じ実装をプロセス内で呼べるほか、単独起動の `toryo-server` と共通の通信アダプターを公開できる。アダプターは認証結果を core の呼び出し主体に変換し、接続時にプロトコル版と能力を照合する。CLI と MCP はこの操作定義を薄く包み、同じ要求 ID、状態、エラーコードと購読カーソルを利用する。内蔵サーバーはローカル接続を既定にし、外部公開時は認証を必須とする。

認証情報は Toryo ホストが管理し、操作の結果だけを返す。内蔵起動では認証情報の分離は API 上の約束であり、tebunko と同一プロセスのメモリは共有される。プロセス境界での分離が必要な運用では単独起動を使う。両方式とも Git 認証情報を命令とエージェントから隔離し、その隔離を強制できる環境でのみ自動 push を有効にする。モデル認証の扱いは第 4 節の選択に従う。

## 7. 最小の実装順と受け入れ条件

| 順 | 動作を確かめる単位 | 受け入れ条件 |
| --- | --- | --- |
| 1 | core の登録・開閉と単一枠の隔離実行 | 重複登録を拒否し、指定版で実行して終了理由を取得できる。登録ディレクトリ、ほかの枠、認証情報に命令から書き込めず、範囲外リンクをたどれない。閉じると子プロセスまで止まる。 |
| 2 | 複数枠・共有ビルド・成果照会と反映 | 未指定の要求は順番を守り、枠指定の競合は型付きで返る。保存済みの変更と主体が見え、直前の照合で一致した場合の自動反映と、照合時に外部保存を検出した場合の差分返却を確かめる。 |
| 3 | 永続化、単独・内蔵と CLI / MCP の最小経路 | 同じ要求に同じ意味の応答が返り、切断・再送しても実行は一件である。停止点を変え、イベント再開、結果不明、成果保全を確かめる。スキルの版検証と権限の据え置きも確認する。 |
| 4 | OpenRouter・モデルセットと仕事ごとのエージェント用 MCP | 両クライアントで追加指示の到達点を確認し、tebunko 停止中のメッセージを再取得できる。tebunko の応対役と Toryo の作業エージェントがともに OpenRouter を利用し、長文の非コード執筆と継続・再開を評価する。チャット別セットの固定・子への継承・以後の仕事への変更適用・明記済み代替の通知を確かめる。中継断・キー欠落・未許可 provider・能力不足・金額上限を検出し、方向違い、他の仕事への操作、権限拡大、上限超過を拒み、命令からモデル認証にアクセスできないことを確かめる。親の待機で子が枠を確保できること、予算・権限の共有上限、木単位の中止と保存・再開も検証する。 |
| 5 | 取り込み列と許可付き push | ローカルのテスト用 remote で先行失敗時の後続再検査、先端の外部更新、許可の範囲違いと失効、応答消失後の照合を再現する。実際に採用・送信したコミットが検査したものと一致する。 |

追加の実装順案として、順 3 で skill 一覧・不足分同期・固定と隔離、突然停止からの逐次記録回復を検証する。順 4 で同一セッション再開と異なるエージェントへの引き継ぎ、上限リセット後の木全体の再開を検証する。順 5 の許可付き転送を土台に、別マシンへの Git ref 引き継ぎと応答不明の照合を検証する。順 4 の OpenRouter は必須とし、明記されていない代替への切り替えがなく、キーが命令から見えないことを確かめる。skill では不足ファイルだけが転送され、ハッシュ不一致、子への権限拡大、再開時の版欠落、想定外の読み込みを拒否できることを受け入れ条件とする。

## 8. 初期方針の決定

利用者の判断が必要な点（推奨はいずれも提案）:

1. 別マシンへの引き継ぎ送信は、推奨として通常の push と同じ対象・コミットに結び付く一回限りの許可から始める。記録に含める情報の共有範囲も送信前に確認する。
2. OpenRouter のキーは、推奨として Toryo に一度登録して tebunko の応対役も中継を使う。Toryo 停止中も応対が必要なら、tebunko が別キーを持つ案を選ぶ。送信先はワークスペースごとに明示許可し、下流 provider も制限できない経路は使わない。金額上限の通貨と初期値は利用開始前に設定する。
3. 突然停止後の同一セッション復元ができない場合は、推奨として引き継ぎ記録を提示して移行先を選ぶ。通常のモデル不在時の代替は、固定されたセットで明示された候補だけを使い通知する。

**決定（未実装）。** 最初の対象は Linux ホストとし、名前空間による隔離を用いる。作業枠・プロセス群・認証情報へのアクセス・ネットワークの隔離を受け入れ試験で確認し、Windows と WSL の対象化は後で判断する。

**決定（未実装）。** 登録ディレクトリへの反映は、直前に照合して元が変わっていなければ自動反映する。競合と回復の扱いは「観測と反映」に記す。登録ディレクトリでの直接実行を初期対象に含めるかと、その条件は引き続き検討する。

**決定（未実装）。** モデル認証は認証付き中継 A を先に検証し、使えなければ二段隔離 B を検証する。採用は確認後に判断する。

**決定（未実装）。** push の検査と照合はローカルのテスト用 remote で確かめ、実運用は一回ごとの許可から始める。継続許可の範囲は既定どおりリポジトリー・remote・対象ブランチの組とする。
