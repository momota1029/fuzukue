---
name: fuzukue-development
description: fuzukue 本体を開発・検査するときや、このリポジトリの GitHub Actions 成果物から特定端末の更新を準備するときに使う。別のプロジェクトの開発には適用しない。
---

# fuzukue を開発する

［対話］で指定した最初の作業先がカレントディレクトリになる。複数ある場合は fuzukue のルートを確認してから以下を実行する。
画面を開いている端末と Codex を実行するサーバーは別の場合がある。Windows の変更は Windows ビルドで、WSL の変更は Linux ビルドで確認し、実行していない環境を明記する。

## 変更を確かめる

- ルートの Cargo は通信・対話・サーバーを扱う。GPUI のクライアントは別の Cargo.lock を持つ。両方で一つの作業用出力先を使う。
- Linux での対話と開発の確認例。環境変数と書体の場所は [起動手順](../../docs/experiments/fuzukue-v3.md) を参照する。作業中は同じシェルで出力先を再利用する。

```sh
export FUZUKUE_WORKER_TARGET_DIR="$(mktemp -d)"
bash scripts/worker-cargo.sh build --locked -p fuzukue-v3-server
server="$FUZUKUE_WORKER_TARGET_DIR/debug/fuzukue-v3-server"
python3 -B scripts/test-v3-development.py "$server"
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-v3-client
```

- 実際の Codex CLI を使える Linux 環境では `python3 -B scripts/test-v3-codex-mcp.py "$server"` でローカルの模擬モデルから一時フォルダに書き込めることを検査できる。
- UI は [画面検査](../../docs/headless.md) に沿って確認する。既存の開発履歴には `V3_SHOT_DEVELOPMENT=1`、手元のアプリの編集と PR の下書きには `V3_SHOT_DEVELOPMENT=local` を使う。検査後はルートの AGENTS.md に従って今回の出力先を片付ける。

## Actions から更新を準備する

更新対象の端末、OS、リポジトリ、コミットを確認する。push、Actions の起動、導入、Release 公開は個別に依頼された範囲で行う。
従来の開発モードの通信は既定で有効だが、サーバーの起動環境（`FUZUKUE_DEVELOPMENT_NETWORK=0` など）によって制限される。workspace-write ではインストール先に書き込めない場合もある。その場合は端末側で実行するコマンドと対象コミットを示す。

1. [v3-demo.yml](../../.github/workflows/v3-demo.yml) の YULANG_REV と対象環境を確認する。新規ビルドを依頼されたら、対象コミットのリモートブランチに対して `gh workflow run v3-demo.yml --ref "$branch"` を使う。
2. `gh run list --workflow v3-demo.yml --commit "$sha" --json databaseId,headSha,headBranch,event,conclusion` で候補を絞る。期待したリポジトリ・ブランチ・コミットの成功した run を選び、対象 OS のジョブが成功したことを `gh run view "$run"` で確かめる。
3. `gh run download "$run" --name "$artifact" --dir "$stage"` で空の作業用ディレクトリへ取得する。Windows と同梱 WSL は `preview-windows-wsl`、Apple Silicon は `preview-macos-26`、Intel Mac は `preview-macos-26-intel`。単独の WSL 配布物の作成は [prepare-v3.py](../../scripts/release/prepare-v3.py) を参照する。
4. 実行中のクライアントや作業中のサーバーは上書きせず、終了後の切り替え手順を示す。Windows は展開先の Fuzukue-v3/Install.ps1、Mac は同梱の .app を使う。既存の原稿・プロファイル・接続設定を維持する。更新後は接続と対話の復元を確かめる。
