# toryo と受付のエージェント実行系・モデル提供元

調査日: 2026-12-05。対象は local main `bf6d5d585da5e83a250b87e8f669e72fa41031cd` と、別作業中の `/home/momota1029/fuzukue-front-desk-resident`。後者の HEAD は `1a51f77ebcaddf80e712883507cf3b15774bc441` で、受付ファイルは未追跡の作業中ファイルである。後者の行番号は調査時の作業ツリーのものであり、main の行番号ではない。実装案であり、設定名や互換性を既存機能とみなさない。インストール済み `codex-cli 0.173.0`、`claude 2.1.335` の version/help と Codex の生成 schema を確認した。Claude/OpenRouter の実モデル呼び出し、資格情報・利用者設定の内容の読み取り、インストールは行っていない。

## 結論

実行系（Codex / Claude Code）、推論提供元（OpenAI / Anthropic / OpenRouter）、モデル ID を別々に記録する。全直積が動くとは限らず、組ごとの能力と検証状態を持つ。まず既存 Codex の振る舞いを維持して toryo と受付それぞれに実行系アダプター境界を設ける。次に Claude Code の CLI `stream-json` を限定的に試し、承認・中断・途中入力・MCP とセッション復元が満たせなければ根拠を記録し、公式 Agent SDK を推奨する。OpenRouter は先に Codex Responses provider を実験し、Claude Code 経由は Anthropic first-party provider に限定した実験経路とする。直接 API は独自エージェントループを新設する必要があるため後回しにする。

**決定: API 鍵はランタイムプロセスに環境変数としてのみ渡す。** ランタイムが起動するツールにも継承され得ることを利用者は受け入れる。鍵の隔離を理由に組み合わせを無効化せず、新たな隔離機構、鍵保管庫、プロキシは導入しない。鍵を TOML 値、CLI 引数、DB、イベント、ログ、作業ツリーに保存しない。

**利用原則:** 各モデルとツールは、それぞれの文書化されたインターフェース、permission mode、認証方式に従って使用し、toryo 独自の追加ルールを設けない。Claude Code は変更しない CLI と利用者自身のサインイン、または提供元の条件に従う API 鍵を使う。プランのログインを仲介せず、資格情報をコピーしない。モデルや provider の制約は回避せず能力表に示す。

## 現状と境界

- toryo の `AgentAdapter` には Claude 列挙値があるが、要求は実行系と model を別に持ち、Codex 固有の approval、plan、fast も混在する（`crates/toryo-core/src/agent.rs:18`, `:24`）。実行時は Codex 以外を拒否する（同 `:560`）。既存の一時 MCP 接続は bearer を保存せず Debug を伏せる契約（同 `:75`）。イベントは入力配送・質問・完了に加え native の method/details を持つ（同 `:189`）。
- Codex は catalog と指定モデルの一致を検査し、thread の start/resume、MCP 状態、turn と完了を扱う（`crates/toryo-core/src/agent/codex.rs:369`, `:438`, `:469`, `:575`, `:707`）。停止は `turn/interrupt`（`crates/toryo-core/src/agent/codex/transport.rs:221`）。既存の再開失敗時の経路もある（`crates/toryo-core/src/agent/codex.rs:197`, `:240`）。MCP 設定を起動・thread 設定で組み立てる（`crates/toryo-core/src/agent/codex/transport.rs:41`, `crates/toryo-core/src/agent/codex.rs:402`）。
- resident 受付案では `Desk` が `CodexDesk` を直接所有し、保存した provider を照合して conversation を開き、ID を保存し、非 resume 時は履歴を渡す（resident `crates/fuzukue-server/src/desk.rs:12`, `:34`, `:60`）。接続は保存済み model/provider を参照し、start/resume と interrupt を実装する（resident `crates/fuzukue-server/src/desk/codex.rs:150`, `:195`, `:244`, `:319`）。このブランチの現在のコードは変動し得る。
- toryo は MCP からも fuzukue-server からも使われる。両入口で同一の job ID、入力・承認・停止・イベントカーソルの意味を保持し、実行系固有の JSON を入口ごとに分岐させない。受付はジョブと別の会話寿命を持ち、共有するのはアダプターの型・イベント変換・起動部であり、ストアとスケジューラはそれぞれの所有とする。

