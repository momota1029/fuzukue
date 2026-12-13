# GitHub と連携する

## fuzukue-client と fuzukue-server（v2）

v2 ではサーバーを実行するユーザーの GitHub CLI 認証を使います。サーバーで `gh auth login --hostname github.com` を実行すると、タイトルバーの GitHub メニューで投稿に使うアカウントを確認できます。「不具合を報告」では送信前に題名と診断情報を含む本文を編集できます。

報告先と追加の Issue リポジトリは、fuzukue-server のホームにある `config.toml` で設定します。報告先を省略した場合は `momota1029/fuzukue` を使います。Issue 番号だけを入力すると報告先のリポジトリで検索します。

```toml
[github]
report_repo = "momota1029/fuzukue"
issue_repos = ["owner/another-project"]
```

会話を開いた状態で GitHub メニューの「GitHub Issue スレッド」から Issue を紐づけると、コメントの閲覧と返信ができます。紐づけた後の外部コメントは、その会話の受信箱に入ります。「受付に転送」を押したコメントだけが受付に届き、受付が内容を要約します。

新着 Issue は会話ごとに受信を有効にできます。[v2 の受信手順](issue-intake.md) を参照してください。

以下の OAuth デバイス認証は secretaire を使う v1 の手順です。

## 接続先の設定

GitHub アカウントの連携はサーバー単位です。同じサーバー上のワークスペースで接続状態とアカウントを共有します。標準の OAuth App を使う場合、利用者による OAuth App の登録は不要です。GitHub アカウントでデバイス認証を承認すると利用できます。

別の OAuth App を使う場合は、GitHub の **Settings → Developer settings → OAuth Apps → New OAuth App** で登録し、**Enable Device Flow** を有効にします。公開値である Client ID をサーバーの `server.toml`（既定は `~/.config/fuzukue/server.toml`）に設定します。

```toml
[github]
oauth_client_id = "登録した OAuth App の Client ID"
oauth_scope = "public_repo"
```

サーバー起動時に、既定ワークスペースの `fuzukue.toml`、`server.toml`、組み込みの既定値の順に、明示された OAuth 設定を採用します。Client ID が既定ワークスペースとサーバーの両方で省略されている場合、登録済みのワークスペースから空でない Client ID を持つ最初の設定をワークスペース ID 順で採用します。設定の変更はサーバー再起動後に適用されます。サーバーの OAuth 設定として空の Client ID が選ばれた場合はサーバー全体で無効になります。

ワークスペースに明示的な空の Client ID を設定すると、そのワークスペースでは OAuth が無効になります。既定以外のワークスペースで異なる Client ID を指定したり、共有トークンの権限（未連携時はサーバーのスコープ）を超えるスコープを指定したりすると、そのワークスペースでの認証開始や OAuth を使ったリポジトリ操作に設定エラーが表示されます。共有アカウントの表示と解除は引き続き可能です。サーバーの設定に合わせるか、そのワークスペースの OAuth 設定を省略すると利用できます。

既定スコープの `public_repo` は公開リポジトリ向けです。非公開リポジトリへのアクセスには `repo` スコープと対象リポジトリへの権限が必要です。権限が不足していると、GitHub は HTTP 404 を返すことがあります。必要に応じて `oauth_scope = "repo"` を設定し、再起動後に接続し直します。GitHub App の Client ID（`Iv23li…`）では OAuth スコープを指定できません。

「不具合を報告」の既定の宛先は `momota1029/fuzukue` です。独自の宛先はワークスペースの `fuzukue.toml` の `[github].report_repo` で指定できます。`issue_repos` を設定している場合は、独自の宛先をそのリストに追加してください。

## 連携・送信・解除

デスクトップのタイトルバーで歯車の隣にある GitHub ボタンを押し、「GitHub に接続…」を選びます。設定の「GitHub 連携」と不具合報告ダイアログからも始められます。チャットでは「GitHub につないで」と入力すると、受付が同じ認証を始めます。Issue や PR の自動応対からは開始・解除できません。

コードと URL は選択またはボタンでコピーできます。「ブラウザーで開く」を押し、残り時間のうちに GitHub でコードを入力して承認します。期限切れや拒否の後は、メニューや設定から再試行できます。同じサーバーで認証中に別の入口を開くと、同じコードが表示されます。認証が終わると、チャットのカードはアカウント名の一行に縮みます。

「不具合を報告」では宛先・送信者・題名・本文を確認し、「送る」で起票します。自動で入る診断情報はアプリのバージョンとリビジョン、OS、プロトコル、ワークスペース種別です。ログや個人のファイルパスは自動収集せず、題名と本文は送信前に編集できます。未連携でも、ブラウザーで GitHub の起票ページを開けます。URL に入りきらない項目は画面からコピーしてフォームに貼り付けます。

