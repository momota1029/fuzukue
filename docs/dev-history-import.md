# Windows dogfood の履歴を開発版用に選択する（#141 B / #145）

WSL2 で手動実行します。単体の `dev-history-import` はステージ作成まで、以下の #141 用スクリプトは確認後の配置までを行います。通常のインストールや起動からは呼びません。既存の Dev への追加・同期、Windows 版と WSL 版で同じ SQLite を開く運用には使えません。

## #141 B の実行手順（本人用）

**この会話も移行元のサーバー上にあります。手順を手元に保存し、以後は独立した端末で操作してください。** 旧版の入口・状態と WSL の従来版はそのまま残します。

1. 使っていた入口を確認します。`start-self-update-windows.ps1` が環境変数で `client-state` を指定する場合は `self-update`、ネイティブ起動で指定がなく `update-install/client-profile` を使っていた場合だけ `native` です。別の指定や不明な場合は中止します。両方ある場合も更新日時だけで決めません。
2. [Dev の手順](dev-self-build.md)で信頼する checkout とディストリビューションを確認し、`-WhatIf`、初回の `-NoLaunch` までに留めます。Dev はまだ開きません。全作業・更新の終了を待ち、旧版を正常終了し、自動起動・同期も休止します。Windows と各 WSL のクライアント、サーバー、Toryo、監督プロセスが終了したことを確認します。途中で再起動しないでください。
3. 停止後、`%LOCALAPPDATA%\fuzukue\server\config.toml` の `[[toryo]]` で `wsl` の `project_workspace` が Dev と同じプロジェクトを指し、`windows` が別にあることを確認します。下の `WORKSPACE_ID` をその ID に置き換えます。設定全文や鍵を共有しないでください。本人専用の WSL のホーム（ローカルの `/home` 配下）に十分な空きを確保し、同じ checkout のルートで実行します。Python 3.11 以上、オフラインビルド用キャッシュが必要です。

```bash
umask 077
cargo build --locked --offline -p fuzukue-server --features dev-history-import --bin dev-history-import &&
python3 -I scripts/dev-history-handoff.py "${CARGO_TARGET_DIR:-target}/debug/dev-history-import" \
  --launcher self-update --wsl-workspace 'WORKSPACE_ID'
```

4. 入口に合わせて候補の設定ファイル一覧と実際の使用先を照合し、相対パスを入力します。表示された `~/history-141-*` の場所を控えます。`backup` は停止中の DB・存在する WAL・全添付・選んだ表示設定だけの専用コピーです。設定はコピー内だけで `client-state` に揃えます。元 DB は開かず、コピー前後と配置前に SHA-256 を照合します。プロセス検査は Windows と現在の WSL の既知の名前が対象で、全書き手の排他保証はありません。
5. 下記の件数説明に沿って会話・添付・記憶・共有範囲・TODO・設定と除外件数を照合します。`pending_work=0`、`selected_unmapped` が windows の記憶件数と一致し、意図どおりなら `wsl=developer,windows=windows` を入力します。全項目と変換後の記憶 ID・範囲を検証した後、配置先を確認し `PLACE` で新規配置します。空入力で中止できます。成功表示後も起動は別操作です。

**中断・復旧**　失敗時は Dev を起動せず、作業ディレクトリを非公開で保管します。`verified.json` は配置前の内容と SHA-256 の記録で、完了印ではありません。Windows の `profile` 新設・照合、WSL の `server` 移動の順です。出力と記録で今回作成したと判別できるものだけを同じ親の未使用名に退避します。途中のコピー、競合先など帰属が不明なら触れずに中止します。原本を復元コピーする必要はありません。旧入口に戻るか、原因を除き最初から新しい作業ディレクトリでやり直します。初回起動後の確認・撤回は下記の手順 3、4 を参照してください。

**Windows の検査で停止した場合**　`Windows writer` は fuzukue または Toryo、`Windows supervisor` は起動・更新を監督する PowerShell が動いています。旧版の「常駐する」をオフにし、クライアントを閉じて作業の完了と正常終了を待ちます。`Windows reparse point` はリンクやジャンクションなど、`Windows inspection failure` は PowerShell の実行やファイル属性などの検査に失敗したことを示します。リンクの削除や検査の省略はせず、保存先や WSL 相互運用を確認します。

