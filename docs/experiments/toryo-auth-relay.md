# toryo 認証付き中継のローカル実験

実施日: 2026-12-04。対象は [toryo-core API 設計案](../design/toryo-core-api.md) のモデル認証方針である。実在する認証情報も外部モデル API も使わない、限定された実験である。中継そのものの実装や OpenRouter 接続の成功を示すものではない。

## 条件と手順

Linux、Codex CLI 0.173.0、Claude Code 2.1.335。新規一時ディレクトリを作業ディレクトリとし、HOME、XDG 設定・キャッシュ・データ・状態、CODEX_HOME、CLAUDE_CONFIG_DIR、TMPDIR をそこに設定した。子プロセスの環境は一から組み立て、既存環境のキー、プロキシ、認証情報を引き継がない。既存の利用者設定や認証情報ファイルは参照しなかった。CLI は既存の実行ファイルを使い、インストールは行っていない。

`unshare -Urn` で新規 user/network namespace を作り、`lo` だけを有効にした。模擬中継と模擬上流の両方を namespace 内の `127.0.0.1` の別ポートで起動した。外向きインターフェースや経路は設けていない。さらにテレメトリー等の抑止変数を設定したが、外部通信を防ぐ根拠はネットワーク隔離である。CLI が別のエンドポイントへ接続を試みたかどうかは観測していない。公式資料の閲覧はこの実験プロセスとは別に実施した。

再現用の [模擬中継スクリプト](toryo-relay-mock.py) は Python 標準ライブラリだけを使う。次はリポジトリのルートでの例。CLI の実体と writable な一時ディレクトリが必要で、namespace の作成または loopback の有効化に失敗した場合は実行を中止する。スクリプト単独ではネットワークを隔離しないため、直接実行しない。実験はダミーのコマンドを自動実行する。

```sh
unshare -Urn /bin/sh -c '
  /usr/sbin/ip link set lo up || exit 1
  exec /usr/bin/env -i PATH=/usr/bin:/bin TMPDIR="$1" \
    /usr/bin/python3 -u "$2" "$3" "$4" "$5"
' relay "$TMPDIR" "$PWD/docs/experiments/toryo-relay-mock.py" \
  "$(command -v codex)" "$(command -v claude)" token
```

最後の `token` を `api-key` にすると Claude の API キー方式を試せる。スクリプトは一時ディレクトリを自動削除しない。不要になった実験用ディレクトリは利用者が削除できる。ログには CLI の作業ディレクトリ等が含まれるため公開前に扱いを確認する。

Codex の一時設定は provider の `base_url = "http://127.0.0.1:<port>/v1"`、`wire_api = "responses"`、`env_key = "RELAY_KEY"`、`supports_websockets = false` とし、`RELAY_KEY=dummy-client` を与えた。Claude は `ANTHROPIC_BASE_URL=http://127.0.0.1:<port>` とし、`ANTHROPIC_AUTH_TOKEN=dummy-client` または別試行で `ANTHROPIC_API_KEY=dummy-client` を指定した。どちらも単純なプロンプトで開始した。模擬上流はテキスト SSE、または初回にツール呼び出し、その結果を受け取った次回にテキスト SSE を返す。

中継は入力の `Authorization` と `x-api-key` を削除し、`Authorization: Bearer dummy-upstream` を付けて模擬上流へ送る。両方のヘッダーとパス、stream フラグ、ツール結果の有無を観察した。**模擬中継は入力キーを検証しない**。これは置換の確認であり認証・認可の試験ではない。

## 観測結果

| クライアント・設定 | 中継が受けた要求 | 模擬上流が受けた認証 |
| --- | --- | --- |
| Codex、`env_key` | `POST /v1/responses`、`Authorization: Bearer dummy-client`、`stream: true` | `Authorization: Bearer dummy-upstream` |
| Claude、`ANTHROPIC_AUTH_TOKEN` | `POST /v1/messages?beta=true`、`Authorization: Bearer dummy-client`、`stream: true` | `Authorization: Bearer dummy-upstream` |
| Claude、`ANTHROPIC_API_KEY` | 同じパス、`x-api-key: dummy-client`、`stream: true` | `Authorization: Bearer dummy-upstream`、`x-api-key` なし |

各ケースで `RELAY_STREAM_OK` が出力され終了コードは 0。Codex は模擬 Responses の `function_call` で `exec_command` を実行し、`echo RELAY_TOOL_OK` の結果を `function_call_output` として次の要求に含めた。Claude は模擬 Messages の `tool_use` で `Bash` を実行し、同じ結果を `tool_result` として次の要求に含めた。Claude の二つの認証設定とも成功した。ツール呼び出しは模擬上流が決めたもので、実モデルの判断を試したものではない。

