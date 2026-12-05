# Windows + WSL で fuzukue を dogfood する

Windows 上で `fuzukue-client` と `fuzukue-server`、Ubuntu-26.04 上で Toryo を動かします。サーバーは既存の WSL stdio ブリッジで Toryo に接続します。Git、Cargo、Bubblewrap は WSL 側のものを使います。受付と作業担当のモデルは、各 OS のサインイン済み Codex プロファイルを使います。

## 起動と停止

Windows のエクスプローラーで `%LOCALAPPDATA%\Fuzukue-Dogfood` を開き、`Start-Dogfood.cmd` を起動します。起動用コンソールがサーバーと Toryo を監視します。クライアントを閉じても作業は続きます。停止するときは同じフォルダーの `Stop-Dogfood.cmd` を起動します。再起動後、左の一覧から同じスレッドを開けます。停止すると実行中の Toryo の作業が中断されるため、通常は作業が終わってから停止します。

クライアントだけ開き直す場合は、Windows PowerShell で次を実行します。

```powershell
& "$env:LOCALAPPDATA\Fuzukue-Dogfood\bin\fuzukue-client.exe" 127.0.0.1:49964
```

- Windows の `Fuzukue-Dogfood\server` に会話履歴と、任意の `AGENTS.md`、`front\AGENTS.md`、`command\AGENTS.md`、`skills` を置けます。起動時に `config.toml` を生成します。
- WSL の `~/.local/state/fuzukue-dogfood/toryo` にワークスペース、ジョブ、統合キュー、テストログとビルドキャッシュが残ります。
- 作業対象は `~/fuzukue-dogfood` の専用 clone です。Toryo はチェックアウト中の `dogfood-work` を入力にし、`dogfood` へ昇格します。
- 起動に失敗した場合は Windows 側の `server.err` と `toryo.err` を確認します。モデルを指定する場合は PowerShell で `dogfood-windows.ps1 -Model MODEL_ID` を起動します。

## 作業と昇格

クライアントでスレッドを作成し、変更内容と期待するテストを伝えます。作業担当には、編集後に Toryo の `run_tests` を呼ぶよう指定します。既定のコマンドは `cargo test --locked --offline -p fuzukue-i18n supported_tags_and_plural_rules` です。変更する場合は停止してから WSL 側の `~/.local/state/fuzukue-dogfood/project-test.json` の `argv` とミリ秒単位の `timeout` を更新します。テスト環境はネットワークを使わず、専用の Cargo キャッシュを使います。新しい依存関係を使うテストには、その依存関係が WSL の Cargo キャッシュに揃っている必要があります。

テストが通り、差分を取り込むと決めたら、クライアントの **Get result** を開いて `job.job` のジョブ ID を確認し、起動中に WSL で次を実行します。

```bash
bash ~/fuzukue-dogfood-setup/scripts/dogfood-wsl.sh promote JOB_ID
```

Toryo が試行マージを作り、設定したテストを再実行して `dogfood` を進めます。コマンドが続けて `dogfood-work` を fast-forward するので、次の作業には昇格後の内容が入ります。プロジェクトの編集作業が終わってから昇格し、クローンの作業ツリーはクリーンに保ちます。失敗したジョブは昇格コマンドに渡さず、クライアントから結果を確認します。統合キューの先頭が失敗や競合で止まった場合は、Toryo のキューを解決してから次を昇格します。

本流へ取り込みたい変更は、普段の統合作業用 worktree からローカルに取得してレビューします。Toryo が作ったマージコミットは第一親との差分にその作業で入った変更がまとまっています。

```bash
git fetch ~/fuzukue-dogfood dogfood
git log --first-parent --oneline FETCH_HEAD
git diff MERGE_COMMIT^1 MERGE_COMMIT
git cherry-pick --no-commit -m 1 MERGE_COMMIT
git commit
```

## バイナリの更新

停止後、更新したいコミットをビルドします。Linux ではセットアップ worktree で既存のワーカービルドを実行し、Toryo の実行用ディレクトリへコピーします。

```bash
state="$HOME/.local/state/fuzukue-dogfood"
mkdir -p "$state/tmp" "$state/bin"
TMPDIR="$state/tmp" TMP="$state/tmp" TEMP="$state/tmp" \
  FUZUKUE_WORKER_TARGET_DIR="$state/build-linux" \
  bash scripts/worker-cargo.sh build --locked -p toryo-core --bins
cp "$state/build-linux/debug/"{toryo,toryo-server} "$state/bin/"
```

Windows ではビルドツールがある環境で、対象コミットを Windows のローカルドライブ上の新しい作業ディレクトリに展開します。`build-dogfood-windows.ps1 -Source DIRECTORY` を実行すると、専用ターゲットでサーバー、クライアントの順にビルドし、`%LOCALAPPDATA%\Fuzukue-Dogfood\bin` にコピーします。デバッグビルドでは GPUI が起動時にシェーダーをコンパイルするため、展開先の `vendor/gpui-pre-windows/src/shaders.hlsl` と `alpha_correction.hlsl` を元のパスに残します。このマシンの展開先は `%LOCALAPPDATA%\Fuzukue-Dogfood\source` です。他の展開ファイルはビルド後に削除できます。クライアントの起動エラーは Windows 側の `client.err` に記録されます。起動スクリプトを更新した場合は `dogfood-windows.ps1` と二つの `.cmd` も同フォルダーへコピーします。
