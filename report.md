# Sudare の Fuzukue 組み込み試作

`target/sudare-embed` の作業ブランチ `sudare-embed` に第 2 段階を追加した。第 1 段階ではチャットの数式に構造選択を追加し、第 2 段階では原稿とカードの編集画面で数式とソースを切り替えられるようにした。フラグは共通の `FUZUKUE_SUDARE_MATH=1` で、既定はオフ。

## 編集時の動作

- 原稿のファイル／アウトライン範囲エディター、論文カードの本文・証明エディター、カード詳細のファイルエディターで、キャレットが離れた数式を Sudare で組版する。対象は `$…$`、`\(…\)`、`\[…\]`、`$$…$$`、`equation`・`align` とその星付き環境。未定義のマクロや組版・字形のエラーがあれば、その式はソース表示に戻る。
- 閉じた式をクリックすると区切り記号を含むソース範囲が選ばれる。検索、undo/redo、選択拡張で飛び込んだ式も閉じたまま。続く矢印移動で区切り記号の直前・直後に触れると開く。左右の矢印移動は既存エディターと同じくソースの書記素単位。入力・IME の変換開始でも対象を開き、変換中は行高を固定する。
- 開閉の前後でソースの折り返しを共有し、通常のソース行高と式に必要な高さの大きい方を予約する。長いマクロ呼び出しの跡に横方向の空きが残る場合がある。コピー・カット・検索・履歴・保存には既存エディターのソースを使う。
- `resolve_preamble` は開いている TeX バッファを優先し、ワークスペースの既存ファイル取得経路で原稿のプレアンブルや読み込み先を読む。原稿内の `\newcommand` と、ワークスペースの別ファイルにある `\LevyMeasure` の描画を確認した。外部定義はエディターを開くときと原稿ルートが確定したときに取得する。

式内の構造編集は第 3 段階、Markdown の強調・リンクなどのマークは第 4 段階に残した。外部プレアンブルの自動再読込と `HostText` の組版も未実装。エディターの応答を優先する試作上の上限として、512 KiB を超える文書はソース表示になる。設計と残件は [DESIGN.md](DESIGN.md) にまとめた。

## Linux での検証

- デスクトップテストは 409 件成功、失敗 0 件、ignored 1 件。ファイル記述子のソフト上限を 4,096、`TMPDIR` を `/var/tmp` 配下にして実行した。
- キャレットの境界、飛び込みと次の移動、編集・変換中の開閉、閉じた式に対するソース選択の投影を単体テストで確認した。開閉・投影の単体テストは 4 件、Sudare の `sudare-core` と `sudare-math` のテストは合計 108 件が成功した。
- Xvfb のシナリオで、クリック時のソース選択、検索、コピー・カットの内容、undo/redo、最初の確定入力と日本語の変換開始・更新、候補ウィンドウに渡る座標と行高を確認した。フラグを外した別実行では、同じ原稿とカードがソースのまま表示された。Windows と macOS の実機 IME の候補ウィンドウは未検証。

| 画面 | PNG |
| --- | --- |
| 原稿 | [閉じた状態](screenshots/sudare-editor-closed.png) · [クリック選択](screenshots/sudare-editor-selected.png) · [キャレット接触](screenshots/sudare-editor-open.png) · [開いたディスプレイ環境](screenshots/sudare-editor-display-open.png) |
| プレアンブル | [別ファイルのマクロを展開](screenshots/sudare-editor-preamble.png) |
| カード | [閉じた状態](screenshots/sudare-card-editor-closed.png) · [キャレット接触](screenshots/sudare-card-editor-open.png) · [フラグなし](screenshots/sudare-card-editor-flag-off.png) |
| 第 1 段階のチャット | [式内の単位選択](screenshots/sudare-chat-unit.png) · [Space で拡張](screenshots/sudare-chat-grown.png) · [ディスプレイ式の分子を選択](screenshots/sudare-chat-display.png) |

## 再現コマンド

Sudare の依存はローカルの Git URL とリビジョンで固定しているため、ビルド環境に `/home/momota1029/rust/sudare` と下記のコミットが必要。この Linux 環境では XCB と xkbcommon の版付き共有ライブラリに対するリンカー名を一時ディレクトリに用意し、Fontconfig は実行時読み込みを指定した。

```sh
cd /home/momota1029/fuzukue/target/sudare-embed
export TMPDIR=/var/tmp/fuzukue-sudare
export CARGO_TARGET_DIR=/home/momota1029/fuzukue/target/sudare-embed-build
mkdir -p "$TMPDIR/link"
ln -sfn /lib/x86_64-linux-gnu/libxcb.so.1 "$TMPDIR/link/libxcb.so"
ln -sfn /lib/x86_64-linux-gnu/libxkbcommon.so.0 "$TMPDIR/link/libxkbcommon.so"
ln -sfn /lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 "$TMPDIR/link/libxkbcommon-x11.so"
export RUST_FONTCONFIG_DLOPEN=1
export LIBRARY_PATH="$TMPDIR/link${LIBRARY_PATH:+:$LIBRARY_PATH}"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
ulimit -n 4096

cargo test --locked --manifest-path crates/fuzukue/Cargo.toml --workspace --features headless-shot -j 8 -q -- --test-threads=4
rustc --edition 2024 --test vendor/gpui-base/src/input/base/source_caret_motion.rs -o "$CARGO_TARGET_DIR/source-caret-motion-tests"
"$CARGO_TARGET_DIR/source-caret-motion-tests"
cargo +1.98.1 test --offline --locked --manifest-path /home/momota1029/rust/sudare/Cargo.toml --target-dir "$CARGO_TARGET_DIR/sudare" -p sudare-core -p sudare-math

FUZUKUE_SUDARE_MATH=1 bash scripts/shot.sh examples/lab tests/shots/sudare-editor.json "$PWD/screenshots"
env -u FUZUKUE_SUDARE_MATH bash scripts/shot.sh examples/lab tests/shots/sudare-editor-off.json "$PWD/screenshots"
FUZUKUE_SUDARE_MATH=1 bash scripts/shot.sh examples/lab tests/shots/sudare-chat.json "$PWD/screenshots"
```

手動で試すには `FUZUKUE_SUDARE_MATH=1 "$CARGO_TARGET_DIR/debug/fuzukue"` で起動してサーバーに接続し、数式のある原稿かカードを編集する。閉じた式をクリックし、左右矢印で区切りへ移動して開く。

## コミット

- Fuzukue 第 1 段階 `4f741345ac2919bc724b81d57c20ed6092b642ec`
- Fuzukue 第 2 段階 `65fc49d2f3d85222c089f4f58c9210ef03ae5917`
- Sudare `ccd24e55aef884672438a26fbdbdfef39b4e323c`。第 1 段階の参照先は `b28f352b6b4f76b44c9d26dc6fbb1eef28b0cf38`。

Fuzukue の `main` への変更と push は行っていない。
