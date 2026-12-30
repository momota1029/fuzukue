# fuzukue

[English](README.md)

fuzukue は、論文やスライドの執筆と研究のためのデスクトップアプリです。Yumark を紙面上で編集し、inbox に資料を集め、対話しながら作業できます。手元の画面は GPUI で描画します。原稿と対話を置くサーバーには、この端末、WSL、別の端末を選べます。

## v3 を試す

**[Windows x64 版をダウンロード（Fuzukue-Setup.exe）](https://github.com/momota1029/fuzukue/releases/download/v3.0.0-preview.28/Fuzukue-Setup.exe)** · [SHA-256](https://github.com/momota1029/fuzukue/releases/download/v3.0.0-preview.28/SHA256SUMS)

ファイルを開いて［インストール］を押すと、スタートメニューに追加されます。管理者権限や追加のダウンロードは不要です。ターミナルで使う場合だけ PATH への追加を選べます。インストーラーは未署名のため、Windows の警告が出ることがあります。

[Windows・WSL・Mac 用のプレリリース](https://github.com/momota1029/fuzukue/releases/tag/v3.0.0-preview.28)を[コマンドで導入](docs/experiments/fuzukue-v3.md#プレリリースを試す)できます。見本の論文とスライド、執筆・読解・本・研究の4アプリと対話、ローカルサーバー、書体を同梱しています。

［対話］の［＋］から[使い方・操作と開発メニュー](docs/experiments/fuzukue-v3.md#対話から使い方を調べて開発を始める)を開けます。「Yulang の使い方」と入力すると、コピーして試せる関数とテストの例が表示されます。

Windows の preview.6 以前と Mac・WSL の preview.4 以前からは、一度手動で更新してください。以降は起動時に公開版を確認し、終了後に適用します。［設定］→［記憶］で[自動更新の停止や開発版への切り替え](docs/experiments/fuzukue-v3.md#自動更新)ができます。

双方で preview.6 以降を使い、サーバーで相互 TLS と `--manage-workspaces` を有効にすると、[接続先のフォルダをワークスペースに登録](docs/experiments/fuzukue-v3.md#接続先のワークスペースを管理する)できます。

デモではオフラインで原稿を編集し、PDF を書き出せます。Codex を使う場合はサーバー側の Codex CLI にログインします。契約に応じて利用料がかかります。対話中に AI が登録済みの作業領域や選んだ資料を参照できます。

［対話］→［プロジェクト］でフォルダを選び、［TeX 一括移行］を開くと、[複数の原稿をまとめて Yumark に移行](docs/experiments/project-dialogue.md#フォルダ内の-tex-をまとめて下書きにする)できます。分割原稿や Beamer は親の TeX を選びます。保存した原稿は［対話で編集］から差分を確認して修正できます。

共著者と TeX を使い続ける場合は、[TeX の直接プレビューと同期](docs/tex-sync.md)を使えます。VS Code、Zed、Neovim で `.tex` を開いたまま紙面を確認できます。Yumark 側でも編集する場合だけ、隣に `.yu` と対応表を作ります。［執筆］では、保存または Ctrl＋クリック（Mac では ⌘＋クリック）で編集箇所に対応する紙面を表示できます。

[連立式の作例](examples/tex-sync-equations/main.tex)を一度同期し、証明中の `\eqref{eq:sum}` にカーソルを置くと、VS Code や Neovim から [Yumark の対応箇所](docs/tex-sync.md#同じ文字や数式をもう一方の原稿で開く)に移動できます。独立した原稿を共著者に渡すときは、［執筆］で保存した後に[［TeX一式］](docs/tex-sync.md#共著者に原稿と図をまとめて渡す)を押します。ZIP に `main.tex` と原稿で使った図が入ります。

preview.28 では、[表の見本](examples/tex-sync-tables/main.tex)を同期し、隣にできた `.yu` で
`spread=80` を `spread=90` に変えて同期すると、元の TeX の表が本文幅の9割に広がります。
文字や罫線の太さは変わりません。[付録の見本](examples/tex-sync-appendix/main.tex)では、
見出しを「付録A」、参照を「A」、補題を「A.1」に分けています。

preview.28 より後の開発版では、欧文 `article` の二段組を `columns=2` として取り込み、
LaTeX に戻すときも `twocolumn` を使います。[用紙と段間の指定](docs/tex-sync.md#欧文の-article-を取り込む)も参照できます。

［執筆］では、[［文書設定］](docs/tex-sync.md#執筆中に文書設定を変える)から
行分割、改ページ、英文の分綴を原稿ごとに変え、紙面で確かめられます。
[文書設定を組み立てる](scripts/tex-layout.html)を保存し、ブラウザーで開くと、
行分割と改ページを個別に選び、TeX の指定を貼り付けて、既存の原稿の設定を編集できます。
保存先は別の `.yu` ファイルです。
[編集の手順と各設定の意味](docs/tex-sync.md#ブラウザーで文書設定を編集する)も参照できます。

## ソースからのビルド

[対話から直接開発](docs/experiments/project-dialogue.md#対話から直接開発する)できます。同じ会話で権限を切り替え、以前の開発履歴も開けます。［作業先］で [fuzukue-apps](https://github.com/momota1029/fuzukue-apps) のコピーを選ぶと、手元の `.yu` とスキルを試し、変更をまとめて PR にする依頼文を作れます。

Cargo の既定の対象は v3 の通信・対話・サーバーです。GPUI を使うデスクトップは別のロックファイルを持ちます。両方のビルドで出力先を共有します。

```sh
cargo build --locked --release --target-dir target
cargo build --locked --release --target-dir target --manifest-path crates/fuzukue/Cargo.toml
```

組版に必要な Yulang と書体は[起動手順](docs/experiments/fuzukue-v3.md)と[配布版のビルド設定](.github/workflows/v3-demo.yml)を参照してください。

[開発に参加する](CONTRIBUTING.ja.md) · [旧版の取り出し方](docs/legacy.md) · [MIT](LICENSE-MIT) または [Apache 2.0](LICENSE-APACHE)
