# Mac で使う

既存の原稿や PDF を移す前に、[形式別の対応範囲と容量の事前確認](format-support.md)を参照。

**fuzukue Dev** を自己ビルドする場合は [Mac での初回設定と診断](install-mac.md#fuzukue-dev-を-mac-で使う) を参照。開発版は `~/.fuzukue-dev` に会話と Toryo の状態を保存する。以下は従来版の手順。

Mac では、サーバー（secretaire）とクライアント（GPUI）を同じ Mac で動かす。

## インストール

macOS 15（Sequoia）以降の Apple Silicon と Intel の Mac に対応する。対応する配布版が GitHub Releases で公開されたら、[Mac のインストールガイド](install-mac.md)の一行で、ビルド済みのクライアントとサーバーを入れられる。インストーラーは不足している Git、GitHub CLI、Claude Code または Codex の導入を案内する。ソースからビルドする場合は、同ガイドの[クローンからセットアップする手順](install-mac.md#クローンからセットアップする)を参照。

PDF の寸法を `pdfinfo` で読む場合は Poppler、TeX 原稿を PDF に組版する場合は MacTeX などを別途導入する。

## 本を始める

```sh
git clone "$FUZUKUE_REPO_URL"   # 公開ソースのリポジトリ URL を事前に設定
fuzukue/scripts/new-book.sh ~/my-book
cp 原著.pdf ~/my-book/books/original.pdf
```

fuzukue を起動し、「ファイル」→「ワークスペースを開く…」で `~/my-book` を開く。

- 左ペインの「読む」にある「通して読む · デッキ名」で、`structure.yaml` の順にカードを読める。数式も描かれる。
- カードの「原著 p.N」で、原著の該当ページが右に開く。
- 「編集」で、カードをその場で直せる。
- チャットで Claude Code または Codex に頼む。たとえば「原著の p.12–20 を読んで、第1章のカードを起こして」。
- 本を GitHub のリポジトリにすると、章ごとの Issue を作業場として回せる（docs/workshop.md）。

リリースのワークフローでは、Apple Silicon と Intel の両方で配布版をビルドし、インストーラーと更新手順をテストする。Finder からの初回起動や macOS の警告については、[最初に開くとき](install-mac.md#最初に開くとき)を参照。

## TeX のビルド

TeX エディタでは、通常どおりビルド操作を行います。サーバーは PATH に加え、MacTeX の `/Library/TeX/texbin`、Homebrew、`/usr/local/texlive` の実行ファイルを探します。Linux でも標準の TeX Live の場所を探します。

既定では `latexmk` を使います。たとえば `% !TEX program = lualatex` は使用するエンジンを指定し、`% !TEX program = tectonic` は Tectonic を優先します。原稿またはデッキに `.latexmkrc` がある場合は latexmk が優先されます。これは実行される設定ファイルなので、信頼できるものを使用してください。latexmk が見つからないか、Perl 不足などで起動できない場合は、利用できる対応エンジンへ切り替えます。原稿のエラーが出た場合は、そのツールの結果を表示します。

ビルド方式を固定する場合は、対象デッキの直下にある設定ファイルの `[build]` に書きます。たとえば、ワークスペース内の `papers/example` をビルドするなら `papers/example/deck.toml` に設定します。既存のデッキでは `deck.toml`、`cards.toml`、`harness.toml` の順に探し、最初に見つかったファイルを使用します。ワークスペースの `fuzukue.toml` に書いた `[build]` はこの処理では読み込まれません。

```toml
[build]
tex_root = "manuscript/main.tex"
tool = "direct"
engine = "lualatex"
```

`tex_root` はデッキ直下からの相対パスです。既存の原稿指定やカードからの TeX 生成を使う場合は、上の例の `tex_root` を追加する必要はありません。

- `tool = "auto"` は上記の自動選択です。`"latexmk"` と `"tectonic"` は指定したツールで実行します。
- `tool = "direct"` は `pdflatex`、`lualatex`、`xelatex`、`uplatex-dvipdfmx`、`platex-dvipdfmx` に対応します。参照に必要な再実行と、BibTeX または Biber の呼び出しも行います。
- `tool = "custom"` では `command = ["./build-book", "{tex}", "{outdir}", "{pdf}"]` のように実行ファイルと引数を並べます。指定された PDF パスに出力してください。相対コマンドは TeX の作業ディレクトリを基準に解決します。
- `latexmk_extra` は latexmk 用です。

切り替え先はビルド後に表示されます。失敗した場合は、エディタの詳細からツール、バージョン、実行コマンド、TeX の最初のエラー、全文ログを確認できます。

macOS でファイルへのアクセスが拒否された場合は、ログで操作とパスを確認します。デスクトップや書類など macOS が保護する場所の場合は、「システム設定」→「プライバシーとセキュリティ」→「ファイルとフォルダ」で、サーバーを起動したアプリの対象フォルダへのアクセスを確認します。後処理で `kill` が失敗した場合は、TeX の実行ファイル名、作業ディレクトリ、対象のプロセスグループ ID を確認できます。 [Apple のファイルとフォルダのアクセス設定](https://support.apple.com/ja-jp/guide/mac-help/mchld5a35146/mac)
