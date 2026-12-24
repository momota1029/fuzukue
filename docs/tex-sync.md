# TeX で共同執筆しながら Yumark で組む

共著者との受け渡しは今までの `.tex`、`.sty`、`.bib`、図のままで続けられます。
紙面だけを確認するときはプレビューを開きます。Yumark でも書きたいときは、最初に親原稿で一度だけ同期します。

## 準備

[Fuzukue v3.0.0-preview.14 以降](https://github.com/momota1029/fuzukue/releases/tag/v3.0.0-preview.14) を
エディターが動く側にインストールします。VS Code の WSL ウィンドウでは WSL 側に入れます。
手動配置した場合は、同梱の `fuzukue-v3-server` の絶対パスを `FUZUKUE_SYNC_SERVER` に設定します。
Windows では `.exe` まで含めます。組版エンジンとフォントは配布時の配置で使います。
エディターからのプレビューと同期はローカルで完結し、Fuzukue の画面や Codex の起動は不要です。

| 使う場所 | TeX から紙面を見る | 両方の原稿を編集する |
| --- | --- | --- |
| [VS Code 0.3.16](https://github.com/momota1029/yulang/releases/tag/v0.2.0-preview.15) | `Yumark: Open Live Preview` | エディター上部またはステータスバーの［同期］。コマンドパレットの［TeX ↔ Yumark の同期差分を確認］で適用前の差分も見られます。 |
| [Zed 拡張 0.0.17](https://github.com/momota1029/yulang-zed/releases/tag/v0.0.17) | ［PDF プレビュー］ | ［同期］。`"code_lens": "on"` で原稿の先頭に表示します。コードアクションからも選べます。 |
| [Neovim 0.11 以降](https://github.com/momota1029/yulang/tree/v0.2.0-preview.15/apps/neovim) | `:YumarkPreview` | `:YumarkSyncPreview` で差分確認、`:YumarkSync` で同期します。 |
| Fuzukue | 取り込んだ `.yu` を［執筆］で開きます。 | 最初は［対話］に `/tex papers/talk.tex` と入力します。次回からは［執筆］の［TeX 同期］を使います。 |

Zed の開発版は Rust を用意し、ZIP を展開したあと［Install Dev Extension］から
`extension.toml` のあるフォルダーを選びます。LaTeX 言語拡張と `yulang-lsp` の preview.15 以降も必要です。
すでに PATH 上にある版が優先される場合は、`lsp.yulang.binary.path` に新版の実行ファイルを指定します。

## 紙面を見るだけの場合

初めて試す場合は、[2 ページの見本](../examples/tex-sync/)のフォルダを手元にコピーします。
親の `main.tex`、記号を定義する `distances.sty`、証明の `sections/proof.tex` が入っています。
2 ページ目の証明は、入力した内容を保存せずに書き換えてプレビューできます。

親原稿と分割ファイルが入ったフォルダを開きます。
`papers/talk.tex` に `\input{parts/proof}` がある場合、`papers/parts/proof.tex` を開いても
親が一意に決まれば文書全体を組みます。日英の二つの親から参照する章は、確認したい親から開きます。

親原稿が残っていない連番の章でも、全章のラベルが同じ順序で並ぶ版が一つだけあれば、
その版の定義と参照番号を使って編集中の章を表示します。カード間のつなぎ文では、参照先をすべて
含むカード原稿が一つに決まる場合に限ります。候補の探し方は通常の取り込みと共通で、
プレビューでは保存前の変更も照合に含めます。古い版の本文や隣の章は書き戻しの対象になりません。

- VS Code では保存前の入力も反映します。紙面の文字をクリックするとその節のソースに戻ります。
  逆方向は［Show Cursor in Preview］または保存で移動します。保存で移動しない場合は
  `yumark.preview.followOnSave` を `false` にします。展開されたマクロなどでは、近くの対応する文字に移動することがあります。
- Zed と Neovim は一時 PDF を既定の PDF ビューアーで開きます。Zed は再実行で更新します。
  Neovim は親や節の保存時にも同じ PDF を更新します。ビューアーによっては再読み込みが必要です。
  `:YumarkPreviewStop` で更新を終了し、一時 PDF を削除します。
- Fuzukue の［執筆］では、ソースの Ctrl＋クリック（Mac は ⌘＋クリック）で紙面の該当行を示します。
  左右に並べている場合は自動保存でも追従します。［設定］の［ソースから紙面へ］で［手動のみ］に切り替えられます。

長い本は、両方の原稿で一度だけ現れる語や記号の並びを手がかりに、章の途中からでも位置を照合します。
同じ表現が繰り返される箇所や、マクロが長い表を生成する箇所では近くの本文に移動することがあります。
位置の照合ができない場合でもプレビューを開けます。書き戻しでは候補を再変換し、内容を照合します。

Windows で原稿を開くときに「ファンクションが間違っています」(OS エラー 1) が出る場合は、
原稿のフォルダを図・スタイル・文献ごとローカルの NTFS ドライブにコピーして開きます。
ドライブによってはファイルを読めても、同期に必要な実際のパスを取得できないことがあります。
一時フォルダだけがこの制限を受ける場合は、書き戻しの照合に使うコピーを自動で
`%LOCALAPPDATA%` の一時ディレクトリに作り、照合後に削除します。

TeX を直接プレビューしてもプロジェクト内には何も作りません。
TeX 処理系や外部コマンドを実行せず、対応している命令とローカル定義を読み取って Yumark が組版します。
独自クラスの命令、図の描画、改ページは LaTeX の結果と異なる場合があります。最終提出には提出先の環境でも PDF を確認します。

## 両方を編集する場合

見本の `main.tex` を同期したら、`main.yu` で `Interchanging` を `Swapping` に直して保存し、
もう一度同期します。元の TeX で変わるのは `sections/proof.tex` のその一語です。
今度は `sections/proof.tex` の `nearest point` を `closest point` に直して保存すると、
自動取り込みが有効なら `main.yu` にも反映されます。

1. まず親原稿と節を保存し、親で同期します。`papers/talk.tex` の隣に `papers/talk.yu` と
   `papers/talk.yu.map.json` ができます。生成した `.yu.tex.snapshot`、文献や図も一緒に残します。
2. 共著者から受け取った TeX をいつもの手順で取り込みます。開いている原稿で自動取り込みが有効なら
   分割ファイル、読み込んだスタイル、文献などの更新を確認します。保存済みの Yumark の変更は保持し、
   次の手動同期まで TeX への書き戻しを待ちます。ツールが Git の取得・コミット・送信を行うことはありません。
3. 自分の変更を相手に渡すときは、編集中のファイルを保存して同期します。
   同じ箇所が変わっていれば、どちらの変更を残すか箇所ごとに選びます。
   たとえば、証明中の一語だけを変えた場合は `parts/proof.tex` の該当箇所に反映します。
   記事全体を TeX として新しく書き出す操作とは別です。
4. `git diff -- papers` などで内容を確認し、共著者が使うファイルを選んで渡します。
   対応表には原稿の内容が含まれます。`Fuzukue-backups/` や手元だけで使う生成物は共有範囲に注意します。

自動取り込みは Fuzukue の［設定］→［共著者の TeX 更新］、VS Code の `yumark.sync.follow`、
Neovim の `follow`、Zed の `lsp.yulang.initialization_options.manuscriptFollow` で変更します。
既定は自動取り込み（`update`）です。確認してから取り込む場合は通知のみ（`notify`）、監視を止める場合は
オフ（`off`）を選びます。VS Code の `yumark.sync.onSave` と Neovim の `on_save` は別の設定で、
両方向の同期を保存時にも行います。既定はオフで、有効にしても未対応のファイルから新しいペアは作りません。

対応表は前回同期した時点の原稿と入力の版を記録します。変更の適用前に読み直し、TeX に書き戻す場合は
一時コピーを再変換して照合します。原稿が確認中に更新されたとき、元ファイルが失われたとき、
複数の節にまたがる変更やマクロの展開結果などで編集先を確定できないときは、同期を中断することがあります。
表示された対象を確認し、TeX 側でその箇所を編集するか、変更を小さく分けて再度同期します。
置き換え前のファイルは `Fuzukue-backups/` に元の階層を保って退避します。

## コマンドから使う

```sh
# 新規の PDF だけを書き出す。既存の PDF は上書きしない。
fuzukue-v3-server --tex-preview --root . --output talk.yumark.pdf papers/talk.tex

# 変更予定だけを確認する
fuzukue-v3-server --tex-sync --check --root . papers/talk.tex

# 初回は隣に作成し、次回からは編集した箇所を同期する
fuzukue-v3-server --tex-sync --root . papers/talk.tex
fuzukue-v3-server --tex-sync --root . papers/talk.yu
```

`--root` には親とすべての節を含むフォルダを指定します。省略時は入力ファイルのフォルダです。
対話で既存の移行結果を丸ごと作り直す前に、日常の編集ではまず同期の差分を確認します。