### 提案する契約

`open(start | resume, runtime, provider, model, cwd, policy, context)`、`start_turn(input)`、`send_during_turn(input)`、`interrupt(turn)`、`respond_approval(id, decision)`、`close`、`list_models(provider)` とイベント購読を持つ。能力表には streaming、実行中入力の即時反映か次境界キューか、割り込み、承認、resume、usage、画像、モデル一覧を明記する。未対応は明示エラーとし、送信成功と実際の配送を区別する。ランタイム固有 policy は型付きで保持し、共通名への変換で強い保護を偽装しない。

ローカル API の `common_events` は既存 cursor と元イベントを保ち、対応する text delta、tool 開始/結果、完了を共通形式に変換する。Claude の stream decoder にも共通形式への変換があるが、Claude ジョブへの接続は未実装である。共通イベントは会話・ターン ID と順序、text delta、tool 開始/結果、承認、usage（入力・出力・cache・費用は存在する場合のみ）、完了/失敗/中断を表す。未知の native event はサイズ制限・秘密の除去後に名前空間付きで残す。delta と最終テキストの重複、途中切断、重複イベント、遅れて届く終了通知、同一 ID の再送を扱う。受付も同じ変換を UI に流し、会話ごとに直列化する。MCP と fuzukue-server の両経路からの重複操作は永続 input ID と配送状態で判定する。保存前のクラッシュで exactly-once は保証できない。

モデル一覧はランタイム・提供元ごとに取得元、取得時刻、能力、認証・利用権の未確認を付ける。手動 ID とキャッシュを許し、一覧にあることを実行可能性の証明にしない。Codex の `model/list` は provider 次第で同梱 catalog を返し得る（[OpenAI app-server の説明](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server)）。Claude の CLI に安定した汎用モデル一覧 API があるかは未検証。OpenRouter の catalog と runtime の対応範囲を混同しない。

## Claude Code

### 統合方式とプロセス

