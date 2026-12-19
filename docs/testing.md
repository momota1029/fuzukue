# テストの実行

## Rust のテスト

[ルートの `rust-toolchain.toml`](../rust-toolchain.toml) がソースセットアップ、CI、リリースビルドで使う Rust を指定します。rustup を使う場合は、チェックアウト内で `rustup toolchain install --profile minimal` を実行すると、その版の Rust と Cargo が入ります。テストには Git、Python 3、POSIX シェル、C/C++ のビルド環境も必要です。Linux のデスクトップ版をリンクするには、環境に応じて XCB、xkbcommon、xkbcommon-x11 の開発用ライブラリも用意してください。

リポジトリのルートから、サーバーと共有クレートのワークスペース、別ワークスペースのデスクトップ版を順に実行します。

```sh
cargo test --locked --workspace --no-fail-fast -- --show-output
RUST_FONTCONFIG_DLOPEN=1 cargo test --locked --manifest-path crates/fuzukue/Cargo.toml --workspace --features fuzukue-client --no-fail-fast -- --show-output
```

Git の情報を持たない作業コピーでは、再起動テスト用に `FUZUKUE_CLIENT_BUILD_ID` に元のコミット ID（小文字の 40 桁）を設定します。

## 一時ディレクトリ

`TMPDIR` には Git リポジトリの外にある、書き込み可能な既存ディレクトリを指定します。特に `TMPDIR` をリポジトリ内の `target/` に向けると、フィクスチャが親の Git 除外規則や Cargo ワークスペースを拾うことがあります。Unix ソケットを使うテストでは短い絶対パスを選びます。

## PDF とループバックの前提

- PDF を実際に生成するテストでは、対象エンジン（pdfLaTeX、LuaLaTeX、upLaTeX）の実行ファイルと対応する `.fmt` が必要です。TeX Live などでエンジン、文書クラス、パッケージ、フォントを用意します。テストによって `latexmk`、`dvipdfmx`、`synctex`、Poppler の `pdfinfo` と `pdftotext`、LuaTeX-ja、EPS 変換用の Ghostscript（`gs`）を使います。
- ローカル HTTP を使うテストでは、`127.0.0.1` の空きポートで TCP リスナーを開ける必要があります。
- テストが必要な実行ファイルや TeX 形式ファイルの不足、またはループバックの利用制限を検出した場合、`SKIPPED: <テスト名>: <理由>` を出力して終了します。`--show-output` で表示できます。実行時のスキップは Rust の集計では `passed` に含まれます。前提確認後のビルド、通信、アサーションの失敗はテストの失敗として報告されます。

`ignored` と表示されるテストは、個別のツールチェーン、外部フィクスチャ、長時間実行などを必要とします。対象の `#[ignore = "..."]` にある前提を用意し、対象名を指定して `-- --ignored --show-output` を付けます。テストが内部で起動する子プロセス用のエントリもあるため、必要な対象だけを選びます。画面の撮影手順は [Linux で fuzukue-client の画面を確認する](headless.md) を参照してください。

## 受付の MCP

[画面操作](mcp-actions.md) の対応表と実装の差分は `python3 -I -B scripts/ui-action-inventory.py --check` で検査します。Linux のサーバーテストでは `ui_inventory_tracks_controls_routes_and_locales` もこの差分検査を実行します。`desk_tools_are_documented` が既存ツールも含めた引数、`catalog_matches_wire_actions_and_rejects_undeclared_arguments` が型とモード、`environment_paths_work_without_a_registered_project` がプロジェクト未登録時の HTTP と投稿接続を検証します。実クライアントでの試験には [撮影手順](headless.md) を使います。

Linux の撮影環境で次を実行します。通常の撮影、追加の検査（`audit/`）、承認待ちで終了する 7 操作を一つずつ別の一時環境で開きます。出力先は `Desktop MCP captures in ...` に表示されます。

```sh
cargo test --locked -p fuzukue-server --test desktop_mcp -- --ignored --show-output
```

撮影が成功すると `shot.log` を自動照合します。再照合は `python3 -I -B scripts/ui-action-inventory.py --check --live-log /path/to/shot.log --without-yumark` で行います。`FUZUKUE_YUMARK_CANVAS` を指定した場合は `--without-yumark` を外します。操作名の重複はまとめ、正常な受領、ダイアログ表示中の拒否、本人の承認待ちを別々に検査します。承認待ちの操作について成功応答が記録されると検査は失敗します。