**すでに Dev を起動した場合**　`existing Dev data` や `expected first -NoLaunch installation from this checkout` で停止します。新規にやり直す場合は Dev を完全に終了し、WSL の `~/.fuzukue-dev` と Windows の `%LOCALAPPDATA%\fuzukue-dev` をそれぞれ同じ親の未使用名に丸ごと退避してから手順 2 に戻ります。旧版の `fuzukue` や `versions.json` の中身は変更しません。退避した Dev の履歴は新しい Dev に統合されません。

## 対象と前提

- 入力は Windows の自己更新版の状態ルート（通常は `%LOCALAPPDATA%\fuzukue`）。`scripts/dogfood-windows.ps1` の `server/conversations.sqlite3` とその WAL、`server/attachments`、`scripts/start-self-update-windows.ps1` の `client-state` が対象です。WSL の従来版の Toryo 状態や、別プロファイルの `client` は読みません。
- **停止済みで変更されない、本人が管理する入力だけ**を使います。作業と更新の完了を待ち、クライアント、常駐サーバー、バックグラウンド起動、ファイル同期を含めて書き手がいないことを確かめ、同時点のバックアップを確保します。途中で起動しないでください。DB だけのコピー、WAL の削除、動作中のファイルの順次コピーは不可です。停止を自動判定したり Windows 側のロックを取得したりはしません。
- WSL のローカルディスクに本人専用の作業場所を用意します。DB と WAL の一時コピー、新しい DB、参照添付の合計以上の空きが必要です。入力の親子関係にある保存先、共有フォルダー、リンク、ジャンクション、第三者が変更できる場所は避けます。ドライブの再解析ポイントは Windows 側でも確認します。
- 入力は dogfood 版（`2bc2275e`）のスキーマ 23 と開発版のスキーマ 24、25 に対応します。出力は常に新規のスキーマ 25 です。入力の `application_id=0x5445424b`、`user_version`、テーブルと列の構成を確認します。入力にマイグレーションを適用しません。

| 出力の `schema`（入力形式） | `marker`（入力の `user_version`） | GitHub 関連の検査 |
| --- | --- | --- |
| 23 | 23 または旧版と確認した 14 | `github_issue_links`、`github_inbox`、`github_posted_comments` の 3 テーブルを要求し、`github_intake` がないことを確認します。`source_subscriptions=0` とします。 |
| 24 | 24 または 14 | 4 テーブルすべてを要求し、`github_intake` の行数を `source_subscriptions` に表示します。 |
| 25 | 25 | 24 と同じ検査に加え、`chat_followups` の構成を確認します。送信待ちのメッセージは履歴に含まれず、移行先で実行されません。 |

`document_renames::migrate` は 23 と 24 のどちらでも再オープン時にマーカーを 14 に戻すことがあります。`self-update` の手順では `update-install/state.json` の `current.server.revision` が旧版 `2bc2275e` の完全なコミット ID と一致し、更新中でない場合に `--source-v23` を付けて 23 の構成を要求します。このファイルはバックアップや配置先にコピーしません。

単体ツールでは、入力がこの旧版に由来することを別途確認できた場合に限り、`--dry-run` と `--import` の直後にそれぞれ `--source-v23` を指定できます。指定がなければ 14 には 24 の完全な構成を要求します。`github_intake` の欠落だけでは旧版と判別できません。旧来の 14、部分的な更新、指定した形式と構成の不一致は停止します。マーカーの書き換えやテーブルの追加・削除で検査を通そうとしないでください。

**停止箇所の読み方**　スクリプトは `--dry-run` または `--import` と、認識した固定のエラー名を表示します。`offline snapshot` は凍結コピーや WAL、`source identity or integrity` はアプリ ID・整合性・外部キー、`source schema` はマーカーの検査や構成の読み取り、`source tables` はテーブルの不足・余分なテーブル、`source columns` は列構成の不一致、`inventory` は件数の読み取りで停止したことを示します。`display preferences` は選択した表示設定、`events or referenced attachment` はイベントの読み取りや参照添付を点検します。未知の診断や生の標準エラーは表示しません。破損した DB・WAL の復旧機能はありません。

## 棚卸しとステージ作成

