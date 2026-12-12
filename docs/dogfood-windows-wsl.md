# Windows + WSL で fuzukue を dogfood する

Windows で `fuzukue-client`、`fuzukue-server`、ネイティブ Toryo を動かし、Ubuntu-26.04 でも Toryo を動かします。サーバーは Windows の名前付きパイプと WSL の stdio ブリッジを使います。受付は Windows のサインイン済み Codex、各ワークスペースの作業担当はその OS のサインイン済み Codex を使います。

## 起動と停止

Windows のエクスプローラーで `%LOCALAPPDATA%\Fuzukue-Dogfood` を開き、`Start-Dogfood.cmd` を起動します。起動用コンソールがサーバーと両方の Toryo を起動します。起動済みの片方の Toryo が停止しても、サーバーともう一方の Toryo は動作を続けます。

同じフォルダーの `Stop-Dogfood.cmd` で停止します。実行中の作業は中断されるため、通常は作業の完了を待ってから停止します。クライアントだけを閉じても作業は続き、再起動後は同じスレッドを開いて結果を確認できます。クライアントだけを開き直すコマンドは次のとおりです。

```powershell
& "$env:LOCALAPPDATA\Fuzukue-Dogfood\bin\fuzukue-client.exe" 127.0.0.1:49964
```

- `server` に会話履歴と `AGENTS.md`、任意の `front\AGENTS.md`、`command\AGENTS.md`、`skills` を置きます。起動時に `config.toml` を生成します。`server\AGENTS.md` は dogfood 専用 clone を対象に、Codex や Claude Code 自身の権限と承認に従うよう受付と作業指示に伝えます。依頼内の編集やコミットには独自の確認を追加せず、push と外部公開は依頼とツールの通常の手順に従います。キーやトークンはログや報告に出しません。
- Windows の Toryo の状態、ジョブ、統合キューとテストログは `windows\toryo`、WSL では `~/.local/state/fuzukue-dogfood/toryo` に残ります。
- エラーログは Windows 側の `server.err`、`toryo-windows.err`、WSL 用の `toryo.err` にあります。モデルを変更する場合は `dogfood-windows.ps1 -Model MODEL_ID -WindowsModel WINDOWS_MODEL_ID` を使います。`-Model` は受付と WSL 作業担当に適用され、`-WindowsModel` を省略すると Windows 作業担当にも同じモデルを使います。
- Windows のテストは Toryo の既定の elevated Codex サンドボックスで実行します。サンドボックスのセットアップが必要という結果が出た場合は、Windows の Codex でセットアップ状況を確認します。WSL のテストは Bubblewrap で実行します。

## ワークスペースを選んで作業する

新しいスレッドの権限モードは既定で「編集のみ許可」です。既存のスレッドは保存済みのモードを引き継ぎます。

クライアントでスレッドを開き、変更内容と対象を伝えます。たとえば「Windows ワークスペースで README を修正して、設定済みのテストを実行して」と依頼します。対象を指定しない場合は通常 `wsl` が既定です。初回起動で登録を確認できたホストが一方だけの場合は、そのワークスペースが既定になります。作業が受理されると、会話に Toryo ホスト名とワークスペース名が表示されます。

| 名前 | 作業用 clone | 既定のテスト |
| --- | --- | --- |
| `wsl` | `~/fuzukue-dogfood` | `cargo test --locked --offline -p fuzukue-i18n supported_tags_and_plural_rules` |
| `windows` | `$env:USERPROFILE\fuzukue` | PowerShell でルートの `Cargo.toml` に `[workspace]` があることを確認 |

テストを変更する場合は停止してから、WSL の `~/.local/state/fuzukue-dogfood/project-test.json` または Windows の `windows\project-test.json` の `argv` とミリ秒単位の `timeout` を編集します。WSL の Cargo テストは Toryo の専用キャッシュを使います。新しい依存関係を使う場合は、その依存関係が WSL の Cargo キャッシュに揃っている必要があります。

サーバー設定では、各 `[[toryo]]` に選択用の `name`、履歴で使う `host`、登録 ID の `project_workspace`、`project_model`、`writable`、任意の `[toryo.test]` を指定できます。複数のルートを設定する場合は `default_workspace` に既定の名前を指定します。既存の会話や結果を参照するため、WSL のホスト名 `dogfood-wsl` と登録済みワークスペースを引き継ぎます。

## 昇格

テストが通り、差分を取り込むと決めたら、クライアントの **Get result** で `job.job` のジョブ ID を確認します。Toryo の起動中に、会話に表示されたワークスペースに対応するコマンドを使います。

`wsl` のジョブは WSL で昇格します。

```bash
bash ~/fuzukue-dogfood-setup/scripts/dogfood-wsl.sh promote JOB_ID
```