SSE のイベント列を解釈して最終結果を受け取ったことは確認できた。模擬中継は読み込み単位でバッファするため、逐次表示の遅延、長時間ストリーム、切断・再接続、バックプレッシャーは未検証。Codex は一時ディレクトリで補助 PATH alias を作れない警告と、モデル metadata のフォールバック警告を出した。Claude が指定したモデル名について廃止警告を出したが、模擬上流には実モデルはない。

## 公式資料とサブスクリプション

- OpenAI の [ゲートウェイ接続資料](https://learn.chatgpt.com/docs/enterprise/connect-to-a-gateway) は、ChatGPT サインインと別のゲートウェイ認証を併用し、ユーザーの OpenAI 認証を上流へ転送する経路を説明する。ゲートウェイ側の認証を使う場合はユーザーの OpenAI トークンとアカウント ID を上流に送らない選択肢も記載されている。後者は ChatGPT の購読枠で他社モデルを使えるという意味ではない。認証には別途サインインが必要で、この実験ではどちらも未確認。
- OpenAI の [ChatGPT plan 向け app-server 資料](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server) は、所定の OAuth フローで得たプラン用トークンを Responses API に渡す経路も説明する。アプリ登録、同意、トークン管理などが必要であり、一般的な独自中継や OpenRouter への購読トークン転送の許可を意味しない。
- Anthropic の [ゲートウェイ資料](https://code.claude.com/docs/en/llm-gateway) は Anthropic 形式のゲートウェイとサーバー側のプロバイダーキー管理を説明するが、非 Claude モデルへの Claude Code のルーティングはサポートしないと明記する。[認証と利用条件](https://code.claude.com/docs/en/legal-and-compliance) は、第三者が利用者の Claude.ai 認証情報を収集・保存・仲介することや、Free / Pro / Max / Ultra の認証で利用者に代わって要求を中継することを認めていない。未改変の Claude Code には、ホストされた場合も含め、利用者本人が公式の手順で自分のサブスクリプションにサインインできる。toryo は CLI をそのまま起動し、トークンを読まず、コピー・中継・差し替えしない方針とする。命令から認証情報を隠す内側の隔離は実機未検証。製品内提供に関する同ページの条件も確認が必要。サブスクリプショントークンを toryo に登録・差し替えする設計は採らない。
- [OpenRouter の Messages API](https://openrouter.ai/docs/api/api-reference/anthropic-messages/create-messages) は `POST /api/v1/messages` と Bearer キーを記載する。[OpenRouter の説明](https://learn.openrouter.ai/courses/first-request/make-a-request) は Responses API もサポートするとしている。形式名の一致だけでは CLI の全フィールド、モデル名、ストリームやツールとの互換性は証明できない。

## 設計への影響と限界

- API キー方式の CLI → toryo 用の限定トークン → toryo 側のプロバイダーキーという分離は、ローカルのヘッダー差し替えとして成立した。実装では前者の認証・権限・期限・失効、後者の安全な保存とログからの除去が必要。
- Codex は Responses、Claude は Messages と、パス、イベント、ツール形式が異なる。OpenRouter 向けのパスやモデル ID の対応、beta ヘッダーや機能差を別々に設計する。今回の `/v1/messages?beta=true` を OpenRouter の `/api/v1/messages` に変換して実際に受理されるかは未検証。
- プロンプトのほか、CLI が付けるシステム指示、ツール定義、作業ディレクトリなどの環境情報、ツール結果が中継へ届き得る。上流へ送る情報と記録範囲を設計し、秘密をログに残さない。
- 実際の OpenRouter やプロバイダーでの認証、請求、上流のモデル・API 対応、エラー、レート制限、長いストリームや複雑なツールは未検証。模擬結果から本番互換性や安全性を断定できない。ChatGPT / Claude の実サインインと購読枠も試していない。

## 次の実験に必要な利用者の許可

1. **OpenRouter 実接続**: 利用者が用意した費用上限付き OpenRouter API キーを toryo 相当のローカル中継に渡し、両 CLI は別の短命な中継用キーを使う。実験専用の空ディレクトリ、無害な短文、固定の `echo` のみを使い、まずテキスト、その後ツール往復を各 CLI で少数回試す。OpenRouter と選択されたモデル提供者にはプロンプト、CLI のシステム指示やツール定義、ツール結果、モデル ID 等が送信され、OpenRouter にはその API キーが送られる。従量課金が発生し得るため、使用モデル、最大リクエスト数、金額上限（例えば合計 1 USD）を事前に合意し、ログにはキーや本文を保存しない。
2. **公式 CLI のサインインと隔離**: 利用者本人が公式手順でサインインした未改変の CLI が提供元に直接接続し、起動した命令から認証情報にアクセスできないことを確認する。実施前に送信先・データ・プラン対象・利用枠・費用と実験手順を具体化して個別の許可を得る。購読トークンの中継・登録・差し替えはこの設計では行わない。
3. **Claude サブスクリプション**: 認証情報を toryo が仲介する実験は上記の公式制約に照らし計画しない。未改変 CLI の利用者自身のサインインを別経路で試す場合も、送信先・データ・契約上の扱いを具体化し、個別の許可を得る。API キー方式での Claude 利用は OpenRouter または Anthropic 側の料金が生じ得る。

## OpenRouter 実接続の手順

これは利用者自身の WSL 端末で行う別の実験であり、上記の模擬実験は実接続の成功を示さない。標準ライブラリのみを使う。モデルはツール呼び出しに対応したものを選び、OpenRouter のモデル一覧で現在の料金と対応状況を確認する。

```sh
python3 docs/experiments/toryo-openrouter-live.py --model PROVIDER/MODEL
```

実行前に表示される送信先、モデル、内容、上限を読み、続ける場合は `YES` を入力する。その後キーを端末に非表示で入力する。キーは引数、環境変数、ファイルから取得しない。端末以外からの実行は中止する。結果は新しい一時ディレクトリの `results.json` と `results.md` に保存し、その場所を表示する。`--output-dir` で存在しない保存先ディレクトリを指定することもできる。終了後は OpenRouter の管理画面で実験用キーを無効化する。

送信先は `https://openrouter.ai/api/v1/chat/completions` に固定する。中継は loopback にのみ待ち受け、ランダムなダミートークンを要求し、認証付きリダイレクトは行わない。既存の認証ファイルや CLI 設定は読まない。短い挨拶、架空の港町についての長めの日本語の物語（ストリーミング）、引数を取らず固定の挨拶を返すローカル関数の呼び出しとその結果の返送を試す。関数が呼ばれなければ往復を省いて終了する。Codex CLI と Claude Code は、ツール実行を安全に制限できることを確認していないため省略する。応答本文、ヘッダー、エラー本文は保存せず、ステータス、ストリームのイベント数、取得できた数値の usage と費用のみ記録する。

中継の上限は最大4要求で、各要求の出力上限は順に 256、1024、256、256 トークン（合計最大1792）である。これは出力トークンの要求上限であり、入力トークンやモデル・プロバイダーごとの料金を含む金額の上限ではない。概算は入力・出力それぞれの予想トークン数と最新の単価を掛けて合計し、必要に応じて追加料金も考慮する。usage や費用が応答に含まれなければ記録されない。実際の課金は OpenRouter 側で確認する。

外部通信なしの模擬上流による自己テストは `python3 docs/experiments/toryo-openrouter-live.py --self-test` で実行できる。API 形式は [Chat Completions API](https://openrouter.ai/docs/api/api-reference/chat/send-chat-completion-request)、[ツール呼び出し](https://openrouter.ai/blog/tutorials/tool-calling/)、[usage の説明](https://learn.openrouter.ai/courses/first-request/read-the-response) を参照した。

## 利用者端末での OpenRouter 実接続結果

利用者が自身の端末で `docs/experiments/toryo-openrouter-live.py`（コミット `b5b2f96`）を実行した結果。モデルは `deepseek/deepseek-v4.1-flash`、送信先は `https://openrouter.ai/api/v1/chat/completions`。出力上限は step 1〜4 の順に 256 / 1024 / 256 / 256。4 要求すべて HTTP 200 だった。

| 段階 | 内容 | prompt tokens | completion tokens | total tokens | usage の費用 (USD) | 補足 |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| 1 | 通常応答 | 42 | 43 | 85 | 0.0000322344 | |
| 2 | ストリーミング（長い日本語） | 42 | 1024 | 1066 | 0.00061253874 | 出力上限に到達。stream_events: 364 |
| 3 | ツール呼び出し | 277 | 48 | 325 | 0.00005675769 | tool_call_accepted: true |
| 4 | ツール結果返送後の応答 | 67 | 27 | 94 | 0.00002286999 | |

4 要求の usage 費用の合計は約 0.000724 USD。CLI テストは安全なツール実行制限を確立できないため省略した。

この結果で確認できたのは、中継経由の直接 API 呼び出し（通常応答、ストリーミング、ツール往復）と usage / 費用の取得である。応答本文の品質は評価していない。step 2 は出力上限で打ち切られたため、長文では続きの生成と終了理由の扱いが必要となる。長時間ストリーム、切断、残高切れ、他モデル、CLI 経由は未検証。キーや個人のローカルパスは記録していない。