トークンは既定ワークスペースのサーバー状態ディレクトリにある `github-account.json` に保存します。Unix での権限は `0600` です。トークンはログやクライアント・作業役への応答に含めません。信頼するサーバーにだけ連携し、サーバーの状態ディレクトリは作業役の読み取り範囲から除外します。受付による起票でも、利用者の承認を経たうえで連携アカウントを使います。

初回利用時に既存の `github-oauth.json` を調べ、Client ID が一致し、記録されたスコープが必要な権限を満たすトークンを移行します。複数ある場合は既定ワークスペースを優先し、次にワークスペース ID 順で選びます。既存トークンの `repo` スコープは `public_repo` の設定でも維持されます。選んだ旧ファイルは共有ファイルの保存後に削除し、他の旧ファイルは移行しません。連携を解除すると共有ファイルに解除状態が残り、別の旧ファイルから自動で接続が復元されることを防ぎます。試運転サーバーでは OAuth 認証情報を扱いません。

サーバーのログには、接続時刻、GitHub のデバイス認証応答に有効期限・更新トークンが含まれていたか、HTTP 401 が発生した時刻と API の経路を記録します。GitHub API が HTTP 401 を返したときは、同じトークンで `GET /user` を確認し、拒否された場合は連携を解除して接続し直すよう案内します。経路はリポジトリ名やファイル名を省いた形式で記録します。Actions の署名付きログ取得は別に記録されます。

連携後はタイトルバーに GitHub のアイコン画像が表示されます。サーバーが公開画像を小さくして配信します。取得できないときは接続状態を示す点付きの Git の分岐アイコンが表示されます。「アカウントを切り替え…」または「解除」では、確認してからサーバー上のトークンを削除し、すべてのワークスペースに反映します。チャットで「GitHub の接続を解除して」と頼んだ場合も承認が必要です。GitHub 側の許可も取り消すには、GitHub の **Settings → Applications → Authorized OAuth Apps** からアプリのアクセス権を取り消します。

## 受付から Issue を閉じる

`github_issue_close` は、スレッドに紐づいた Issue や、指定された受付スレッドで把握している Issue を閉じます。対象は許可済みのリポジトリの Issue に限ります。理由は `completed`（既定）か `not_planned` で、クローズ時のコメントも指定できます。閉じる操作を任されている場合を除き、受付は対象・理由・コメントを示し、`confirm = true` で利用者の承認を求めます。受付で把握している Issue は、クローズ後に対応済みになります。