`windows` のジョブは Windows PowerShell で昇格します。

```powershell
$root = Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$root\dogfood-windows.ps1" -Action Promote -Job JOB_ID
```

Toryo が試行マージを作り、設定したテストを再実行します。Windows では Windows ローカルの `main` が昇格先です。従来の WSL Dogfood では作業用 clone の `dogfood` ブランチを進め、`dogfood-work` を fast-forward します。テストの失敗や統合時の競合は、次の昇格を行う前にクライアントの結果から確認して解決します。

従来の WSL Dogfood から本流へ取り込みたい変更は、統合作業用 worktree で作業用 clone を指定して取得し、レビューします。Toryo が作ったマージコミットには、第一親との差分にそのジョブの変更がまとまっています。

```bash
git fetch WORKSPACE_CLONE dogfood
git log --first-parent --oneline FETCH_HEAD
git diff MERGE_COMMIT^1 MERGE_COMMIT
git cherry-pick --no-commit -m 1 MERGE_COMMIT
git commit
```

## 初回セットアップとバイナリ更新

Windows では、ローカルの `main` を持つ `$env:USERPROFILE\fuzukue` を既定のプロジェクトにします。別の場所にある場合は `dogfood-windows.ps1` に `-WindowsRepository PATH` を指定します。Windows と WSL はそれぞれ独立した Toryo 環境です。ジョブでは環境を選び、その環境で作業するフォルダーを開きます。

初回起動時に、対応する Toryo が clone を登録します。標準の `%LOCALAPPDATA%\Fuzukue-Dogfood` では、利用者が承認した Windows の既定プロジェクトについて、ランチャーが Toryo の所有者操作で書き込みと読み取り専用の両方の実行ポリシーを承認して開きます。書き込み可能なルートの確認モードでは、Codex または Claude Code が求める操作の承認をクライアントに中継します。計画モードと書き込み不可のルートは、読み取り専用のポリシーを使います。WSL の Bubblewrap は、この構成では所有者承認を要求しません。隔離した検証用フォルダーで、その clone のポリシーを所有者が承認済みの場合は、起動時に `-ApproveWindowsIsolation` を指定します。Toryo の Windows コマンドランナーはファイルシステム、資格情報、ネットワークの分離を完全には保証していません。構成済みテストは既定の elevated Codex サンドボックスで実行します。この Toryo の承認操作に UAC は必要ありません。

この操作は、Windows ホスト、ユーザー、登録 ID、実行モード、ランナーとそのポリシーの組み合わせを `windows\toryo\state.json` に記録します。既存のディレクトリの ACL、Codex の設定、ネットワーク設定は変更しません。通常の AppContainer コマンドの書き込み先はジョブごとのプロファイル内のコピーです。登録済み clone に変更を入れるには別途昇格します。ネットワークをオプトインしていない AppContainer にはネットワーク capability が付与されません。既存の ACL で許可されたファイルや IPC へのアクセスまで完全に制限する保証はありません。別に起動される elevated Codex テストランナーは、現在の Toryo では外部 TCP とホストのループバックへの接続を許します。既定のテストコマンド自体はネットワークを使いません。

Toryo はワークスペースを開く前に少なくとも一つの実行モードを承認済みと判定する必要があります。Codex ジョブを受理するときにも選ばれたモードを検査します。`-WindowsReadOnly` で保存済みテストを外して読み取り専用にしても、Windows の読み取り専用ポリシーへの別の承認が必要です。elevated Codex のセットアップはテストランナーの前提であり、Toryo のこの承認とは独立しています。

承認は停止しても残るため、以後は通常どおり `Start-Dogfood.cmd` で起動します。一時停止には Toryo の `close_workspace` を使えます。閉じるだけでは承認は消えず、このランチャーは次の起動時に再度開きます。利用者が承認を撤回した場合は、まずランチャーの当該 clone への承認を外します。現在のローカル CLI には承認を取り消す操作がありません。Toryo Core API で閉じたワークスペースの登録を解除すれば、専用 clone と保存済み結果を維持したまま、その登録の承認が失効します。既存の Windows 側の会話履歴を使う場合は `server` をそのまま使います。

Linux の Toryo を更新する場合は停止後にセットアップ worktree でビルドし、実行用ディレクトリにコピーします。

```bash
state="$HOME/.local/state/fuzukue-dogfood"
mkdir -p "$state/tmp" "$state/bin"
# Use the registered checkout path if this is a separate setup worktree.
workspace="$HOME/fuzukue-dogfood"
export FUZUKUE_WORKER_TARGET_DIR=$("$state/bin/toryo" cache worker-path "$state/toryo" "$workspace")
TMPDIR="$state/tmp" TMP="$state/tmp" TEMP="$state/tmp" \
  bash scripts/worker-cargo.sh build --locked -p toryo-core --bins
cp "$FUZUKUE_WORKER_TARGET_DIR/debug/"{toryo,toryo-server} "$state/bin/"
```