[開発版の手順](dev-self-build.md)で選んだ信頼できる checkout のルートで、WSL の Bash を使います。Rust の依存がキャッシュ済みであることが前提です。以下は #141 で入力を確認した後の例です。`alice` は実際のフォルダー名に置き換えます。

```bash
umask 077
cargo build --locked --offline -p fuzukue-server --features dev-history-import --bin dev-history-import
tool="${CARGO_TARGET_DIR:-target}/debug/dev-history-import"
src=/mnt/c/Users/alice/AppData/Local/fuzukue
stage="$HOME/history-review-01"
"$tool" --dry-run "$src" "$stage"
```

両パスとも物理絶対パスで指定します。保存先の親は既存、保存先自体は未作成が条件です。dry-run も全件を一時領域に変換して検証し、終了時に破棄します。元の SQLite を直接開きません。凍結済みの DB と WAL を同じ一時フォルダーに複製し、共有メモリーを再構成して SQLite の読み取り専用トランザクションでコミット済みの内容を読みます。元ファイルとの SHA-256 照合と、変換前後の integrity_check / foreign_key_check を行います。元の WAL の欠落や過去の破損をすべて検出できるわけではありません。

- `source_*` は入力件数です。未完了ターン・ジョブ・再試行・承認待ち・外部イベント・購読・定期実行・セッションも数えます。分類は重複します。
- `selected_*` は出力件数です。`excluded_events` は空の進捗に置換した件数、`interrupted_closed` は末尾に中止を追記した会話数です。`verified_attachment_bytes` は重複を除いたコピー量です。表示設定はファイル別に出力の有無を示します。成功時は終了コード 0、`pending_work=0`、dry-run なら `staged=false` です。タイトル、本文、添付ファイル名、ハッシュ値、フォント名、接続先は表示しません。
- 開発版が標準で登録する作業先名は `developer` です。引数を省略すると全スコープ名を保持します。`global` と `workspace:developer` 以外は `selected_unmapped` に数え、同名の作業先がない間はその作業先向けの記憶検索には出ません。同名の作業先を後で登録する場合も共有範囲を確認します。
- 旧設定の `[[toryo]]` の `name`（未指定なら `host`）を確認し、同じプロジェクトに限り末尾に一つだけ指定できます。例えば `wsl` なら `workspace:wsl` だけを `workspace:developer` に変更します。`windows` などは元の名前で残します。該当記憶がない場合や既存スコープと合流する場合は停止します。作業先、パス、権限、接続設定自体は移しません。

```bash
# wsl の記憶を対応付ける場合の再確認
"$tool" --dry-run "$src" "$stage" wsl
# 件数、共有範囲、作業先を確認後、同じ引数で明示的に作成
"$tool" --import "$src" "$stage" wsl
```

対応付けない場合は両方の末尾の `wsl` を省略します。各回で入力を読み直すため、入力を停止したまま件数を照合します。`staged=true` と正常終了の両方を確かめます。既存の保存先は空でも拒否します。

## 移す内容と制限

| 対象 | 開発版での扱い |
| --- | --- |
| 会話 | スレッド ID、タイトル、一覧順、アーカイブ、イベントのカーソル、発言 ID、再生成参照、利用者の発言と確定返信を保持します。質問・回答は文字列に変換します。承認・途中表示・進捗・作業や文書の操作リンク等は連番を保つ空の進捗にします。未完の発言には中止を追記します。元のターンや再生成実行情報は残らず、旧セッションの再開はできません。 |
| 添付 | 発言から参照されたものだけを元のスレッドに関連付けます。メタデータ一致、ID、名前、通常ファイル、サイズ、コピー前後のバイト列の SHA-256 を確認します。サーバーと同じ規則で拡張子を決め、受信箱には戻しません。未送信添付、作成文書の実体、作業フォルダーは対象外です。 |
| 記憶・TODO | 記憶の ID、親子関係、共有フラグ、日時、アーカイブ、集約先を維持します。TODO は元のスレッド、ID、本文、仕様、根拠を残し、完了は done、進行中・待機中を含む未完了は todo とします。waiting とジョブ関連付けを外します。 |
| 設定 | `appearance.json` の light / dark、`right-pane-width.json` の 220〜620、`fonts.json` の UI と編集用フォント設定を検証して再生成します。 |

