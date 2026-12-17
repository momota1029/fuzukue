# WSL と Windows で Toryo に直接ジョブを送る

既存の原稿や PDF を移す前に、[形式別の対応範囲と容量の事前確認](format-support.md)を参照してください。

WSL 内で起動した `toryo-server` に、`toryo` から Unix ソケットで接続します。CLI は標準入力から既存の Toryo ローカルプロトコルの JSON を 1 件読み、標準出力に応答を 1 件返します。操作種別はワークスペースの登録やオープンなら `owner`、エージェントジョブの提出や結果取得なら `agent` です。

```text
toryo <socket> <owner-key-file|-> <owner|agent>
```

`-` を指定すると、標準入力の 1 行目から owner key を読み、その後に JSON を読みます。下のスモークテストはジョブを提出する前にキーのファイルを削除し、ダンプを無効化したプロセスのメモリとローカルのソケットペアを使ってキーを渡します。同じ UID で読み取りアクセスが可能な作業役のために、実行中にキーのファイルを残さないようにします。

実装結果のコミット、共有テスト、ローカルブランチへの統合の手順は [Toryo で実装・テスト・ローカル統合を行う](toryo-development.md) を参照してください。

## 原稿の本文を受け渡す

`agent` の `read_document` と `owner` の `write_document` は、接続時に `large_documents_v1` を交渉します。両者が対応する場合、本文の上限は UTF-8 で 256 KiB です。応答の `text` と競合時の `latest` は、64 KiB まで JSON 文字列、それを超えると `{"utf8_base64":"…"}` です。標準 Base64 を復号したバイト列で SHA-256 と `revision`（競合時は `current_revision`）を照合します。保存時の `text` はどちらの形式でも入力できます。期待する版を `expected_revision` に指定します。旧版で 64 KiB を超える場合は [範囲取得](format-support.md#長いテキストの一部を読む)を利用してください。

## 作業コピーから除外された項目

Toryo はシンボリックリンクをたどらず、コピー内に収まる相対リンクを元のリンク先の文字列で再作成します。絶対リンク、コピーの外に出るリンク、循環するリンク、サブモジュール（gitlink）は作業コピーから除外します。統合時には、除外されたパスの元の Git エントリを保持します。

除外された特殊な項目があるときは、`observe_workspace` と `observe_commit` の応答の `value.excluded_inputs` に相対パスと種類が入ります。ジョブの `input.excluded_inputs` と実行結果の `excluded_inputs` でも同じ一覧を確認できます。`other` は FIFO などの通常ファイル以外の項目です。

```json
{"excluded_inputs":[{"path":"dep","kind":"gitlink"},{"path":"notes/latest","kind":"symlink"}]}
```

除外されたディレクトリやリンクを `cwd` に指定した場合は、`InputRefused` が対象のパスと種類を返します。作業コピー内の実ディレクトリを指定して再実行してください。

## Windows ネイティブでの手動起動

Windows のコンソールで `toryo-server.exe` を起動します。管理ディレクトリと owner key ファイルはローカルディスクに置き、owner key ファイルにはワークスペース外の未作成のパスを指定します。

```powershell
$state = Join-Path $env:LOCALAPPDATA 'Toryo'
$key = Join-Path $env:LOCALAPPDATA 'Toryo-owner.key'
.\toryo-server.exe $state local-owner --agent-owner --owner-key-file $key
```

別のコンソールでは同じ `$state` と `$key` を指定します。

```powershell
'{"op":"status","job":"job-id"}' | .\toryo.exe $state $key owner
```

`toryo.exe` は管理ディレクトリ内の `endpoint` を読みます。サーバーが標準出力に表示したパイプ名も直接指定できます。起動したコンソールで Ctrl+C を押すと、実行中のジョブを中断し、状態を保存して終了します。再起動後も中断されたジョブは `Interrupted` のままです。再起動する際は前回の owner key ファイルを削除するか、新しいファイル名を指定します。

### Windows のワークスペースとコマンド結果

JSON のパスには UTF-16 コード単位の配列を指定します。PowerShell ではパス文字列を `ToCharArray()` で分けて `[int[]]` に変換します。

```powershell
function Invoke-Toryo([hashtable]$Request) {
    $Request | ConvertTo-Json -Depth 32 -Compress |
        .\toryo.exe $state $key owner | ConvertFrom-Json
}
$repo = (Resolve-Path -LiteralPath 'C:\src\実験 repo').Path
$workspace = (Invoke-Toryo @{
    op = 'register_workspace'; request = 'register-1'
    root = [int[]]$repo.ToCharArray()
    settings = @{ slots = 1; allowed_ignored_inputs = @() }
}).value.accepted.id
```

`workspace_execution` で使うモードのポリシーを確認します。承認が必要な場合は、内容を確認してから `approve_weak_isolation` の `reviewed` にそのポリシーを渡します。`open_workspace` の後、`observe_workspace` が返すスナップショット ID を `submit` に指定します。コマンドの `cwd` も UTF-16 コード単位の配列で、ルート直下で実行するときは `[]` です。

`Writable` ジョブでは元のワークスペースとは別に出力を保存します。`result` の `output.Snapshot.version.id` を使ってファイルを取得できます。たとえば `$result` に `result` 応答の `value` が入っているとき、以下は `成果物.txt` の先頭を読みます。

```powershell
$file = Invoke-Toryo @{
    op = 'read_saved_file'; snapshot = $result.output.Snapshot.version.id
    path = [int[]]'成果物.txt'.ToCharArray()
    offset = 0; bytes = 65536
}
```

`saved_file` 応答の `value` はバイト配列です。一度に最大 65,536 バイトを読みます。続きは受け取ったバイト数だけ `offset` を進めて読み、空の配列で終端に達します。標準出力と標準エラーは `result` の `artifacts` から ID を取得し、`read_log` で読みます。

## 実際の Codex と MCP を使ったスモークテスト

WSL の作業ツリーで実行します。認証済みの `codex`、Python 3、Git、Toryo が利用できる Linux の分離機能が必要です。`gpt-6.2-sol` はこの手順で使ったモデルです。Codex のカタログが異なる場合は、利用できるモデル ID を選びます。

```bash
(
  set -e
  toryo_scratch=$(mktemp -d "$HOME/toryo-smoke.XXXXXXXX")
  trap 'rmdir -- "$toryo_scratch"' EXIT
  toryo_git_dir=$(git rev-parse --path-format=absolute --git-common-dir)
  toryo_bins="${toryo_git_dir%/.git}/target/worker-shared/debug"

  TMPDIR="$toryo_scratch" bash scripts/worker-cargo.sh build -q -p toryo-core --bins
  python3 scripts/toryo-skill-mcp-smoke.py "$toryo_scratch" "$toryo_bins" gpt-6.2-sol
)
```

スクリプトは空の Git リポジトリ、Toryo の管理ディレクトリ、スキルファイル、ループバック専用の HTTP MCP サーバーを用意します。CLI でリポジトリを登録し、開いたワークスペースのスナップショットに読み取り専用の Codex ジョブを 1 件提出します。終了時に起動した Toryo と MCP サーバーを停止し、一時ディレクトリを削除します。

提出は `submit_with_skills` を使います。`skills.skills` の各要素は識別子、配布情報、選択した本文とその SHA-256 を含みます。Toryo は内容を検証してジョブに固定し、Codex へのターン入力にスキル本文とジョブ指示を個別に渡します。MCP の `connection` は URL と bearer を含み、接続情報はメモリに保持します。`input.mcp_tools` はジョブで利用できるツールを指定します。このテストはダミーの `smoke_echo` だけを既存の `mcp_auto_approve` に指定します。Codex は標準の読み取り専用サンドボックスと承認ポリシーを使います。

`result` で終了コードを取得し、`events` で Codex の回答を読み取ります。`status.job` は実行中の状態を示し、終了コードは完了後の `result.job.end` で取得します。CLI の `events` は 1 回につき最初のイベントを返します。返された `value.cursor` を次の `after` に渡すと続きを読めます。終端の `{"type":"end"}` はイベントが尽きたことを示す応答で、ジョブの終了結果ではありません。未完了ジョブに新しいイベントがなければ待機し、CLI のタイムアウトに達する場合があります。成功時には次の形式でジョブ ID と検証値を表示します。

```text
Accepted Toryo job agent-…
Codex result for agent-…: skill-… mcp-…
```

`skill-…` はスキル本文だけに書かれた値です。ダミー MCP は `smoke_echo` が受け取った値を記録し、呼び出しの応答でだけ `mcp-…` を返します。テストは MCP に届いた引数と Codex の回答に現れた 2 つの値を照合します。
