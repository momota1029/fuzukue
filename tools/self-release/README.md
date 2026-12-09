# 開発用の自己ビルド

通常権限の PowerShell から `scripts/install-self-update-windows.ps1 -RequireCommit FULL_SHA` を実行すると、ローカルの dogfood feed と Windows / WSL の導入先を作成し、スタートメニューに **Fuzukue Self Update** を登録する。既存環境の Windows ブートストラップを更新する場合も、このコマンドを使う。初回のリリースは一時起動した Windows と WSL の Toryo に投入する。以後は管理起動に含まれる両方の Toryo を使う。Windows の Git for Windows（Git Bash を含む）、Codex CLI、Rust、MSVC / SDK、両 OS の Cargo オフラインキャッシュ、WSL の `python3`・`jq`・Bubblewrap が必要。

利用者が fuzukue の会話で「更新して」と依頼したときは、導入時に置いた個人用 skill が WSL ホストから自己ビルドを開始する。公開するコミットを合意し、40 桁の小文字 SHA を指定する。WSL リポジトリの `origin` にある `main` の先端と、受付時および署名済みポインター更新の直前に照合する。

```bash
scripts/self-update.sh --require-commit FULL_SHA --wait
```

Windows のソースは既定で `$env:USERPROFILE\fuzukue`、WSL は `~/fuzukue`。コマンドは同じ SHA のコミットツリーを両 OS の Toryo で個別に固定する。片方にオブジェクトがなければ、もう片方から取得する。両方のブランチと作業ツリーはそのまま使える。Windows の導入先は既定で `%LOCALAPPDATA%\fuzukue`。[既存の dogfood 版を移す手順](../../docs/self-update-reenrollment.md)を参照。Windows は所有者が選んだ unelevated Codex サンドボックス、WSL は Bubblewrap のビルド領域を使う。各 Toryo のキュー、実行枠、ログ、キャンセル、成果物保存を使う。WSL ホストの一回限りの仲介プロセスが両ジョブを投入し、コマンドは両ジョブの終了後に実行 ID とジョブ ID を出す。起動元は `--wait` の終了まで維持する。起動元が先に終了すると Windows の送信役が標準入力の EOF を検出し、ジョブが取り消されることがある。Toryo の作業コピーから呼んだ場合は、同じ実行枠の子ジョブを待つ前に終了する。

進捗や結果は会話から尋ねるか、WSL ホストで `scripts/self-update.sh --status RUN_ID` を実行して確認する。実行 ID を省略すると最新の実行を表示する。ログと結果は `target/self-update/runs/` に残る。両 OS で新しいビルド出力領域を使う。コーディネーターは Toryo の入力・出力スナップショット、両 OS のビルド ID、パッケージのマニフェストと成果物のハッシュを確認する。単体のパッケージ化コマンドで作った成果物はローカルの検査に使える。

公開前に、両方の固定 feed に配置したリリースを、登録済みの公開鍵、署名、マニフェストと成果物の SHA-256 で検証する。ポインター更新後に両方を読み戻す。更新の途中で停止した場合は、同じ SHA を指定して再実行すると、保存した署名済み候補を使って同じリリースとシーケンスへ揃える。両方の公開が完了したら、クライアント上部の **再起動して更新** で稼働中のスタックに適用する。

この PC の Windows 版 Tailscale が稼働していれば、別の PC から従来の `100.94.101.24:49964` に接続できる。ローカルクライアントは `127.0.0.1:49964` を使用する。別 PC のクライアントをボタンで更新するには、Windows 導入先の `remote-client` に作られるアーカイブをその PC の専用フォルダーに展開し、同梱のクライアントを起動する。