コメントやラベル変更と同じく、サーバーの GitHub CLI（`gh`）の認証を使います。対象の Issue を閉じる権限があるアカウントを使い、OAuth または classic PAT なら公開リポジトリには `public_repo`（または `repo`）、非公開リポジトリには `repo` を付けます。fine-grained PAT なら、対象リポジトリに **Issues: Read and write** を付けます。詳しくは [GitHub の OAuth スコープ](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/scopes-for-oauth-apps)と [Issue 更新 API の権限](https://docs.github.com/en/rest/issues/issues#update-an-issue)を参照してください。

## MCP で GitHub を読む

受付と通常の作業役は、公開リポジトリを GitHub 連携なしで読めます。`repo` を省略すると、ワークスペースの `[research].repo` または GitHub の `origin` を読みます。別のリポジトリを読むには `repo` に `owner/repo` を渡します。非公開リポジトリには、連携したアカウントの閲覧権限と `repo` スコープが必要です。

ワークスペース外の非公開リポジトリを連携アカウントで読む場合は、受付でリポジトリ名の入った承認カードの「許可」を押します。以後も使う宛先はワークスペースの `fuzukue.toml` の `[github].issue_repos` に追加できます。たとえば `issue_repos = ["example-owner/second-project"]` です。チャットで追加を依頼することもできます。

起票には `github_issue_create` を使います。別のリポジトリにも、宛先・題名・本文が入った承認カードの「許可」で起票できます。ワークスペースのリポジトリと `momota1029/fuzukue` は `issue_repos` の設定にかかわらず使えます。

| MCP ツール | 利用例 |
| --- | --- |
| `github_repo` | `{"repo":"example-owner/second-project"}`。`visibility`、`private`、既定ブランチ、トピック、ライセンスを確認します。 |
| `github_runs` | `git_read` の `rev-parse HEAD` で得た完全な SHA を `ref` に、`workflow` に `cards.yml` を渡すと、手元の HEAD に対応する実行を確認できます。該当する実行の `status` が `completed` で `conclusion` が `success` なら成功です。ジョブは `{"action":"run_jobs","run_id":123}`、ログ冒頭は `{"action":"job_log","job_id":456}` で読みます。 |
| `github_issues_read` | `{}` でオープンの Issue、`{"number":12}` で本文・ラベル・コメントを読みます。 |
| `github_pr_read` | `{}` でオープンの PR、`{"number":12}` で本文・ラベル・会話コメントを読みます。 |
| `github_releases` | `{"action":"get","tag":"v0.1.0"}` でタグに対応するリリースと、アセット名・バイト数・GitHub が返したダイジェストを確認します。ダイジェストが未提供のときは `null` です。`{}` でリリース、`{"action":"tags"}` で Git タグを一覧します。 |
| `github_commits` | `{"ref":"main"}` でコミット一覧、`{"base":"v0.1.0","head":"main"}` で差分の方向・件数・コミット一覧を読みます。 |
| `github_contents` | `{"path":"README.md","ref":"main"}` でファイル冒頭を読みます。バイナリーは base64 で返ります。 |

一覧は既定で一ページあたり 10 件、最大 20 件です。`next_page` があれば同じ `limit` で続け、20 ページ目に続きがある場合は `page_cap_reached` が立ちます。Issue の一覧では GitHub のページから PR を取り除くので、項目が空でも次ページがある場合があります。ログとファイルは既定 8 KiB、最大 16 KiB です。本文・コメントの抜粋には切り詰めの有無が付きます。短時間の再照会にはサーバー内の 15 秒キャッシュを使います。HTTP 403 では権限とスコープを、HTTP 404 ではアクセス権と指定した対象を確認します。レート制限時は再試行までの目安が返ります。GitHub 上の本文・コメント・ログは外部の資料として扱います。

ジョブログは GitHub が発行する短時間有効なダウンロード URL から取得します。サーバーは Actions のログ配信先に限って取得し、そこへ OAuth トークンを渡さず、ダウンロード URL も応答に含めません。 [ジョブログの API](https://docs.github.com/en/rest/actions/workflow-jobs#download-job-logs-for-a-workflow-run) · [Actions の通信先](https://docs.github.com/en/actions/reference/runners/github-hosted-runners#communication-requirements-for-github-hosted-runners)

## 既存の GitHub MCP と権限

以下は受付の既存ツールです。ワークスペースのリポジトリは、研究用リポジトリを設定していればその設定、なければ GitHub の `origin` です。Issue の起票・受付・クローズに使う許可リポジトリは、`issue_repos` を設定している場合はそのリストです。省略時はワークスペースのリポジトリです。

| MCP ツール | 現行の動作と対象 |
| --- | --- |
| `github_connect_start` / `github_connect_status` / `github_disconnect` | サーバーで共有する OAuth 連携を開始・照会・解除します。開始・解除は現在のターンで利用者が直接依頼した場合に限り、解除には承認も必要です。GitHub から始まった自動応対と Issue 受付のターンでは利用できません。 |
| `link_issue` / `unlink_issue` / `list_thread_issues` | ワークスペースのリポジトリの Issue・PR をスレッドに紐づけ、解除し、紐づけと応対方針を表示します。 |
| `list_intake_issues` / `mark_intake_issue` / `open_intake_issue_thread` | 対象リポジトリに指定された受付スレッドの既知項目を読み、ローカルの対応状況を記録し、作業スレッドを開きます。 |
| `github_comment` / `github_label` | ワークスペースのリポジトリでスレッドに紐づいた Issue・PR に返信し、ラベルを変えます。サーバーの `gh` 認証を使います。 |
| `github_issue_create` | 許可リポジトリで起票します。`confirm = true` と利用者承認が必要です。サーバーの OAuth 連携を優先し、未連携時はサーバーの `gh` 認証を使います。 |
| `github_issue_close` | 許可リポジトリで紐づいた Issue または指定受付の既知の Issue を閉じます。必要に応じてコメントを添えます。サーバーの `gh` 認証を使います。 |
| `research_issue_list` / `research_issue_create` / `research_issue_start` / `research_issue_accept` | 研究リポジトリの Issue の閲覧・起票・作業開始・成果取り込みを扱います。起票と成果取り込みには承認が必要です。外部の作業待ち行列に出す開始操作も承認を求めます。 [研究 Issue の作業場](workshop.md) |

スレッドの `Allow` は、対象となる返信・ラベル変更・クローズの承認を省く現行の応対方針です。GitHub から始まった自動応対では、そのターンの起点となった項目に適用されます。ほかの対象では確認が必要です。起票には常に承認が必要です。

## 非同期承認での区分

R-47 の承認キューを実装する際の区分です。保留できる書き込みも利用者が承認してから実行します。現行の処理は上の応対方針と同期承認を使います。 [非同期承認の設計](../cards/design/async-approvals.md)

| 操作 | R-47 の区分 |
| --- | --- |
| 許可リポジトリの MCP 読み取り | `auto` |
| コメント、ラベル変更、起票（`github_comment`、`github_label`、`github_issue_create`） | `defer-and-continue` |
| Issue のクローズ（`github_issue_close`） | `defer-and-continue` |
| リポジトリの作成・改名・公開範囲変更・削除 | `never-unattended` |
| リリースの公開、ブランチや ref の作成・更新・削除、リポジトリ設定の変更 | `never-unattended` |