フォント設定は入力ルートの `client-state/fonts.json` から読み、ステージの `data/profile/fonts.json` に書き出します。開発版のクライアントは配置先の `%LOCALAPPDATA%\fuzukue-dev\profile\fonts.json` から読みます。`ui` と `editing` の `family`（フォントファミリー名）、`size`（12、14、16、18、20、22、24 px）だけが対象です。`null` とキーの省略は既定値を表します。

未知のキー、パス区切り・コロン・制御文字を含む名前、空白だけの名前、`.`、`..`、256 バイトを超える名前、未対応のサイズは除外します。入力ファイルがないか、移せる項目がなければ `fonts.json=false` になります。JSON が壊れている場合、既知の項目の型が違う場合、4 KiB を超える場合、リンクや通常ファイル以外を指定された場合はステージを作らず停止します。フォントファイル、フォントのインストール状況、ファイルペイン個別のフォント設定、その他のクライアント設定は移しません。移行先に同じフォントがあるかはオフラインの選択処理では確認しません。

ジョブ、下書き、再試行、承認、外部イベント、GitHub 購読、スケジュール、タブ、モデルのセッション ID、認証・鍵・接続先・サーバー設定を移しません。起動時の `Store::pending_work`、実行対象のターンとワーカーが空であることを検証します。文章や添付の中に書かれた秘密や URL は自動で伏せません。記憶は共有設定に従って後の作業に使われます。出力とバックアップは入力同様に保護してください。

## 手動配置、確認、取り消し（スクリプトで配置済みなら 3 から）

1. 別途 [開発版の手順](dev-self-build.md) の `-WhatIf` と `-NoLaunch` を使い、初回起動前に止めます。WSL の `~/.fuzukue-dev/server`、`~/.fuzukue-dev/toryo`、Windows の `%LOCALAPPDATA%\fuzukue-dev\profile` のいずれかがすでにある場合は配置を中止します。既存 Dev の統合は対象外です。
2. WSL の `$stage/data/server` を同じファイルシステム内で `~/.fuzukue-dev/server` に上書き禁止で移動します。Windows では `\\wsl.localhost\Ubuntu\home\alice\history-review-01\data\profile` を専用の新しい `%LOCALAPPDATA%\fuzukue-dev\profile` にコピーします。ディストリビューションと名前を読み替え、コピー後にファイルと内容を照合します。ステージ全体や従来版のフォルダーを配置しません。2 か所の配置は一括ではありません。片側の失敗時は起動せず今回の配置分だけを別名に退避します。
3. 開発版だけを起動し、ビルド ID、履歴一覧・過去ページ、添付の表示、記憶の範囲、TODO、表示設定、作業が始まっていないことを確認します。既存版と同じ checkout で同時に編集・統合はしません。
4. 撤回時は開発版を閉じ、作業終了を待ち、今回新設した Dev の状態を両 OS で別名に退避して従来の入口に戻ります。Dev 側の新しい内容は逆同期されません。`--rollback` は実行ファイル用です。再試行には新しいステージ名を使います。通常の失敗時は一時領域を破棄します。強制終了やディスク障害後は保存先の親に残った `.history-*`（元 DB を含み得ます）や未完成のステージを確認し、他の実行がないことを確かめて隔離します。

## 合成データでの検証

`python3 -IB scripts/test-dev-history-handoff.py` は一時領域と模擬インポーターだけで、両プロファイル、WAL、誤った対応付け、件数不一致、改変、書き手・既存データの拒否、片側配置後の競合を検証します。以下のスイートでは実際のインポーターを使った配置も検証します。

`bash scripts/test-dev-history-import.sh` は Rust と Python 3.11 以上でオフラインビルドし、一時ホーム、ローカルの模擬 Toryo、ダミー CLI、ループバックのサーバーを使います。スキーマ 24 から `github_intake` だけを除いた合成 23 と、通常・再オープン時の 24 を使います。両形式で GitHub の既存 3 テーブルに行を入れ、移行先では空であることを確認します。旧イベントの省略項目、表示設定とフォントの有無・不正値、dry-run、配置、退避による取り消し、入力の不変性、列欠落や不正なマーカーの拒否を検証します。実データ、Windows のドライブ変換・権限、GUI、実機での切替は検証範囲外です。
