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

応対役の `delegate` では `test.timeout_ms` にミリ秒を指定します。600 秒（10 分）なら `600000` です。従来の `test.timeout` もミリ秒のまま受け付けます。両方を同時には指定できません。保存済みジョブ、プロジェクト設定、Toryo の `develop` と統合テストでは従来どおり `test.timeout` を使い、`600` は 0.6 秒を意味します。

Linux では Bubblewrap の起動ゲートを開いた後、単調時計でコマンドの実行時間を測ります。Codex が MCP の応答を待つ上限は別に設定され、実行上限を秒に切り捨てた値に 600 秒を加えます。実行上限が 600 秒なら、応答待ちは 1200 秒です。

`run_tests` の応答と `result.json` の `timing` には、実行上限 `timeout_ms`、共有枠の取得時間 `queue_ms`、ソースの複製と記録にかかった `source_copy_ms`、実行時間 `command_ms`、準備と終了処理も含む合計 `total_ms` を記録します。コマンドが開始されなかった場合や実行時間を取得できない環境では `command_ms` を省略します。`started` と `finished` は準備を含む全体の時刻（Unix ミリ秒）です。古い記録には `timing` がありません。

共有ビルドには、管理ディレクトリ内の `build-copies/copy-…` に個別の出力先を用意します。入力を複製するときは `target`、`node_modules`、`.lake`、`.toryo-latex` と `.aux`、`.fls`、`.fdb_latexmk`、`.synctex.gz` を除外します。

| ツール | 出力先 |
| --- | --- |
| Rust | `CARGO_TARGET_DIR` |
| Node | 各 `package.json` と同じ階層の `node_modules` |
| Lean | 各 Lake プロジェクトの `.lake` |
| LaTeX | 実行ディレクトリの `.toryo-latex`。`latexmk` と主要 TeX エンジンを直接起動するときは出力先のオプションを補います。スクリプトから起動するときは `TORYO_LATEX_OUTPUT_DIR` を使えます。明示の出力先が指定されていればその指定を優先します。 |

Linux の設定済みテストでは、ワークスペースごとに `build-cache` に保持する Cargo の依存キャッシュを `/cargo-home`、ビルド先を `/build/target` にマウントします。`CARGO_TARGET_DIR` と `CARGO_BUILD_BUILD_DIR` はこのビルド先を指します。リリース用のキャッシュは別に管理します。再利用できる成果物は Cargo が判定し、複製したローカルクレートは再ビルドされることがあります。rustup の既存ツールチェーンを使う場合は、サーバーの起動環境で `TORYO_RUST_TOOLCHAIN="$(rustc --print sysroot)"` を設定します。オフラインで外部クレートを使うプロジェクトには、依存パッケージを用意したキャッシュまたは vendoring が必要です。

### macOS の設定済みテスト用に Cargo の依存ソースを用意する

macOS では、設定済みテストごとに Seatbelt の書き込み範囲内に専用の `HOME` と `CARGO_TARGET_DIR` を用意します。ホスト側の Cargo に依存物があっても、テストはその Cargo キャッシュを自動では使いません。オフラインの `run_tests` と統合テストには、運用者がワークスペースと `Cargo.lock` ごとに用意した vendor ディレクトリを使えます。

1. 対象のワークスペース直下で `toryo cache worker-path <管理ディレクトリ> "$PWD"` を実行し、表示された `target` の親ディレクトリを確認します。
2. `shasum -a 256 Cargo.lock` でロックファイルの SHA-256 を求めます。必要な crates.io と HTTPS Git の依存物を含む信頼済みの Cargo キャッシュがある環境で、同じロックファイルに対して `cargo vendor --locked --offline <準備用ディレクトリ>/vendor` を実行します。
3. 完成した `vendor` だけを、先ほど確認した親ディレクトリの `offline-cargo/<SHA-256>/vendor` に配置します。配置先には実ディレクトリを使い、信用できる依存ソースだけを置いてください。実行中に中身を書き換えず、準備済みのディレクトリを同じファイルシステムからまとめて移動します。Cargo home、個人の設定、認証ファイル、キャッシュへのリンクは入れません。

Toryo はロックファイルが一致したときに、依存ソースの置換設定をテスト専用の Cargo home に生成します。共有する vendor には Seatbelt の書き込み許可を追加しません。依存ソースを配置していない場合は、従来どおりの隔離環境で設定済みコマンドを実行します。依存不足は Cargo のテスト失敗として記録されます。テストコマンドには引き続き `--locked --offline` を指定します。Seatbelt の既存のホスト読み取り範囲は [API v0 の実行境界](design/toryo-core-api-v0.md#実行境界と承認) のとおりです。

機能の反映には、この変更を含む macOS の `toryo-server` のビルドと切り替えが必要です。専用のクライアント、fuzukue-server、ランチャーの変更はありません。切り替え後は、ロックファイルを更新するたびに対応する vendor を用意すれば次回のテストから使えます。

### 共有ビルドの実行枠

管理ディレクトリに `build-copies.toml` を置き、サーバーを再起動すると設定が反映されます。以下は既定値です。

```toml
max_output_dirs = 6
max_parallel_builds = 2
free_space_percent = 25
large_output_percent = 25
estimated_output_bytes = 8589934592
ttl_seconds = 259200
```

空き容量に `free_space_percent` を掛けて 1 コピー分の見込み容量で割り、切り捨てた値を `max_output_dirs` で制限します。出力先が 1 個以下の場合と、1 コピー分の見込み容量が空き容量の `large_output_percent` を超える場合は、実行を 1 件ずつにします。待機はサーバーログと、ジョブまたはテストのログディレクトリ内の `build-wait.log` に記録します。

使用済みの一時コピーはリネームで処理対象から外し、バックグラウンドで削除します。統合の試行コピーは反映直後に処理対象から外します。起動時と運転中に期限切れの放置コピーを調べます。未コミット変更があるコピーや、安全に比較できないコピーは保存し、該当ディレクトリの `cleanup-warning.log` とサーバーログに理由を残します。

```jsonl
{"op":"result","job":"JOB"}
{"op":"git_result","job":"JOB"}
```

成功した書き込みジョブにはコミット ID と `refs/toryo/jobs/…` が付きます。`git show <ref>` で変更を確認できます。親は観測時の HEAD で、成果には入力時点の対象ファイルの未コミット変更も含まれます。Git の index はジョブ専用です。

## テストと進捗報告の待ち時間を切り分ける

`timing.total_ms` は共有枠の取得前からランナーが結果を返すまでを測ります。MCP の受付待ち、結果の保存と返送、使用済みコピーのバックグラウンド削除は含みません。`run_tests` の呼び出し全体が長い場合は、まず `result.json` の開始・終了時刻と MCP の開始・終了時刻を比較します。Codex の出力にある `emittedAtMs` は送出側の時刻です。最後の出力から完了記録までの時間には、Toryo が出力を読み取って保存する時間も含まれます。

Toryo はエージェントから届いたイベントを管理ディレクトリの `native-events.jsonl` に追記し、同期してから購読者に通知します。進捗報告や状態変更に伴って `state.json` を保存するときに、追記分を取り込んでログを空にします。中断後は起動時にジョブごとのカーソルから未反映分を復元します。バックアップ時は停止した状態で両ファイルを一緒に保管します。追記ログを読めない旧版に戻す場合は、現行版で復元と正常終了を済ませ、追記ログが空であることを確かめます。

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
