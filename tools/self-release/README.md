# 開発用の自己ビルド

`scripts/install-self-update-windows.ps1` を通常権限の PowerShell から実行すると、ローカルの dogfood feed と Windows / WSL の導入先を作成し、スタートメニューに **Fuzukue Self Update** を登録する。初回のリリースは一時起動した Windows と WSL の Toryo に投入する。以後は管理起動に含まれる両方の Toryo を使う。Windows の Git for Windows（Git Bash を含む）、Codex CLI、Rust、MSVC / SDK、両 OS の Cargo オフラインキャッシュ、WSL の `python3`・`jq`・Bubblewrap が必要。

利用者が fuzukue の会話で「更新して」と依頼したときは、導入時にそのサーバーホームに置いた個人用 skill が、登録済みリポジトリで次のコマンドを実行する。対象の変更は登録ブランチへの統合と検証を済ませる。

```bash
scripts/self-update.sh
```

コマンドは Windows の専用 clone にリリース対象コミットを送り、両 OS の Toryo に固定したスナップショットの通常ビルドを投入する。Windows は所有者が選んだ unelevated Codex サンドボックス、WSL は Bubblewrap のビルド領域を使う。各 Toryo のキュー、実行枠、ログ、キャンセル、成果物保存を使う。WSL ホストの一回限りの仲介プロセスが両ジョブを投入し、コマンドは実行 ID と受付済みのジョブ ID を出して戻る。会話のターンが終わった後も、仲介プロセスは両ジョブの結果回収と署名を続ける。Toryo の作業コピーから呼んだ場合は、同じ実行枠の子ジョブを待つ前に終了する。

進捗や結果は会話から尋ねるか、WSL ホストで `scripts/self-update.sh --status RUN_ID` を実行して確認する。実行 ID を省略すると最新の実行を表示する。ログと結果は `target/self-update/runs/` に残る。両 OS のビルド ID を検証し、WSL に置いた dogfood 専用鍵でローカル feed に署名する。クライアント上部の **再起動して更新** で稼働中のスタックに適用する。

この PC の Windows 版 Tailscale が稼働していれば、別の PC から従来の `100.94.101.24:49964` に接続できる。ローカルクライアントは `127.0.0.1:49964` を使用する。別 PC のクライアントをボタンで更新するには、Windows 導入先の `remote-client` に作られるアーカイブをその PC の専用フォルダーに展開し、同梱のクライアントを起動する。
