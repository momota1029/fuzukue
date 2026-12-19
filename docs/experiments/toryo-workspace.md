# 単一の作業領域を持つ Toryo ホスト

試作版。明示的に `fuzukue-server workspace` を選んだときだけ有効になる。
従来の `serve`、既存の接続先、通常の配布・更新手順はそのまま使える。

## 維持する複数端末の構成

2026-12-20 の利用者要件。ZnO から HNO3 上のチャットとファイルを使えることを、
クライアントの変更後も維持する。以下は受け入れ条件であり、実機での検査記録ではない。

- ZnO は Windows クライアントだけで HNO3 に接続する。HNO3 で始めた会話の履歴を開き、
  同じスレッドで依頼を続けられる。受付と LLM の起動は HNO3 側に残す。
- HNO3 の Windows とその WSL は別々の作業先として扱う。会話を切り替えずに、
  許可された各環境のファイルを開いて編集できる。保存先は原稿を開いた環境に従う。
- ZnO で紙面を組み、スライドに画像を落としたときも、画像のコピー先は原稿がある
  環境の同じフォルダとする。HNO3 側から開き直して原稿と画像を確認する。

会話を持つホストとファイルを扱う Toryo の対応は一対多になり得る。
以下の単一ホスト試作は同居できる部品を検査するための構成であり、上記の運用には
従来のリモート接続と複数環境への経路が必要になる。
[リモートクライアントの要件](../remote-client-spec-2026-12-08.md)、
[Windows と WSL の構成](../dogfood-windows-wsl.md)を参照。

## 構成

GPUI クライアントは選んだホストのループバック TCP ポートに直接接続する。
一つのホストプロセスが ToryoCore、原稿の読み書き、会話の保存、LLM の受付、
受付用のローカル MCP を持つ。ホスト内部ではメモリ上の双方向ストリームで
Toryo の既存の要求処理を呼び、バージョン交渉、文書の版照合、切断の扱いを共有する。
別の Toryo サーバーの起動も、外部の Toryo ソケットや所有者鍵ファイルの作成も不要。

ホストは一つの Git 作業ツリーだけを登録する。原稿はその場で更新される。
専用の保存先の `toryo/` が登録情報、`conversations.sqlite3` が会話・タブ・文書識別子を保持する。
再起動時は同じ保存先、作業ツリー、名前を使う。別の作業ツリーには別の保存先を用意する。
同じ保存先を別のツリーで起動すると拒否される。複数環境の設定、ホスト全体の絶対パス、
追加の環境やフォルダー権限、メール、Tailscale 待ち受け、他ホストへの自動転送は使わない。

組版用の `yumark_canvas` は引き続きクライアント側で動く。会話にはホスト側の既存の
Codex / Claude アダプターを使う。利用時にはプロバイダーの CLI が子プロセスで起動し、
選んだプロバイダーに通信する場合がある。組み込みのモデル推論や別ホストへの委任は今回の試作の範囲外。
接続先の選択は OS のアクセス権限やプロバイダーの実行制約の代わりにはならない。
この試作は同じ PC の信頼できるユーザーで試す。

## GPUI を使わないクライアントの境界

クライアントは作業ツリーの絶対パスを知らなくても、次の手順で編集できる。
[独立した試験クライアント](../../crates/fuzukue-server/tests/workspace_host.py)の
`paper_edit` が最小例。通信の単位は両方とも一行の JSON。

1. ホストに `list_document_roots` と `list_files` を送り、選んだ文書の `document_id` を得る。
   `read_document` の `snapshot` から本文と保存版 `revision` を受け取る。
2. クライアントは手元で起動した `yumark_canvas` の標準入力に `build` で本文を渡す。
   編集中の版はクライアントが数える。保存版とは独立に更新する。
3. 紙面の `slides[].insertions` と `area.panels[].source` はその編集版でのみ有効な
   UTF-8 バイト位置。試験は配置枠を挿入し、再組版した紙面の座標と原稿の範囲を照合する。
   `view` の描画命令をどの UI に描くか、選択、IME、取り消しはクライアントが担う。
4. 保存時に `write_document` へ `document_id`、操作ごとの `operation_id`、
   読み取った保存版 `expected_revision` と新しい本文を渡す。
   `revision_changed` の場合は上書きせず、下書きを手元に残す。

アプリの操作と未保存の画面を会話に提供するには、別途その作業領域のチャットと
MCP への接続が必要になる。既存の GPUI 部品はまだクライアント本体のタブやウィンドウを使う。

## Linux で試す

次は外部のモデルを呼ばずに原稿だけ開く例。リポジトリ直下で実行し、
起動時に表示される `127.0.0.1:ポート番号` を控える。保存先は再起動用に残る。

```sh
bash scripts/worker-cargo.sh build --locked -p fuzukue-server --bin fuzukue-server
bash scripts/worker-cargo.sh build --locked -p fuzukue --features fuzukue-client --bin fuzukue-client
bin=$(bash scripts/worker-cargo.sh --target-path)/debug
demo=$(mktemp -d)
echo "$demo"
mkdir "$demo/home"
git init --quiet --template= "$demo/paper"
cat > "$demo/paper/main.yu" <<'YU'
use std::mark::slides::*

write_presentation manuscript::get()

...

\slide[最初の一枚]{
ここに本文を書きます。
}
YU
printf 'port = 0\n[models]\nfront = "fixture-front"\n' >"$demo/home/config.toml"
FUZUKUE_SERVER_CODEX=/bin/false FUZUKUE_SERVER_CLAUDE=/bin/false \
  "$bin/fuzukue-server" workspace --home "$demo/home" --root "$demo/paper" --name paper
```

別の端末で `demo` に上記の一時ディレクトリ、`address` に表示された接続先を指定する。
[Yumark の実行環境](../yumark.md)に従い、エンジンのパスを明示してから起動する。

```sh
bin=$(bash scripts/worker-cargo.sh --target-path)/debug
FUZUKUE_CLIENT_STATE_DIR="$demo/client" "$bin/fuzukue-client" "$address"
```

## 自動検査

以下の検査は専用の一時ホームと合成データを使う。最初の検査はファイル作成、
外部ルートの拒否、模擬の Codex とローカル MCP の会話、再起動後の文書と会話の再読込を確かめる。

```sh
python3 crates/fuzukue-server/tests/workspace_host.py "$bin/fuzukue-server"
# 紙面の編集、保存、古い版の拒否、再起動後の照合を含める。YUMARK_FONTS が必要。
python3 crates/fuzukue-server/tests/workspace_host.py "$bin/fuzukue-server" "$FUZUKUE_YUMARK_CANVAS"
FUZUKUE_SHOT_TORYO_WORKSPACE=1 \
  bash scripts/shot.sh --fuzukue-client-folder-actions
FUZUKUE_SHOT_TORYO_WORKSPACE=1 FUZUKUE_SHOT_YUMARK_ARTICLE="$YULANG/examples/yumark_article" \
  bash scripts/shot.sh --fuzukue-client-editor
```

[紙面編集・アプリの検査](../headless.md)でも先頭に `FUZUKUE_SHOT_TORYO_WORKSPACE=1` を指定できる。
専用のアプリ MCP 検査では `FUZUKUE_SHOT_MCP=1` と `FUZUKUE_SHOT_YUMARK_APP` の両方を使う。
保存障害を注入する汎用 Markdown 検査、複数の環境を切り替える検査、汎用のデスクトップ MCP 検査は
従来の検査用ホストで実行する。