Windows では対象のソースを Windows ローカルドライブへ展開します。`build-dogfood-windows.ps1 -Source DIRECTORY` は専用ターゲットでサーバーと Git watcher、クライアント、Toryo の順にビルドし、5 本の実行ファイルを `bin` にコピーします。実行中に用意する場合は `-Destination "$root\bin-next"` を指定します。更新した `dogfood-windows.ps1`、`Start-Dogfood.cmd`、`Stop-Dogfood.cmd` を起動フォルダーに置くと、次の停止と起動で `bin-next` が `bin` になり、旧バイナリは `bin-previous-*` に残ります。

## Cargo ビルドキャッシュ

作業担当と構成済みテストの Cargo ターゲットは、各ホストの
`toryo/build-cache/repo-<ワークスペースパスの SHA-256>/target` です。
既存の WSL の Cargo レジストリキャッシュと同じワークスペース別の
ディレクトリを使います。旧手順の `$state/build-linux` はセットアップ
専用のターゲットでした。Toryo と Cargo を停止した状態で、新しい
ターゲットがまだない場合は同じワークスペースの旧ターゲットを移動
できます。確認スクリプトからも共用できます。

自己更新構成の既定パスは次のとおりです。

| ホスト | Toryo 管理ディレクトリ | 署名付きリリース用ターゲット |
| --- | --- | --- |
| Windows | `%LOCALAPPDATA%\fuzukue\windows\toryo` | `%LOCALAPPDATA%\fuzukue\release-work\cargo-target` |
| WSL | `~/.local/state/fuzukue/toryo` | `~/.local/state/fuzukue/release-work/cargo-target` |

既存の自己更新環境は[オフライン移行](self-update-reenrollment.md#move-the-existing-windows-and-wsl-state-directories)まで従来の場所を使います。

新規 Windows インストールでルートが `%LOCALAPPDATA%\fuzukue` の場合も、同じ相対パスを使います。

上限設定と手動削除の手順は [開発時の確認](development-checks.md#toryo-cargo-caches) を参照してください。

Git 監視を使う起動では `dogfood-windows.ps1 -EnableGitWatch` を指定します。監視の設定と
永続状態については [dot 監督の運用](dot-supervision.md#git-監視の設定) を参照してください。

デバッグビルドでは GPUI が起動時にシェーダーをコンパイルします。ビルド時のソースディレクトリにある `vendor/gpui-pre-windows/src/shaders.hlsl` と `alpha_correction.hlsl` は元のパスに残します。クライアントの起動エラーは `client.err` に記録されます。


## Tailscale アドレスで待ち受ける

server、Git watcher、クライアント、および Windows の起動スクリプトをこの機能に対応する版へ更新した後、Windows 機の Tailscale IPv4 アドレスが `100.94.101.24` であることを確認します。通常権限の PowerShell で、このリポジトリから次を実行すると、直接待ち受け用のスタートメニューショートカットを作成できます。

```powershell
Copy-Item .\scripts\dogfood-windows.ps1 "$env:LOCALAPPDATA\Fuzukue-Dogfood\dogfood-windows.ps1"
.\scripts\start-dogfood-windows.ps1 -InstallShortcut -Tailscale
```

署名済み更新の対象は実行ファイルであり、インストール先の `dogfood-windows.ps1` やスタートメニュー用スクリプトは更新されません。上記のコピーとショートカット作成は、対応するソースと実行ファイルを用意した後に必要です。`Start-Dogfood.cmd` は引数を転送しないため、`Start-Dogfood.cmd -Tailscale` では有効になりません。リモート更新用の `-RemoteUpdateAddress` は別の operator のアドレスです。

既存の Dogfood セッションを停止してからショートカットを起動します。server、接続確認、Git watcher、同じ PC のクライアントは `100.94.101.24:49964` を使用します。管理者権限の portproxy は必要ありません。別の Tailscale 接続済み PC からは、その PC にあるクライアントを次のように起動します。

```powershell
& 'C:\path\to\fuzukue-client.exe' '100.94.101.24:49964'
```

パスはクライアントの配置に合わせて指定します。Tailscale 接続と Windows 側の受信設定が接続を許可している必要があります。この接続にはアプリケーション認証がなく、到達可能な接続元の管理は Tailscale の設定に委ねます。

通常の server 設定では `listen_address = "100.94.101.24"` のように IPv4 アドレスを指定できます。省略時は `127.0.0.1` です。指定できるのは `127.0.0.1` と `100.64.0.0/10` のみです。Windows テンプレートの `-Tailscale` は上記の固定アドレス用です。
