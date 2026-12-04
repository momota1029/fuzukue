# Toryo で実装・テスト・ローカル統合を行う

Linux / WSL で、登録済みの Git リポジトリにあるローカルブランチを統合先にします。たとえば `git branch integration HEAD` で専用の統合先を作れます。Toryo はチェックアウト中のブランチへの反映を保留します。

サーバーの起動、owner key の渡し方、CLI の形式は [Toryo CLI](toryo-cli.md) を参照してください。以下は `toryo <socket> - agent` に渡す JSON の例です。各行は別の呼び出しです。先に `owner` の `register_workspace`、`open_workspace`、`observe_workspace` を実行し、応答の workspace ID と snapshot ID を使います。

## ジョブを提出する

```json
{"op":"develop","request":"impl-1","input":{"workspace":"WORKSPACE","snapshot":"SNAPSHOT","adapter":"codex","model":"gpt-6.2-sol","instruction":"パーサーが空行を受け付けるように修正し、テストを実行する。","permissions":{"mode":"Writable"}},"test":{"argv":["cargo","test","--offline"],"timeout":120000}}
```

`develop` は省略可能な `skills` フィールドも受け取ります。形式は [Toryo CLI](toryo-cli.md) の `submit_with_skills` と同じ `{"skills":[...]}` で、本文と SHA-256 を固定します。同じ request ID でスキルまたはテストを変更すると競合になります。`develop` の MCP は組み込みテスト専用なので、外部の `connection` や `input.mcp_tools` は指定できません。スキルを使う場合は上の JSON に次のフィールドを追加します。`content_sha256` は `content` の UTF-8 バイト列の SHA-256 です。

```json
"skills": {"skills": [{"extension_id":"EXTENSION", "distribution_version":"VERSION", "distribution_digest":"DISTRIBUTION_DIGEST", "element_id":"SKILL", "content":"SKILL_TEXT", "content_sha256":"CONTENT_SHA256"}]}
```

提出者がジョブごとにテストの引数列とミリ秒単位のタイムアウトを指定します。Codex は引数なしの MCP ツール `run_tests` でそのコマンドを起動できます。サーバーは共有ビルドの順番が来たら実装中のファイルを複製し、コピーのルートで実行します。明示的な `SharedBuild` コマンドと統合テストも同じ実行枠を使います。専用の MCP 接続に owner key は渡しません。

Linux ランナーはリポジトリごとに `CARGO_TARGET_DIR`、`CARGO_HOME`、`XDG_CACHE_HOME` を管理ディレクトリの `build-cache` 配下に保持します。rustup の既存ツールチェーンを使う場合は、サーバーの起動環境で `TORYO_RUST_TOOLCHAIN="$(rustc --print sysroot)"` を設定します。オフラインで外部クレートを使うプロジェクトには、依存パッケージを用意したキャッシュまたは vendoring が必要です。

```jsonl
{"op":"result","job":"JOB"}
{"op":"git_result","job":"JOB"}
```

成功した書き込みジョブにはコミット ID と `refs/toryo/jobs/…` が付きます。`git show <ref>` で変更を確認できます。親は観測時の HEAD で、成果には入力時点の対象ファイルの未コミット変更も含まれます。Git の index はジョブ専用です。

## キューで検証して反映する

```jsonl
{"op":"enqueue","job":"JOB","target":"integration","test":{"argv":["cargo","test","--offline"],"timeout":120000}}
{"op":"integrate_next","workspace":"WORKSPACE","target":"integration"}
{"op":"queue","workspace":"WORKSPACE","target":"integration"}
```

`enqueue` は結果を登録します。`integrate_next` は先頭の未完了項目を 1 件処理します。所有者が指定した統合テストに通ると、その試行コミットの ID を使ってローカルの統合先を fast-forward します。検証中に先端が動いた場合は `pending` が返り、次の呼び出しで新しい先端を検証します。チェックアウト中の場合は対象を解放して再度呼び出します。試行の ref、テスト結果、ログの場所は `attempts` に残ります。

`conflict` または `failed` の項目は、次の呼び出しでマージ役に渡せます。

```jsonl
{"op":"repair","item":"INTEGRATION_ITEM"}
{"op":"result","job":"REPAIR_JOB"}
{"op":"integrate_next","workspace":"WORKSPACE","target":"integration"}
```

`repair_job` がマージ役のジョブ ID です。マージ役は失敗した試行のコピーで作業し、同じ共有テストを呼び出せます。修正後はキューが現在の統合先で改めてテストします。大きな変更が必要な場合や再検証に失敗した場合は `returned` になります。実装役には `message`、試行のログ、元のジョブ ID を渡せます。

## 使い捨てリポジトリで試す

認証済み Codex、Bubblewrap、Git の `merge-tree --write-tree`、Rust が利用できる環境で実行します。スクリプトはスキル付き `develop` と組み込み MCP を検証します。末尾に `--single` を付けると 1 件の提出とキューへの反映だけを試します。以下のスクリプトは実際のモデルを呼び出します。実行後も出力されたディレクトリに使い捨てリポジトリとログが残ります。

```bash
toryo_scratch=$(mktemp -d /var/tmp/toryo-dev.XXXXXXXX)
toryo_git_dir=$(git rev-parse --path-format=absolute --git-common-dir)
toryo_bins="${toryo_git_dir%/.git}/target/worker-shared/debug"
TMPDIR="$toryo_scratch" bash scripts/worker-cargo.sh build -q -p toryo-core --bins
python3 scripts/toryo-development-smoke.py "$toryo_scratch" "$toryo_bins" gpt-6.2-sol
```
