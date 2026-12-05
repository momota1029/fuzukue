# dot 監督を新スタックへ移す

対象は Windows の fuzukue-client/server と Windows・WSL の Toryo。Git 監視と統合 push は独立した `fuzukue-git-watch` が担当する。委譲は Toryo の登録済み clone を使用する。

| 要件 | 状態 | 根拠・残る条件 |
| --- | --- | --- |
| 番号付きのサイクル報告と質問ノート | 有 | Git 監視が新着のパス・番号・コミットを届け、点検ごとに新着をまとめて監督スレッドの受付を起こす。 |
| ハートビートの途絶・復帰 | 有 | ファイル内の時刻を閾値と比較する。途絶の継続中は一度だけ通知する。 |
| 監視の再起動・引き継ぎ・停止 | 有 | チェックポイントと待機中の通知を SQLite に保存する。ソースごとに開始番号を指定でき、設定から一時停止・削除できる。 |
| モデル・推論 effort を選んで委譲 | 有 | 監督の依頼でジョブごとのモデルと effort を指定できる。省略時はルートの `project_model` と `project_effort` を使う。 |
| 監査と次の指示を並行実行 | 有 | 二件を子スレッドとして同時に受け付け、Toryo の空きスロットで実行する。監督スレッドに二件の報告と結果リンクが届く。実行中の承認や質問は該当の子スレッドで回答する。隔離スタックでは Codex のプロトコルフィクスチャで、異なるモデル・effort の二件が重なって実行され、結果の回収と二件の中止ができることを確認した。 |
| Toryo で Lean 4.35.0 の約 40 分のビルド | 一部 | 所有者指定の `[toryo.test]` / `run_tests` にミリ秒のタイムアウトを設定できる（例 `3600000`）。Codex の MCP 上限はその秒数に 600 秒を加えた値。受付のモデルターンは 300 秒、Toryo のイベント購読は完了まで継続する。隔離スタックで 1 時間のテスト設定が Codex の MCP 上限 4,200 秒として渡ることを確認した。実行ホストで Lean 4.35.0・依存物・キャッシュ・長時間実行の確認が必要。 |
| 監査 clone・probe をジョブの掃除後も保持 | 有 | 隔離 Toryo の永続 clone に保存した probe と記録を、ジョブの掃除・再起動後に別ジョブから読み直した。 |
| 非公開 GitHub リモートから fetch | 有 | WSL の監査専用 clone でホストの既存の Git 認証を使い、ジョブ前に専用 ref へ取得できることを確認した。動作手順は [WSL dogfood の起動と監査入力](#wsl-dogfood-の起動と監査入力) を参照。 |
| 統合 clone にローカル commit | 一部 | Toryo は変更された出力を Git コミットと `refs/toryo/jobs/…` に保存する。Get result の `git_result` から SHA と ref を確認できる。統合ブランチへの取り込みは担当者が既存の Toryo 統合キューかローカル Git で行う。Toryo のライフサイクルテストで、管理下のジョブデータを削除したあとも、公開 ref と統合済みのローカルブランチが残ることを確認した。 |
| 承認カードを受けて一つのブランチへ push | 有 | `git_watch` の MCP ツール `push` が送信範囲を提示し、同じ呼び出しで利用者の判断を待つ。承認時に先端が変わっていれば拒否する。 |
| ジョブの取り消し | 有 | クライアントの中止操作をサーバーが Toryo のキャンセルに伝える。 |
| `AGENTS.md` による話し方 | 有 | サーバーホームの `AGENTS.md` と `front/AGENTS.md`、`command/AGENTS.md` が対応する役に適用される。 |

既存の設定・権限は [サーバー](design/fuzukue-server.md) と [Toryo CLI](toryo-cli.md) を参照。

## Git 監視の設定

Windows の dogfood では、永続 clone とその clone に使う Git 認証がある Windows 上で、
`dogfood-windows.ps1 -EnableGitWatch` により監視を起動する。停止時は launcher が watcher も止める。
状態は dogfood root の `git-watch/watch.sqlite3` に保存する。旧サーバー設定に `[[watch]]` や
`[integration]` があれば、更新時に削除して watcher 側へ設定する。Windows 側の clone は既存の
Git 認証で読み取れるものを使う。clone と認証が WSL にある構成では、同じホスト上の
watcher を使い、接続先サーバーのループバックへ届く構成で運用する。

launcher が設定する `[desk.mcp_servers.git_watch]` は、`command` に watcher の実行ファイルを、
`args` に `mcp --state <状態ディレクトリ>` を指定する。別の起動環境で使う場合は
`fuzukue-git-watch run --state <状態ディレクトリ> --port <サーバーのポート>` を起動する。
サーバーには、既存のループバック JSON Lines 接続で `external_event` と
`thread_id`、`idempotency_key`、`text` を送る。保存したイベントは
`external_event_accepted` を返す。キーはスレッド内で一意とし、同じキーと本文の再送を受け付ける。

デスクに `watch_configure` を依頼し、既存スレッドの ID（`list_threads` の `threads[].id`）
を指定する。以下は架空のツール引数。

~~~json
{
  "name": "dot-example",
  "thread": "thread-EXAMPLE",
  "repo": "C:\\repos\\dot-watch",
  "remote": "origin",
  "branch": "work/example",
  "interval_seconds": 60,
  "files": [
    {"glob": "reports/cycle-*.md", "last_seen": 42},
    {"regex": "^questions/\\d{4}-\\d{2}-\\d{2}-c(\\d+)-.*\\.md$", "last_seen": 40}
  ],
  "heartbeat": {"file": "status/heartbeat.md", "stale_minutes": 25}
}
~~~

- `remote` の既定は `origin`。点検間隔の既定は 60 秒、最短は 15 秒。
- `glob` の一つの `*` または `regex` の一つの捕捉グループを番号として読む。
  `last_seen` 以下は初回に通知しない。省略したソースは初回に現状を記録する。
  保存後はソースごとの最大番号から進み、直近と同じ番号の新しい質問パスも拾う。
- `updated` または `heartbeat_utc` は RFC 3339。 `status: completed` は途絶の対象外。
  初回から閾値を超えていれば通知する。既知の時刻はファイルが一時的に欠けても保持する。
- Git は専用の `refs/fuzukue/git-watch/<name>/head` に指定ブランチを取得する。点検結果は
  `watch_status` で確認できる。番号付きファイルの追加後に削除があっても前回取得以降の履歴から拾う。
- watcher はサーバーが受理するまで同じキーで送信を再試行する。受理済みイベントはスレッドに
  実行中のターンがあれば待機し、両プロセスを再起動してもキーごとに一度だけターンを起こす。
- `watch_pause` で点検と未送信イベントの配信を止める。`watch_delete` は監視の状態と
  未送信イベントを削除する。受理済みイベントと取得した Git ref は残る。
  監視先やスレッドを変える場合は別の名前を使う。

## 並行委譲と監査結果の保存

監督スレッドで、独立した二件の作業とそれぞれの workspace、モデル、effort を指定する。同じ workspace を使う場合は Toryo のスロットを二つ以上確保する。子スレッドの判断待ちは一覧から開ける。監督スレッドで中止すると、実行中の子ジョブにも中止を送る。Claude Code を使うルートには `project_adapter = "claude"` と対応する `project_model` を設定する。Toryo が返すテスト結果を使って、Codex と Claude Code の両方で変更後のテスト通過を確認する。

監査用 clone と統合 clone は Toryo の管理ディレクトリの外に置く。ジョブの掃除後も必要な probe とログは、保存対象のファイルとしてジョブの出力に含め、公開された Git ref から永続 clone のローカルブランチへ取り込む。テストに通った実装の取り込みは [Toryo のローカル統合](toryo-development.md#キューで検証して反映する) を利用できる。ジョブのログや作業コピーの寿命は Toryo の保存期間に従う。

## 統合 push

watcher の状態ディレクトリにある `config.toml` に、同じホストの統合 clone と一つの送信先を設定する。
下は架空のローカル検証例。

~~~toml
[integration]
repo = 'C:\repos\dot-integration'
destination = 'C:\repos\example-remote.git'
branch = "integration"
~~~

送信先には Git URL または bare remote の絶対パスを設定する。統合 clone で最新の先端を取り込み、
完全なコミット SHA をデスクに伝えて `git_watch` の `push` ツールを依頼する。
launcher は `[desk.mcp_servers.git_watch.tools.push]` の `approval_mode = "approve"` を設定し、
`push` 自体の承認カードを使う。MCP の承認カードにブランチと `現在のSHA..送信するSHA` が出る。承認するとその範囲だけを
fast-forward する。承認待ちに先端が進んだ場合は、更新した範囲で依頼し直す。

## 隔離環境での検証

- Linux / WSL でローカル bare remote に架空の報告を追加した。サーバー停止中に watcher が
  通知を保存し、watcher とサーバーを再起動したあとにサインイン済み Codex が一度だけ応答した。
  両方を再起動して同じキーを再送し、会話にターンが追加されないことも確認した。
- Linux の Xvfb で実際の GPUI クライアントから二件の MCP 承認を操作した。ブランチと SHA の範囲を
  カードで確認した。Decline では bare remote の先端が維持され、Approve では指定した SHA へ進んだ。
  承認待ちに先端が進むケースの拒否は watcher の Git テストで確認した。
- Windows ローカルのソースから server、client、watcher、Toryo をネイティブにビルドした。
  Windows の bare remote を使い、watcher が新着を届け、サインイン済みの Windows Codex が
  応答し、Windows クライアントが同じ隔離サーバーに接続することを確認した。launcher での
  watcher の起動と停止も隔離環境で確認した。
- Toryo の合成ジョブでは、テスト通過後にローカル統合し、管理下のジョブデータを削除しても
  登録 clone に公開 ref と統合ブランチが残ることを再確認した。
- WSL の隔離 Toryo で非公開 origin から検証専用 clone を取得し、push 先を無効化した。既存の
  Lake 出力を専用キャッシュへコピーし、`lake --rehash build --wfail` と厳格な Lean 監査を
  実行した。コピー元は変更せず、Lake が入力と出力のトレースを検証する。キャッシュ投入後の
  最初の実行は 3 分 30.5 秒、続く温かいキャッシュでの実行は 3 分 28.0 秒で成功した。
  両方とも再ビルドはなく、実行中の検証の中止も確認した。ジョブデータの掃除とサービス再起動の
  あと、別ジョブから永続 clone の probe と記録を読み直した。
- この検証では専用 Toryo の `TORYO_RUST_TOOLCHAIN` に既存の Lean ツールチェーンを渡し、
  `/build/cache` の Lake 出力を永続化した。通常の Rust 用設定との併用と、再登録時の workspace ID に
  対応するキャッシュの再接続は当時未整備だった。異なる入力や toolchain は Lake が必要な部分を再構築する。
- 後続の検証では、同じ隔離 Toryo の共有ビルドで Rust のテストと Lean 4.35.0 をそれぞれの
  ツールチェーンで実行した。旧 ID 名の Lake キャッシュを下記の手順で移し、監査 clone を
  登録し直した後も、別の workspace ID から同じキャッシュを参照できた。
- 非公開 origin から二つのブランチを専用 ref に取得し、通常のローカルブランチとリモート追跡 ref の
  SHA が維持されることを確認した。取得した SHA の厳格な Lean 監査はジョブの投入から結果保存まで
  3 分 44.4 秒で成功した。Lake の再ビルドは 0 件で、監査に現れた公理は許可済みのものだけだった。

## WSL dogfood の起動と監査入力

旧監督から切り替えるときは、先に旧監視を止め、旧監督の書き込みと承認待ちが残っていないことを
確認する。切り替え後は既存の Rust workspace に加え、WSL の Toryo に監査専用の永続 clone を登録する。
`dogfood-windows.ps1` が起動時に生成するサーバー設定に、既存の `wsl` と同じ `distro`、`user`、
`bridge`、`socket`、`owner_key_file` を使う監査用の `[[toryo]]` ルートを追加する。
`name = "wsl-audit"`、`host = "dogfood-wsl-audit"` のように、それぞれ固有の値を指定し、
`project_workspace` に監査 clone の登録 ID を設定する。
再登録で ID が変わった場合はルートの ID も更新する。
Rust 用のルートとテスト設定は [dogfood の設定](dogfood-windows-wsl.md#ワークスペースを選んで作業する) に従う。

Toryo の起動環境で `TORYO_RUST_TOOLCHAIN` に既存の Rust sysroot、`TORYO_LEAN_TOOLCHAIN` に
監査対象の `lean/lean-toolchain` と一致するインストール済みツールチェーンのディレクトリを指定する。
`dogfood-wsl.sh` は Rust sysroot を設定する。Windows launcher から起動する場合は `-WslScript` に、
`TORYO_LEAN_TOOLCHAIN` を export してから `dogfood-wsl.sh "$@"` を exec する WSL 上のラッパーを
指定できる。共有ビルドでは両方の `bin` が PATH に入る。監査ルートは `writable = true` とし、
`[toryo.test]` で共有ビルドの作業コピーから Lake の永続キャッシュへリンクする。
以下のタイムアウトは初回のビルドも含めて 1 時間とする例。

~~~toml
[toryo.test]
timeout = 3600000
argv = ["sh", "-eu", "-c", '''
cd lean
mkdir -p .lake "$XDG_CACHE_HOME/lean-build"
ln -s "$XDG_CACHE_HOME/lean-build" .lake/build
lake --rehash build --wfail
lake env lean -j 1 --trust=0 -DwarningAsError=true Audit.lean
''']
~~~

共有キャッシュは登録時に正規化した clone の絶対パスの SHA-256 で選ぶ。同じパスで再登録しても
キャッシュは再利用される。既存の ID 名のキャッシュを引き継ぐ場合は、Toryo の停止中に一度だけ
対応するディレクトリを移す。移動先がすでに存在する場合は、どちらのキャッシュを使うか先に確認する。
以下の `repo` は登録した clone、`management` は Toryo の管理ディレクトリ、`old_workspace` は旧登録 ID。

~~~bash
repo_hash=$(realpath --zero -- "$repo" | tr -d '\000' | sha256sum)
new_cache="$management/build-cache/repo-${repo_hash%% *}"
test ! -e "$new_cache" &&
  mv -T -- "$management/build-cache/$old_workspace" "$new_cache"
~~~

監査ジョブの受付前に、WSL のホスト上で監査専用 clone の `origin` から取得する。
Git は起動ユーザーの既存の認証を使用し、認証情報はホストに留まる。
`base_branch` と `work_branch` は監督が読み取るリモートのブランチ名。

~~~bash
GIT_TERMINAL_PROMPT=0 git -C "$repo" fetch --no-tags --no-write-fetch-head \
  --no-recurse-submodules --no-auto-maintenance --refmap= origin \
  "+refs/heads/$base_branch:refs/fuzukue/supervision/$base_branch" \
  "+refs/heads/$work_branch:refs/fuzukue/supervision/$work_branch"
~~~

取得先は `refs/fuzukue/supervision/` 配下に限る。fetch に成功したら、監査対象の専用 ref を
`git rev-parse` でコミット SHA に固定し、空き状態の監査専用 clone で `git switch --detach "$sha"`
してから Toryo に観測させる。ジョブの入力コミットがその SHA と一致することを確認する。
取得に失敗したときはジョブを受け付けず、次の取得結果を待つ。監査に使った SHA を結果と一緒に保存する。

## 切り替え前の実機確認

1. Windows の監視用 clone で非公開リモートへの認証済み fetch を確認し、取得した入力を Toryo へ渡す。実運用の永続監査 clone に probe とログを保存し、ジョブの掃除後に次のジョブから再取得する。
2. 監督ターンから同時に二件を依頼し、子スレッドの判断、親スレッドの結果、実行中の中止を確認する。Lean 4.35.0 の約 40 分のビルドは実測が必要。
3. Windows クライアントで承認カードの範囲を確認し、隔離リモートで Approve と Decline を操作する。サインイン済み Claude Code でネイティブな質問・承認を確認する。

## 切り替えチェックリスト

- [x] 認証済み fetch、厳格な Lean 検証、永続データと中止・再起動を隔離環境で確かめる。
- [ ] 旧監督の進行中の仕事、承認待ち、ローカルコミットと、報告・質問の最終処理番号を引き継ぐ。
- [ ] 旧監視を停止し、旧監督が指示と統合ブランチを書かない状態を確認する。
- [ ] 新監督に監視を設定し、引き継いだ番号以降の新着と再起動後の動作を確認する。
- [ ] 統合担当を一人に限定し、push はユーザーの依頼と使用するツールの権限・承認手順に従う。