2026-12-05 の WSL 実測では、使い捨て repository と Haiku に対して計 5 回呼び出した。stream-json の単純な応答と usage、空の strict MCP 構成を確認し、実装中の transport から stream-json 入力と出力を確認した。さらに 1 回 CLI を起動し、合成 bearer を環境変数から展開した job MCP に接続できたことを初期化時に確認して停止した（この起動で推論要求が送られたかは未確認）。別の明示 session ID で開始した会話をその ID で resume して合成語を取得した。別の使い捨て repository からも同じ ID で resume し、同じ合成語を取得できた。これは承認往復、実行中入力、停止、skills、ジョブ MCP の tool 呼び出し、Windows の検証ではない。CLI は非対話の承認を `--permission-prompt-tool` の MCP ツールに委ねる方式を文書化しており、SDK は `canUseTool` を提供する。CLI reference は prompt tool の返答形式を示すが、調査時点で要求側の入力 schema は見つけられなかった。[過去の文書化要求 #24595](https://github.com/anthropics/claude-code/issues/24595) も入力 schema の不足を指摘し、not planned で閉じられている。現在の文書を根拠に非公開 schema を推測せず、これらの往復を実装・検証できるまで承認対応済みとは扱わない。さらに [CLI reference](https://code.claude.com/docs/en/cli-reference) は、利用者操作を必須とする MCP tool の許可を `--permission-prompt-tool` が承認できないと明記する。この場合は [Agent SDK の `canUseTool`](https://code.claude.com/docs/en/agent-sdk/user-input) を推奨し、SDK を自動インストールしない。

CLI は `claude -p --input-format stream-json --output-format stream-json --verbose` を候補とし、部分出力、初期化イベントの session ID、result の usage、終了状態を読み取る。CLI の `--resume <session>` は明示 ID で使い、`--continue` の「最近のもの」に依存しない（[CLI reference](https://code.claude.com/docs/en/cli-reference)、[非対話モード](https://code.claude.com/docs/en/headless)）。stdin を開いたままの複数入力、実行中の介入の適用時点、承認往復、JSON framing と graceful interrupt は実機未検証。非公開 control protocol に固定依存せず、保証できなければ入力を次 turn にキューするか SDK に切り替える。

Agent SDK は公式の TypeScript/Python API にセッション、streaming input、interrupt、承認、MCP があり、Claude Code を使う（[Agent SDK](https://code.claude.com/docs/en/agent-sdk/overview)、[ホスティング](https://platform.claude.com/cookbook/claude-agent-sdk-07-hosting-the-agent)）。Rust 本体からはバージョン固定した小さなサイドカーと明示プロトコルが必要で、言語ランタイム、配布、アップデート、障害監視、Windows の負担が増える。SDK の安定 API を優先する根拠にはなるが、CLI と同等の実測は別途必要である。

toryo は同時ジョブごとに process tree を所有し、終了と孤児回収を待つ。受付の Codex は複数 thread を resident server に載せられるが、Claude を同じ多重化モデルと仮定しない。まず有効な受付会話ごとに 1 process、アイドル時は安全に閉じて後で ID と同じ保存領域から resume する。プロセス数・RSS・起動遅延・同時数上限・再開時間を実測し、長期 resident と都度再開を比較する。session ID だけでは復元できず、CLI/SDK の transcript と作業ディレクトリ、バージョン、アクセス権の保持が必要。会話履歴、Claude の自動 memory、プロジェクト指示、skills は別物であり、読み込み範囲と保持期限を明示する。

### 権限、MCP、skills

Claude の permission mode と Codex sandbox/approval は同等ではない。Claude の sandbox は Bash 用で、ファイルツール・MCP・hooks は外側で動く。**決定: native Windows の Claude Code は Claude 自身の permission 設定で使用でき、WSL2 を必須としない。** Windows ではコマンド sandbox がないことを能力表と API に明示する。Linux の実効保護も能力として正確に示し、承認を自動許可に置き換えない（[sandbox 公式](https://code.claude.com/docs/en/sandboxing)、[permission modes](https://code.claude.com/docs/en/permission-modes)）。

ジョブごとにホストが発行する限定 MCP を渡す。CLI の `--strict-mcp-config --mcp-config <JSON>` は通常の user/project/plugin MCP を除外する公式手段で、ユーザー設定を編集しない。managed MCP には提供元の優先規則があり、実効構成と能力をその規則に従って扱う（[CLI reference](https://code.claude.com/docs/en/cli-reference)、[MCP](https://code.claude.com/docs/en/mcp)）。接続情報を引数やジョブ可視ファイルに秘密のまま渡せるかは未検証。できなければ既存の安全な接続経路を使えるまで提供しない。MCP 自体の tool allowlist と承認はサーバー側でも強制する。

skills はホストが選んだ本文・参照ファイルを明示的に提供し、runtime が理解する形式と探索パスに変換する。Codex の指示と Claude の skill 自動探索は同一視せず、ユーザー/プロジェクトの既存 skills・hooks・memory の混入と、必要な標準機能を止めない設定を検証する（[Claude skills](https://code.claude.com/docs/en/skills)、[SDK skills](https://code.claude.com/docs/en/agent-sdk/skills)）。読み込み専用配置はジョブ可視でよいが秘密は置かない。設定ソース抑止や bare mode は実効範囲を試験し、厳密 MCP と同一視しない。

## OpenRouter の三経路

1. **Codex provider**: OpenRouter の `https://openrouter.ai/api/v1` と `wire_api = "responses"` を使う。インストール済み 0.173.0 の生成 `v2/ThreadStartParams.json` には `model` と `modelProvider` がそれぞれ nullable string として存在する。これは thread 単位の指定を受け付ける schema の証拠であり、同一 resident process で複数 provider の認証・catalog・実行が正しく分離される証拠ではない。resume 時の provider と model の維持も実測する。CLI `-c` はプロセス単位の設定 override を提供するため、provider 定義を起動引数で渡しユーザー設定を変更せずに済む可能性がある。鍵は引数にしない。複数 provider の秘密や catalog が混ざる場合、受付は provider/credential 単位に app-server を分ける。OpenRouter の案内では `env_key` と command auth で catalog 更新が異なり得る（[Codex integration](https://openrouter.ai/blog/tutorials/codex-cli-openrouter/)、[Responses endpoint](https://openrouter.ai/docs/api/api-reference/responses/create-responses)）。0.173.0 の実動作・プロセス override と command auth の併用は未検証。
2. **Claude Code base URL**: 子プロセスだけに `ANTHROPIC_BASE_URL=https://openrouter.ai/api`、`ANTHROPIC_AUTH_TOKEN`、空の `ANTHROPIC_API_KEY` と明示モデルを設定する。OpenRouter は Anthropic Messages 互換を提供するが、Claude Code は Anthropic first-party provider のみ動作保証、他モデルは非保証とする（[公式統合案内](https://openrouter.ai/docs/guides/coding-agents/claude-code-integration)）。同案内は既存 Claude login との競合と logout を記す。ユーザーのログイン状態を勝手に消さず、分離した設定領域が実際に認証競合を避け、resume と必要な skills を保つか検証する。未確認なら明示的に利用不可。
3. **直接 API**: Responses または Chat Completions を HTTP で呼べるが、それは Codex/Claude Code の実行系ではない。tool loop、履歴、コンテキスト圧縮、MCP、ファイル・シェル実行、承認、sandbox、resume、再試行を自前実装する第三の runtime になる。先行実装しない。

いずれも「API 互換」だけではツール呼び出しの意味互換を保証しない。Codex の custom/function tool、patch、並列呼び出し、stream の分割、tool result、reasoning とコンテキスト長をモデル・上流 provider 別に検証する。Claude 経由は tool use と thinking、subagent 用モデル、キャッシュ・beta headers を検証する。直接 API は引数 schema 検証、重複・部分 JSON、並列実行、失敗の再送、権限境界を自前で担う。OpenRouter の server-side tools とローカル実行 tool を混同しない（[server tools](https://openrouter.ai/docs/guides/features/server-tools/overview)）。失敗時に他モデルへ黙って切り替えず、実際の上流・使用量と変更を表示する。

## 鍵と設定

例は提案であり既存構文ではない。サーバー起動環境の変数名を参照し、値は TOML、CLI 引数、DB、イベント、ログ、作業ツリー、一時ファイルに入れない。所有者が OS の既存手段でサーバープロセスに供給し、fuzukue-server/toryo が選択した runtime の spawn 時のみ値を環境に渡す。他 runtime には渡さず、ログ・エラー・デバッグ出力を redact する。サーバー自身と runtime が値を保持することは避けられない。ランタイム配下のシェル、MCP、hooks、subagent は環境変数を継承し得る。この点は利用者の決定として受け入れ、鍵の隔離を提供条件としない。新たな隔離機構、鍵保管庫や認証プロキシは導入しない。

```toml
# server 側設定の案。値ではなく環境変数名を指定
[providers.openai]
kind = "openai"
credential_env = "OPENAI_API_KEY"

[providers.anthropic]
kind = "anthropic"
credential_env = "ANTHROPIC_API_KEY"

[providers.openrouter]
kind = "openrouter"
credential_env = "OPENROUTER_API_KEY"

[models.desk]
runtime = "codex"
provider = "openai"
model = "configured-openai-model"

[toryo.models.review]
runtime = "claude_code"
provider = "anthropic"
model = "configured-anthropic-model"

[toryo.models.router_experiment]
runtime = "codex"
provider = "openrouter"
model = "vendor/model-id"
```

toryo-server の単独起動では `--models-file <path>` に渡す TOML の `[models.<name>]` から名前付き選択肢を読み、CLI/ローカル API の `submit_named` で選ぶ。これはサーバー起動時に読み込まれ、実際に解決された選択肢がジョブに保存される。ローカル API の `selection` でその選択肢を取得できる。鍵の値は書かない。受付側との設定共有は別作業とする。名前付き選択肢は受付とジョブで共有可能、デフォルトは別に設定する。ジョブ作成時に解決した runtime/provider/model と native policy を固定・永続化し、既存の model だけの要求は従来 Codex/OpenAI に移行する。変更は既存会話を勝手に別 provider に移さず、新規会話または明示的な引継ぎにする。入力の上書き優先順位、許可組、認証未設定や未知モデルのエラーを仕様化する。

## 中断と復旧

停止要求・runtime の確認・終了確認・永続化を区別し、確認不能なら成功としない。Codex は interrupt 後の完了と process tree 終了を待ち、保存 thread ID と同じ provider/model/設定で resume する。toryo の既存 resume 失敗時の新規会話への fallback は回復方法と履歴欠落をイベントに明示し、自動で前の副作用を再実行しない。

Claude は session ID と transcript が保全されている場合のみ `--resume`。SIGTERM は進行中 turn に result を記録しないため、可能なら SIGINT または SDK `interrupt()` を先に使い、タイムアウト後に停止する（[headless](https://code.claude.com/docs/en/headless)）。Windows の信号・プロセスツリー処理は未検証。クラッシュ中の tool 実行や MCP の外部副作用は結果不明として表示し、利用者が状態を見て再開する。session 消失・破損・別 runtime/provider への変更は新規会話に履歴を渡す明示的な引継ぎとし、完全な resume と呼ばない。受付とジョブの復旧はいずれも実行前後の配送状態、重複抑止、保留承認の失効を永続化して検証する。

## 利用条件

Anthropic の [法務・利用条件](https://code.claude.com/docs/en/legal-and-compliance) は製品・サービスへの組込みに条件を設け、第三者開発者が Claude.ai ログインやプラン資格情報を自社アプリで仲介することを制限する一方、改変のない Claude Code に利用者が自分でログインする場合を区別する。Agent SDK の案内は第三者製品に API key を使うよう求める。OpenRouter 経由の本製品の配布形態・資格情報が具体的に許容されるかは未確認であり、利用条件と契約を実装・配布前に確認する。OpenRouter 側の routing、データ保持、課金、各上流の条件は組ごとに異なるため、ユーザーが選択できるようにする。

## Claude Code のジョブ実行

`claude_code` と `anthropic` の組を指定すると、Toryo は固定した入力から作業コピーを用意し、Claude Code CLI を起動する。CLI は自身のログインまたは環境変数の API キーを使う。進行中に受け付けた指示は、完了時に同じセッション ID を `--resume` に渡して次のターンへ配送する。テキスト、ツール、使用量と終了を共通イベントで取得できる。中断後は同じ runtime・provider・model の保存済みセッションを指定し、CLI がモデルを呼ぶ前にセッション不在を返した場合は、保持した作業コピーとログの案内を付けて新規セッションを開始する。

| Toryo のアクセス | Claude Code CLI |
| --- | --- |
| 読み取り | `--permission-mode plan` |
| 編集 | `--permission-mode acceptEdits` |
| ネットワークを許可しないジョブ | 上のモードに加え `--restricted` で組み込みのシェルや WebFetch を無効化 |

Toryo のコマンド用 sandbox と Claude の権限は別に適用される。`command_sandbox` はネイティブ Windows で `false` を返し、ジョブ自体は Job Object で起動・停止できる。Windows の CLI には、このアダプターが Unix で使う SIGINT 相当の停止経路がないため、`interrupt` は unavailable とし、キャンセル時は Job Object を終了する。

ジョブ MCP は `--strict-mcp-config` を用い、接続情報を CLI の環境変数で一時的に渡す。開発ジョブでは `mcp__toryo__run_tests` が所有者指定のコマンドを Toryo の共有ビルド環境で実行する。固定したスキル本文はターンの入力に含める。成功した編集ジョブは Codex と同じ結果コミット・統合キューを使う。

CLI は `--permission-prompts none` で起動し、承認や回答を必要とする操作は CLI が拒否する。`approvals` は unavailable で、途中入力は `input_queued` で示す。対話承認、構造化された質問と回答、進行中の入力制御が必要な場合は、公開 API の `canUseTool`、ストリーミング入力、`interrupt()` を備えた [Claude Agent SDK](https://code.claude.com/docs/en/agent-sdk/overview) を推奨する。

## 実装順と受け入れ条件

1. **契約と互換性**: runtime/provider/model と能力表、共通イベント・エラーを導入。旧要求が従来どおり動き、MCP/fuzukue-server 両入口で入力・停止・イベント順序・承認が一致し、未知能力は拒否される。
2. **Codex の境界抽出と受付**: 現行 Codex を同じ契約に移し、resident 受付も会話ごとに保存・復元。mock で複数 thread、同時イベント、割り込み、再接続、既存 DB を検証し、動作を変えない。
3. **Claude 実現性と安全境界**: CLI stream-json の試作と SDK 比較。session 再開、明示 ID、承認、途中入力の配送時点、停止、MCP 排他、skill、Linux と Windows、秘密の非露出を確認。条件を満たせない機能は能力表に非対応として示し、SDK への切替判定を記録する。
4. **Claude toryo・受付**: 選んだ方式でジョブと受付に接続。複数会話の隔離、再起動、中断、承認、MCP、負荷上限を検証し、native Windows の実効保護を画面と API に正しく示す。
5. **OpenRouter Codex 実験**: プロセス override と provider/model の thread ごとの選択、catalog、認証分離、tool loop、usage、resume を検証。実証した組のみ opt-in 対応し、失敗時に既定 OpenAI に落とさない。
6. **Claude/OpenRouter 限定実験**: first-party Anthropic routing、認証競合、tool と resume を検証し、必要な動作が検証された場合のみ opt-in。直接 API は別の設計と issue として後回し。

## 実モデル呼び出し・OpenRouter 鍵が必要な実験

実装時の mock は Codex 起動時の provider override、環境変数名、provider の応答確認を検査するが、実際の認証・送信先・モデルの動作は証明しない。鍵が提供された後、専用の使い捨て repository と指定モデルで次を行う: (1) 環境変数からの認証で短い応答を取得し、OpenRouter 側で送信先・モデル・使用量を確認、(2) 同じジョブで tool 呼び出しと二つ目の turn を実行、(3) 保存した thread ID で同じ provider/model に resume、(4) 無効なモデルと認証失敗が OpenAI に fallback せずエラーになることを確認する。実モデル・課金・送信範囲は実行時に明示する。環境変数方式では Codex が OpenRouter の catalog を取得せず fallback metadata を使う場合があり、モデル固有の能力は未検証とする。

- 同一 Codex app-server の二 thread に異なる provider/model を指定し、実際の送信先、使用鍵、catalog、usage、切断後 resume を検証。プロセス別 override と同一 process 方式を比較する。
- OpenRouter の代表モデル・上流を固定して複数ターン、MCP、patch、並列 tool、失敗・再試行、stream と context 上限、課金・ルーティングを検証する。非 Anthropic モデルの Claude Code 利用は保証外として別枠にする。
- Claude の CLI/SDK で途中入力、承認、SIGINT、強制終了、session 復旧、memory と skills、MCP 排他、process 数/RSS を測る。Linux と native Windows、必要なら WSL2 で再現する。ダミー秘密を使い shell/MCP/hook からの可視性とログ漏出を検査する。
- 実験は明示的な費用・送信範囲の合意の下、個人情報を含まない専用 workspace と制限付き鍵で行う。OpenRouter の実モデル実験はまだ実施していない。

## 利用者が決める事項

- 最初に正式対応する runtime/provider/model の組と、OpenRouter の上流固定・fallback・コスト上限。
- 受付会話の provider 変更時の新規会話・履歴引継ぎ、memory/skills と transcript の保存範囲・期間。
- Claude の配布形態と認証について、適用される条件の確認先と利用するアカウント形態。
