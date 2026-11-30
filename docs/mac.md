# Mac で使う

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
