# TeX で共同執筆しながら Yumark で組む

共著者との受け渡しは今までの `.tex`、`.sty`、`.bib`、図のままで続けられます。
紙面だけを確認するときはプレビューを開きます。Yumark でも書きたいときは、最初に親原稿で一度だけ同期します。

## 準備

[Fuzukue v3.0.0-preview.28](https://github.com/momota1029/fuzukue/releases/tag/v3.0.0-preview.28) を
エディターが動く側にインストールします。VS Code の WSL ウィンドウでは WSL 側に入れます。
手動配置した場合は、同梱の `fuzukue-v3-server` の絶対パスを `FUZUKUE_SYNC_SERVER` に設定します。
Windows では `.exe` まで含めます。組版エンジンとフォントは配布時の配置で使います。
エディターからのプレビューと同期はローカルで完結し、Fuzukue の画面や Codex の起動は不要です。

| 使う場所 | TeX から紙面を見る | 両方の原稿を編集する |
| --- | --- | --- |
| [VS Code 0.3.28](https://github.com/momota1029/yuami/releases/tag/v0.2.0-preview.27) | `Yumark: Open Live Preview` | エディター上部またはステータスバーの［同期］。コマンドパレットの［TeX ↔ Yumark の同期差分を確認］で適用前の差分も見られます。 |
| [Zed 拡張 0.0.17](https://github.com/momota1029/yulang-zed/releases/tag/v0.0.17) | ［PDF プレビュー］ | ［同期］。`"code_lens": "on"` で原稿の先頭に表示します。コードアクションからも選べます。 |
| [Neovim 0.11 以降](https://github.com/momota1029/yuami/tree/v0.2.0-preview.27/apps/neovim) | `:YumarkPreview` | `:YumarkSyncPreview` で差分確認、`:YumarkSync` で同期します。 |
| Fuzukue | 取り込んだ `.yu` を［執筆］で開きます。 | 最初は［対話］に `/tex papers/talk.tex` と入力します。次回からは［執筆］の［TeX 同期］を使います。 |

Zed の開発版は Rust を用意し、ZIP を展開したあと［Install Dev Extension］から
`extension.toml` のあるフォルダーを選びます。LaTeX 言語拡張と `yulang-lsp` の preview.15 以降も必要です。
すでに PATH 上にある版が優先される場合は、`lsp.yulang.binary.path` に新版の実行ファイルを指定します。

### 1 ページの和文原稿で同期を試す

次の見本は別々の空のフォルダーに `main.tex` として保存します。最初に TeX を同期し、
同じフォルダーの `main.yu` と対応表を使います。TeX 側を組むには upLaTeX と dvipdfmx を使います。

| 見本 | 同期後の操作 | もう一度同期した結果 |
|---|---|---|
| [列の幅と文字の指定](../examples/tex-sync-tables/main.tex) | `.yu` の `spread=80` を `spread=90` に変更 | 末尾の表の幅だけが本文幅の 9 割になります。 |
| [付録と補題の番号](../examples/tex-sync-appendix/main.tex) | TeX で節名「計算」を「評価」に、Yumark で「同じ数列」を「同じベクトル」に変更 | 両方の原稿に 2 か所の修正が入り、TeX の付録マクロとコメントは残ります。 |

付録の見本では、Fuzukue で対応表を使って TeX を書き出すと `app:calc` と `lem:bound` が残ります。
Yuami の CLI で `.yu` だけから TeX を作ると `sec_app_calc` と `lem_bound` になります。
どちらも参照番号は A と A.1 です。共著者の原稿を更新するときは、元の TeX と対応表を残して同期します。

## Mac で元のフォルダーを変えずに試す

[Mac のカード編集版](card-editor.md)の `Fuzukue Card Editor` フォルダーには、TeX 用の起動ファイルもあります。
`TeXを一括移行.command` を開き、原稿と図、定義ファイル、`output` を含むフォルダーを選びます。
`\begin{document}` がある原稿を探し、新しい作業コピーで対話の `/tex` を実行します。
分割した章を個別に試すには `TeXを移行.command` でファイルを選びます。
通常の対話と同じく、原稿の隣や `output/` などの参照 PDF を探します。
preview.24 以降では、選んだ原稿と同じ階層の `.temp/原稿名.pdf` もコピーします。ほかの隠しファイルは対象外です。

**preview.28 の移行で PDF の受信だけが止まる場合**

出力 PDF が 20 MiB を超えると、preview.28 の Mac カード編集版に同梱した診断スクリプトが
`pdf` の段階で止まることがあります。`report.json` の `saved` と `reopened` がともに
`true` なら、原稿はすでに保存され、再読み込みも完了しています。作業コピーを開き、［執筆］から PDF を書き出せます。

移行時の PDF 書き出しも試すには、`Fuzukue Card Editor` フォルダーを複製し、複製先の
`diagnose-v3-migration.py` だけを[修正版](../scripts/diagnose-v3-migration.py)に置き換えます。
GitHub ではファイルの「Download raw file」を使います。`.app` の中は変更しません。
複製先で `TeXを移行.command` を開き、既存の作業コピーがある場合は［新しく移行］を選びます。
修正版はサーバーの上限の 64 MiB まで受け取れます。編集を続けるときは、変更を保存したほうの作業コピーを開いてください。

最初の作業コピーは `~/Fuzukue TeX` に作ります。次の一括移行では名前に日時が付きます。
結果は `documents/study`、PDF は `preview`、保存・再読み込み・PDF 書き出しの成否は
`report.json` に入ります。`local-only.txt` は原稿の名前や本文を含むため、手元で確認します。

PDF 内に元ファイルを埋め込む指定があるとき、`report.json` には原稿ごとの指定数
（`attachment_requests`）、取り込んだ入力と同じパスの数（`attachment_inputs`）、
先頭の重複を取り除くと入力が一つに決まる数（`attachment_suggestions`）が入ります。
たとえば `figures/figures/a.pdf` に対する候補は `figures/a.pdf` です。
候補名は `local-only.txt` に記録します。自動で参照を書き換えたり、PDF にファイルを埋め込んだりはしません。

preview.24 以降で再移行するときは、以前の対応表で `.yu.bib` が生成時のままか調べます。
生成時と同じなら、新しいコピーで TeX の文献情報から作り直します。自分で変更した同名ファイルがある場合は、保存の前にその原稿の移行が止まります。

## 紙面を見るだけの場合

初めて試す場合は、[2 ページの見本](../examples/tex-sync/)のフォルダを手元にコピーします。
親の `main.tex`、記号を定義する `distances.sty`、証明の `sections/proof.tex` が入っています。
2 ページ目の証明は、入力した内容を保存せずに書き換えてプレビューできます。

親原稿と分割ファイルが入ったフォルダを開きます。
`papers/talk.tex` に `\input{parts/proof}` がある場合、`papers/parts/proof.tex` を開いても
親が一意に決まれば文書全体を組みます。日英の二つの親から参照する章は、確認したい親から開けます。

preview.26 では、章を個別に同期するとき、別の章が共通の定義や参照番号を得るために
そのファイルを読んでいても、同期先には選びません。
たとえば `one.tex` と `two.tex` を取り込む `main.tex` があり、先に `one.yu` だけを作った場合、
`two.tex` で同期すると隣に `two.yu` ができます。すでに `main.yu` があり、
`two.yu` がない場合は、本文を取り込んでいる `main.yu` と同期します。
保存時の自動取り込みでは、まだ対応のない章に新しい原稿を作りません。

たとえば `main.tex` が `appendix.tex` を読み、さらに `appendix.tex` が
`\input{index}` で索引を読み込む場合を考えます。preview.28 で索引を編集するときは、
親の `main.yu` か索引の `index.yu` を開いて同期します。ほかの版にも反映するには、
変更された `index.tex` を読み込む各原稿で同期します。

preview.28 より後の開発版では、中間の `appendix.yu` で索引の本文を編集しても、
対応する `index.tex` に書き戻せます。対象は、親原稿でこの章と索引を一度ずつ読み込み、
索引が章の中に収まる場合です。別の章でも同じ索引を読み込む場合は、
索引そのものを開いて編集します。共通の定義や参照番号を探すために読み込んだ
前後の章は、本文の同期先に含めません。

分割した章を開くときに特定の版を使うには、章の先頭に次のコメントを置きます。
たとえば `parts/intro.tex` と `editions/draft.tex` が同じ作業フォルダ内にある場合です。

```tex
% !TeX root = ../editions/draft.tex
```

親原稿が `\input{../parts/intro}` などでこの章を取り込んでいる場合に限り、
プレビューに指定した版の全体を表示します。章だけを変換するときも、同じ版から定義と参照番号を取得します。
先頭 32 行以内の、本文や命令より前のコメントに、章からの相対パスを拡張子 `.tex` まで書きます。
指定先を確認できない場合や、異なる版を重ねて指定した場合は、章を単独で扱い、対応表に理由を残します。
親原稿があとで届けば、保存後の同期で取り込めます。

分割した章を単独で変換すると、別の章を指す `\pageref` は、親原稿を組んで得たページ番号になります。
初回に番号を取得できなければ、`??` を置いて対応表の保留項目に記録します。
次の同期で番号を取得できれば、その箇所も更新します。
原稿や入力ファイルに変更がなく、取得済みの番号を再確認できない場合は、ファイルを変えずに同期を止めます。
この場合は親原稿を組める状態で、もう一度同期します。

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

VS Code で同じ節を 2 回読み込む場合は、親原稿の各 `\input{節のファイル名}` に
カーソルを置いて［Show Cursor in Preview］を実行すると、その回の先頭の本文に移動できます。
紙面のどちらの節をクリックしても、本文を書いた子ファイルに戻ります。
定義だけで本文がないファイルや、読み込みの回を区別できない場合には、移動先がないことがあります。

長い本は、両方の原稿で一度だけ現れる語や記号の並びを手がかりに、章の途中からでも位置を照合します。
同じ節を再掲する本では、照合できた見出しや本文の間に範囲を絞って探します。
この範囲での照合はプレビューに限ります。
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

### 同じ文字や数式をもう一方の原稿で開く

`--tex-sync --positions` に対応したサーバーとエディター拡張で使えます。
作業フォルダには親原稿とすべての節を含め、保存して同期してから本文の文字や
数式コマンドにカーソルを置きます。PDF の組版もファイルへの書き込みも行いません。

| エディター | 操作 |
| --- | --- |
| VS Code 拡張 0.3.28 | 右クリックかコマンドパレットで［TeX ↔ Yumark の対応箇所へ移動］ |
| Neovim | `:YumarkJump`。キーに割り当てるときは `<Plug>(YumarkJump)` |
| Zed など | 対応版の `yulang-lsp` と `window/showDocument` を使い、カーソル位置のコードアクションから［対応箇所へ移動］ |

[連立式の作例](../examples/tex-sync-equations/main.tex)では、証明中の `\eqref{eq:sum}` と
`\eqnum("eq_sum")` の間を移動できます。コマンド名の上でも引数の上でも、
相手の原稿でその参照全体が選択されます。同じ番号を本文と数式の両方で使うときも、
それぞれの呼び出しの位置を対応させます。

`main.yu` の `bb(R)` を選ぶと、`sections/proof.tex` で使った
`\R` に戻れます。親原稿の `\input` からは、展開された節の最初の対応先へ移ります。
同じ節を繰り返し取り込んだ場合は最初の対応先を使います。変換時に追加した構文や
対応を確かめられない文字には移動しません。変更があるときは先に内容を確かめて、
必要に応じて再読込、保存、同期を行います。

### 原稿が複数の TeX エンジンに対応しているとき

親原稿の先頭20行に `% !TeX program = uplatex` などの明示的な指定があれば、
ファイルを読み込む段階で `iftex` の条件分岐を選びます。たとえば
`\ifXeTeX ... \else ... \fi` では upLaTeX 用の後半だけを取り込みます。
もう一方の枝でしか読まない `\input` は不要です。
同期では選択した箇所の元の位置を使うため、共著者向けの分岐も原稿に残ります。

対象はグループの外に直接書かれた `\ifPDFTeX`、`\ifXeTeX`、`\ifLuaTeX`、
`\ifTUTeX`、`\ifpTeX`、`\ifupTeX` と各小文字表記です。
親原稿の指定は読み込まれる章にも適用されます。エンジン指定がない場合や
独自の条件マクロは、この仕組みで分岐を決めません。

### 図や計算結果が後から届いたとき

たとえば `papers/results/main.tex` に次の 3 行があり、初回同期では本文だけが届いたとします。

```tex
\input{generated/values.inc}
\includegraphics{generated/plot}
\lstinputlisting[firstline=2,lastline=8]{reference/demo.m}
```

後から `papers/results/generated/` に `values.inc` と `plot.png`、`papers/results/reference/` に
`demo.m` を置いて、親原稿を同期します。対応表の `project.awaiting_inputs` に記録された候補が
見つかると、本文や表に使った定義、図、抜粋したコードを取り込み直します。データ生成用のプログラムは
実行しません。自動取り込みが有効なエディタは、ファイルの作成通知が届いたときにも更新を確認します。
古い対応表で候補を特定できない場合は、親原稿を開いて手動で同期します。

移動前の `writing/results/generated/values.inc` が残っている場合も、同じ原稿のフォルダ名と
その下のパスを使って探します。ファイル名だけで別の原稿の素材を選ぶことはありません。
一度取り込んだ入力が消えた場合は同期を止めます。削除が意図したものなら TeX 側の参照も見直します。

### 執筆中に文書設定を変える

preview.27 以降では、［執筆］で原稿を開き、［文書設定］を押します。
設定は原稿の先頭に書き込まれ、プレビューも更新されます。本文とその選択範囲は残ります。
1回の変更ごとに通常の編集と同じ操作で取り消せます。

- ［行分割］と［改ページ］は独立して選べます。［自動］では括弧内の方式を使います。
  js・ltjs・bxjs 系と、`std::mark::js` の `article` と `xearticle` は各クラスの行分割と改ページを使います。
- ［分綴直後の改ページ］の［禁止］は `broken_penalty=10000`、［避ける］は
  `250`、［許可］は `0` です。［連続分綴］の［1行］は、2行続けて語を分けるのを防ぎます。
  分綴直後の改ページを許可しても、段落の先頭・末尾を守る規則は働きます。
- ［詳細設定…］では、複数のタブで変更した項目をまとめて反映できます。
  ［キャンセル］で編集内容を破棄できます。反映後は1回の取り消しですべて元に戻ります。
  ［このタブを標準に戻す］は表示中のタブだけに作用します。
- ［設定の行へ］を押すと、原稿の先頭にある引数を直接編集できます。
  式で決めた値はボタンで上書きしません。独自の関数で文書を組み立てる原稿、
  コメントを引数の間に置いた設定、64 KiB を超える前置きもソースで編集します。

#### 欧文の article を取り込む

preview.28 以降では、LaTeX の `article` の用紙と行送りを
`std::mark::js` で扱います。文書設定の［Latin Modern］で欧文と数式の書体を選べます。

| 元の TeX | Yumark の呼び出し例 |
|---|---|
| `\documentclass{article}` | `article(manuscript::get())` |
| `\documentclass[11pt]{article}` と `\usepackage{lmodern}` | `article(size=11, lmodern=true, manuscript::get())` |
| `\usepackage{fontspec}` | `xearticle(english=true, manuscript::get())` |
| `\usepackage{xeCJK}` | `xearticle(manuscript::get())` |

**書き出した LaTeX のエンジンは文書の種類に合わせます。**
`xearticle` は、本文がすべて欧文でも `\usepackage{fontspec}` を保ちます。
日本語の最後の一文字を消しても、引き続き XeLaTeX で組めます。
pdfLaTeX で組む欧文原稿は `std::mark::js` の `article` を使います。
Yumark からの直接プレビューにはどちらのエンジンも必要ありません。

preview.27 で同期した欧文原稿は、更新後の最初の同期で `.yu` の文書設定と対応表が変わる場合があります。
たとえば標準の `article` では、`use std::mark::article::*` が `use std::mark::js::*` に変わります。
変更前のファイルは `Fuzukue-backups` に残ります。

元の PDF と改行位置を照合するときは、同じエンジンとフォントで組みます。
たとえば `microtype` を使った欧文原稿では、pdfLaTeX で文字幅を少し縮めて
1 行に収めた見出しが、XeLaTeX では単語の途中で分かれて 2 行になることがあります。
既存の TeX と同期する場合は、元のプリアンブルとビルド手順をそのまま使えます。

**preview.28 より後の開発版の二段組**

`\documentclass[a4paper,11pt,twocolumn]{article}` を同期すると、
`article(stock="a4", size=11, columns=2, manuscript::get())` に対応します。
標準の段間は 10 TeX ポイントです。たとえば `\setlength{\columnsep}{14pt}` を
使うと `gutter=14` が加わります。`article` の `b5paper` は ISO B5、
和文の `jsarticle` の `b5paper` は JIS B5 です。

余白や本文幅を指定しなければ、再出力する LaTeX でも `article` クラスの設定を使います。
タイトルが 2 段にまたがる場合も、左右の本文はそれぞれの段幅で組まれます。
番号付きの見出しが折り返すと、2 行目は見出しの文字にそろいます。

標準の欧文は Computer Modern の寸法を使い、再出力する LaTeX でもその書体を保ちます。
プレビューと直接生成する PDF は、同梱の Latin Modern の字形を使います。
`\usepackage[T1]{fontenc}` だけでは書体を切り替えません。
欧文の `article` で `parskip` を省くと、段落の間隔は通常 0 pt で、
ページを揃えるときに LaTeX 標準の `0pt plus 1pt` と同じ伸びを使えます。
`parskip=0` と書くと、段落の間隔は 0 pt に固定されます。
同じ名前でも、`use std::mark::article::*` で読み込んだ従来の `article` は文字数と行数を使う一般文書です。
ブラウザーの文書設定に読み込む場合も、先頭の `use` 行を含めて原稿を開くと区別できます。

#### 和文の付録で見出しと参照の番号を分ける

`jsarticle` で「付録A」を見出しにだけ付けるときは、次のように書きます。
本文で `付録` を付けるかどうかを参照ごとに選べます。

```yu
use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
use std::mark::ams::theorem::*
use std::mark::js::*
use std::mark::print::*

my lemma = newtheorem("補題", "lemma", "section")
jsarticle(margin=19, folio="none", manuscript::get())

...

#:body 測定結果

付録\number_ref:calc;の補題\number_ref:estimate;を使う。

\appendix(heading_only=true, "ja")

#:calc 計算

\lemma(ref="estimate"):
    $ || x ||_2 <= || x ||_1 $ が成り立つ。
```

見出しは「付録A 計算」、本文は「付録Aの補題A.1を使う。」になります。
書き出す LaTeX では `\appendix` 以降の節番号と見出しの表示を分けます。
相互参照を確定するには upLaTeX を 2 回実行します。

#### 和文の AMS 論文

［詳細設定…］の［基本］で［和文の字幅と間隔］を選びます。
たとえば upLaTeX の字幅を使うときは、原稿に次のように書きます。

```yu
amsart(size=11, japanese="uplatex", manuscript::get())
```

［pLaTeX］は `japanese="platex"` です。［自動］は既定のフォント選択を使います。
欧文、数式、見出しは AMS の設定を保ちます。jsclasses にはそれぞれのクラスの設定を使います。
移行時は原稿の `% !TeX program` や文書クラスの指定を優先し、明示がなければ
和文と DVI の設定から推定します。元 PDF と句読点や改行位置が違う場合はこの欄で切り替えられます。
TeX に書き戻した後は、先頭のコメントで指定したエンジンで組版し、dvipdfmx で PDF にします。

#### AMS の数式と欧文の字間

［数式・字間］で式番号を通し番号にするか節ごとに振るか、番号を左右どちらに置くかを選べます。
たとえば次の指定では、各節の式に 1.1、1.2、2.1 のように右側に番号が付きます。

```yu
amsart(equations="section", tags="right", manuscript::get())
```

同期すると、TeX の主ファイルでは `\numberwithin{equation}{section}` と
`\documentclass[reqno]{amsart}` に対応します。すでに `leqno` や `reqno` があれば、
その部分だけを変更します。通し番号に戻すと、節ごとの番号付けを指定する
`\numberwithin` または `\counterwithin` を外します。元のコメントと改行は残ります。
複数の指定が重なる場合やマクロで番号を制御している場合は、TeX 側で変更して同期します。

［波括弧の空きに mathtools を使う］は、`underbrace` と `overbrace` の式に接する側を
0.7ex、外側を 0.5ex にします。既定の空きは両側とも 3pt です。
元の TeX で `mathtools` を読み込んで波括弧を使っている場合は、移行時にこの設定を引き継ぎます。
設定を外して同期しても、定義記号 `\coloneqq` などに必要な `mathtools` は残ります。
同期では `\let\underbrace\LaTeXunderbrace` と `\let\overbrace\LaTeXoverbrace` を
主ファイルの本文の前に追加します。もう一度有効にすると、この2行を外します。
片方だけを変更した原稿や独自の定義がある原稿では、TeX 側で調整します。

［欧文の行端と字幅］では句読点のぶら下げと字幅調整を選べます。両方を使う指定は
`microtype=true` です。pLaTeX・upLaTeX ではこのパッケージが働かないため、
これらのエンジンや DVI 用ドライバーの指定がある原稿では、自動で有効にしません。

`\mathsf{x_i+y+\mathcal{P}}` は `$ sans(x_i+y+cal(P)) $` と書けます。
添字の `i` もサンセリフ体で、`P` は内側で指定した花文字のままです。
`sans(Cov)` は従来どおり3文字の名前をまとめて扱います。
`\mathrm{Sep}` は `upright(Sep)` に移り、数式の立体を保ちます。
文章の `"Sep"`、演算子の `op("Sep")` と区別して TeX に戻せます。
共著者が `\newcommand{\Kw}[1]{\mathsf{#1}}` を使っている原稿では、たとえば
`Kw(z_k+bb(R))` の添字だけを変えて同期すると、元の `\Kw` を残して引数を更新します。

AMS 論文と `article`、和文の js 系クラスでは、数式の `:` は TeX の関係記号に合わせます。写像の `\colon` は `colon` と書き分けます。

| 元の数式 | 編集する Yumark |
|---|---|
| `f:X\to Y` | `$ f:X -> Y $` |
| `g\colon X\to Y` | `$ g colon X -> Y $` |
| `U_{1:k}` | `$ U_(1:k) $` |
| `A\coloneqq X` | `$ A:=X $` |
| `x\Bigm\vert y` または `x\mathrel{\Big\vert}y` | `$ x Big(mid) y $` |
| `x\Big\vert y` | `$ x Big(bar) y $` |
| `\left\{x\middle\vert P(x)\right\}` | `$ lr(brace.l x middle(bar) P(x) brace.r) $` |
| `\min_l\big\{x\big\}` | `$ limits("min")_l thin big(brace.l) x big(brace.r) $` |
| `\min_l\bigl\{x\bigr\}` | `$ limits("min")_l big(brace.l) x big(brace.r) $` |
| `\operatorname*{ess\,sup}_m` | `$ limits("ess sup")_m $` |
| `P\iff Q` | `$ P iff Q $` |
| `P\implies Q`、`P\impliedby Q` | `$ P implies Q $`、`$ P impliedby Q $` |
| `A\not\longrightarrow B` | `$ A arrow.r.long.not B $` |
| `A\not\Longleftrightarrow B` | `$ A arrow.l.r.double.long.not B $` |
| `x\hspace{38mm}y` | `$ x hspace(38mm) y $` |
| `\textstyle a,b` | `$ inline(a comma b) $` |
| `\#T` | `$ hash T $` |
| `1,2,\dots`、`a+\dots+b` | `$ 1,2,dots $`、`$ a+dots+b $` |
| `\ldots`、`\cdots` | `$ dots.h $`、`$ dots.h.c $` |
| `x\bmod n` | `$ x bmod n $` |
| `b\mod{n}`、`b\pmod{n}` | `$ b modulo(n) $`、`$ b pmod(n) $` |
| `\operatorname{mod}` | `$ op("mod") $` |
| `{\genfrac{[}{]}{0pt}{}{n}{k}}_{q}` | `$ brack(n,k)_(q) $` |

角括弧で囲む二項係数 `brack(n,k)` は、TeX に書き出すと `\genfrac{[}{]}{0pt}{}{n}{k}` になります。
再度取り込んでも添字は係数全体に付きます。第4引数に `0`、`1`、`2`、`3` がある場合は
それぞれ `display`、`inline`、`script`、`scriptscript` で大きさを保ちます。

`iff`、`implies`、`impliedby` では、長い二重矢印の両側に 5mu ずつ空きを加えます。
`\Longleftrightarrow` などの矢印には従来の `arrow.l.r.double.long` などを使います。
長い矢印を否定するときは末尾に `.not` を付けます。左向きは `arrow.l.long.not`、
二重の左向きは `arrow.l.double.long.not` です。TeX に戻しても長さと向きを保ちます。
以前の移行で短い `arrow.r.not` になった箇所は、元の TeX が `\not\longrightarrow` なら `arrow.r.long.not` に変更します。

`inline` の引数の中では、数式のコンマを `comma` と書くと、TeX に `,` で戻ります。
通常の `$ a,b $`、本文書体の `$ a "," b $` もそのまま使えます。
`hash` は定理の中でも立体の数式書体を使い、`"#"` は本文の書体を使います。
`dots` は次の記号に応じて点の高さと空きを選びます。TeX に戻してから加算記号をコンマに直しても、`\dots` のままなので点の高さが変わります。
以前の変換で `dots.h` や `"#"` になった箇所は、原本から再変換するか、対応する数式を編集してください。
`\min_l\big\{` で演算子と括弧の間に入る 3mu の空きを `thin` で表します。
独立した TeX を書き出すと `\min_{l} \, \bigl\{` になります。
`\bigl` を指定した箇所や、既に `\,` を入れた箇所には空きを追加しません。

`middle(bar)` は `lr` の両端と同じ基準で伸縮します。`\middle|` と `\middle\vert` はどちらもこの書き方に変換します。
例えば `lr(brace.l x middle(bar) P(x) brace.r)` を TeX に書き出すと `\left\{x\middle|P(x)\right\}` になります。
以前の移行で `mid` になった箇所は原本の `\middle` を確認して置き換えます。
`\mid` から移した関係記号は `mid` のままです。

`bmod` は二項演算子です。添字の中でも左右に 5mu ずつ空きます。
以前 `\bmod` を変換して `quad upright(mod)quad` などになった場合は、原本を確認して該当箇所を `bmod` に直すか再変換してください。

以前の変換では `:` と `\colon` が同じ `:` になることがありました。既存原稿で
写像の空きを保ちたい場合は、元の TeX の `\colon` に対応する箇所だけを `colon` に変更します。
集合や添字の `:`、定義記号 `:=` はそのまま使えます。

#### 変更履歴が付いた論文

`latexdiff` の削除と追加を残すときは、削除前の式と追加後の式をそれぞれ独立に編集できます。
括弧や添字の途中で変更が切り替わるときも、両方の式を組み立ててから変換します。
AMS の番号なしの式では、二つの式の間を通常の空白で区切ります。
削除コメントにだけある `\quad`、`\qquad` は、復元した旧式の中で
`thick` に短縮します。本文で有効な空きの指定はそのまま残ります。
式を別の行に置く場合があるため、差分の PDF は原本とページ数が違うことがあります。

削除した節に `\addtocounter{section}{-1}` が続くときは、番号付きの見出しに続けて
`\add_counter("section", -1)` を出力します。元の節番号に戻したあとも、
節ごとの小節番号、定理番号、式番号は新しく始まります。
削除した見出しの文字が `%DIFDELCMD` のコメント内だけにある場合、
元の PDF で見えていた番号を `\subsection_title(numbered=true)[]` のように残します。
本文に表示する文字を加えるには、空の角括弧の中に書きます。

#### 同じ原稿で2種類の組み方を比べる

たとえば AMS 論文で行分割だけを比較するには、［基本］で［基本の組み方］を
［TeX］、［行分割］を［Yumark］、［改ページ］を［基本に従う］にします。
画面の下部に、選択を反映したときの行分割・改ページ・別行数式の方式が表示されます。
［行分割］を［基本に従う］に戻すと、行分割も TeX 式に戻ります。

```yu
amsart(
    line_breaks="yumark",
    tolerance=350,
    balance=line_balance(consecutive=950),
    manuscript::get()
)
```

この例では、［Yumark の行分割］で連続分綴の加点を 950、
［TeX の行分割］で分綴ありの許容値を 350 にしています。
方式を切り替えても双方の設定は原稿に残ります。LaTeX には
`\tolerance=350` を書き戻し、`balance` は Yumark だけで使います。

［改ページ］と［分綴］では、ボタンの選択肢にない数値も指定できます。
［図表］は AMS 論文で使えます。空欄に薄く表示される値は標準値です。
数値の欄を空にして反映すると、その引数を原稿から取り除きます。
たとえば `in_text_sep=0` は余白なし、`in_text_sep=12` は 12 pt 固定、
空欄は紙面に応じて伸び縮みする標準の間隔です。

#### 文字サイズと行送りを一緒に変える

［詳細設定…］の［版面］で数値を入力します。変更後の値を組み合わせて検査するので、
文字サイズと行送りをどちらから変えてもかまいません。
たとえば AMS 論文を 12 pt にすると、行送りは自動か 14 pt 以上にできます。
本文幅が変わるときは［図表］の説明文が左右の字下げの間に入るかも検査します。

| 文書 | ［版面］で設定できる値 |
| --- | --- |
| `amsart` | 本文の大きさ・行送り・字下げ（pt）、余白（mm）、最終試行の伸び（em） |
| `write_japanese` | 全角1字の幅・行送り（bp）、1行の字数、行数、字下げ（字） |
| `article` | 文字サイズ・行送り・字下げ（bp）、行の幅（10 bp 単位）、行数 |
| js・ltjs・bxjs 系、`xearticle` | 文字サイズ（pt）、段数、余白（mm）、行送りの倍率、段落間隔・字下げ（pt）、最終試行の伸び（em） |

1 bp は 1/72 インチ、TeX の 1 pt は 1/72.27 インチです。
四辺の余白を別々に決めた原稿では、一律の余白の欄は使いません。
個々の値は［設定の行へ］から変更できます。

Fuzukue の和文原稿では［英文の分綴］と［Latin Modern］を別々に選べます。
下の例は1行35字、1ページ34行、段落冒頭2字下げの設定です。欧文に Latin Modern を使い、
行分割を TeX 式、改ページを標準の Yumark 式にしています。和文の書体は変わりません。

```text
write_japanese(
    running="日英の組版",
    em=11, chars=35, lines=34, leading=19, indent=2,
    line_breaks="tex", english=true, lmodern=true,
    manuscript::get()
)
```

このひな形の `em` は全角1字の大きさ、`leading` は行送りです。単位はどちらも bp です。
書き出した TeX では XeLaTeX の欧文フォントと分綴を使います。手元での分綴や欧文書体の
選択は TeX のプリアンブルに追加されません。

### ブラウザーで文書設定を編集する

[文書設定を組み立てる](../scripts/tex-layout.html) を保存し、ブラウザーで開きます。
この HTML ファイルはオフラインで使えます。設定をすべて反映するには preview.27 以降を使います。

1. 新規なら文書クラスを選びます。既存の原稿では「今の設定を読み込む」で
   UTF-8 の `.yu` を開きます。文書設定の呼び出しだけを貼り付けることもできます。
2. 基本の組み方、行分割、改ページ、用紙、分綴などを調整します。TeX から値を移すには
   「TeX の設定を貼る」に `\tolerance=600\brokenpenalty=10000` のように入力し、
   変更前後を見て「設定に反映」を押します。下表の改行・改ページ用の整数指定14項目に対応します。
   AMS 論文では、図表の説明文の寸法3項目も pt または pc で取り込めます。
   マクロや条件分岐を含む場合は取り込みを止め、行番号を表示します。
3. 文書設定をコピーして原稿に戻すか、設定を反映した `-layout.yu` を保存します。
   ファイルを読み込んだ場合は本文を含むコピー、呼び出しだけの場合はひな形になります。
   元の原稿と対応表は変更しません。既存の TeX と同期するときは、設定を元の `.yu` に戻してから同期します。

対象は `amsart`、`article`、`write_japanese`、js・ltjs・bxjs 系、`xearticle` の13種類です。
原稿では `...` の直前にある1つの呼び出しを読みます。末尾の引数は `manuscript::get()`、
編集する値は直接書いた数値・文字列・真偽値または `line_balance(…)` にします。
入力したコードは実行しません。和文の禁則や使える項目はクラスによって変わります。

### AMS の体裁を保ちながら組み方を選ぶ

次の文書設定は preview.27 以降で利用可能です。原稿の先頭にある
`amsart(..., manuscript::get())` で、変更したい項目だけを指定します。
既存の `size` や `tags` などは残します。共著者の TeX にも反映する設定と、
自分の Yumark で使う処理の選択を同じ場所に書けます。

```text
amsart(size=11, layout="yumark", line_breaks="tex",
       leading=16.25, indent=8, emergency_stretch=2,
       ragged_bottom=true, manuscript::get())
```

この例では英文の行分割は TeX 式、改ページは Yumark 式です。
`layout` の初期値は `amsart` なら `"tex"`、通常の `article` なら `"yumark"` です。
`line_breaks`、`page_breaks`、`display_breaks` は個別に指定でき、`"auto"` なら `layout` に従います。
この選択と `hyphen_patterns` は Yumark 側だけの設定です。これらだけを変えて同期すると
選択を対応表に記録し、TeX 本文やプリアンブルには触れません。
TeX 側で後から段落を更新しても選択は残ります。

たとえば本文だけ Yumark 式で折り返し、改ページと別行数式は TeX 式、分綴辞書は
AMS にするには、［詳細設定］の［基本］でそれぞれを選びます。原稿では次のように書けます。

```yu
amsart(layout="yumark", page_breaks="tex", display_breaks="tex",
       hyphen_patterns="ams", manuscript::get())
```

単独の長い数式を本文幅に収めたいときは［別行数式］を［Yumark（折り返す）］にします。
［TeX（余白も使用）］は、二項演算子の前後を詰めても収まらないときに右余白を使います。
通常は左右のページとも紙の両端に 1 em ずつ残します。
番号のない式が右余白だけでは収まらない場合、文字の大きさを保って 1 行に収まるなら、必要な分だけ最大 1 em 左に寄せます。
`overfull="tex"` を明示すると、式の左端を保ち、用紙に収まる限り右端の 1 em も使えます。
たとえば `jsarticle(size=11, overfull="tex", manuscript::get())` と指定します。
TeX 式で組む本文のはみ出しにもこの指定が効きます。［Yumark（折り返す）］を選んだ別行数式や
表の幅、枠内の数式にはこの追加の余白を使いません。
段組みや表の中では隣の列の幅を使いません。式自体に折り返せる演算子や空きが
ない場合は、式を複数の行に分けてください。

| AMS の設定 | 原稿での意味 | 対応する LaTeX |
| --- | --- | --- |
| `leading=16.25` | 行送りを TeX ポイントで指定。11 pt の標準は 13 pt | `\linespread{1.25}` |
| `indent=8` | 段落の字下げを TeX ポイントで指定 | `\normalparindent`、`\parindent` |
| `caption_indent=18.5` | 複数行になる図表の説明文の左右の字下げ | `\captionindent` |
| `above_caption_skip=7.5` | 図とその下の説明文の間隔 | `\abovecaptionskip` |
| `below_caption_skip=6` | 表の上の説明文と表本体の間隔 | `\belowcaptionskip` |
| `in_text_sep=8` | 本文中の図表の前後の間隔 | `\intextsep` |
| `text_float_sep=10` | ページ上部の図表と本文の間隔 | `\textfloatsep` |
| `float_sep=4` | ページ上部に続けて置いた図表どうしの間隔 | `\floatsep` |
| `emergency_stretch=2` | 行が収まらない場合に使う語間の伸びを em で指定 | `\emergencystretch` |
| `ragged_bottom=true` | ページ下端をそろえるために縦の空きを広げない | `\raggedbottom` |
| `hyphen_pages=true` | 分綴した語の途中でも改ページを許可 | `\brokenpenalty=0` |
| `broken_penalty=250` | 分綴した語の途中での改ページを少し避ける | `\brokenpenalty=250` |
| `lmodern=true` | 欧文の字幅と語間、数式の数字・太字・大型演算子などに Latin Modern の寸法を使う | `\usepackage{lmodern}` |
| `microtype=true` | 欧文の行端と字幅の両方を調整 | `\usepackage{microtype}` |
| `protrusion=true` | 行端のみを調整 | `\usepackage[expansion=false]{microtype}` |
| `expansion=true` | 字幅のみを調整 | `\usepackage[protrusion=false]{microtype}` |

書体の選択と行端・字幅の調整は独立しています。たとえば `\usepackage{lmodern,microtype}`
を pdfLaTeX 用に取り込むと `lmodern=true, microtype=true` になります。
欧文の `article(...)` でも `amsart(...)` と同じ三つの指定で、行端・字幅の調整を選べます。
たとえば 12pt の原稿でも、`lmodern=true` なら総和記号や大きな括弧には 10pt 固定の
拡張フォントの寸法を使います。添字や数式軸は本文のサイズに従います。記号の輪郭には
内蔵書体を使うため、TeX のフォントで出力した線と異なる場合があります。
TeX 式の行分割で字幅の調整を有効にしたときは、最大 ±2% 調整します。
文中数式の $f(123)+x=0$ では、本文と同じように数字、丸括弧、加号、等号を調整します。
イタリック体の変数、添字、分数、リンクを含む箱、別行数式、等幅のコードは幅を保ちます。
同期するとき、ほかのパッケージとの併記や追加オプションがある場合は宣言を残し、
プリアンブルの `\microtypesetup` で調整します。オフに戻してもパッケージは読み込んだままにします。
文中の局所的な切り替えや独自のフォント設定は取り込みません。

**XeLaTeX と改行をそろえる場合**

XeLaTeX は `microtype` の字幅調整を行いません。preview.28 では、行端を調整する
原稿の `microtype=true` を `protrusion=true` に変えて同期できます。
元の TeX では `\microtypesetup{protrusion=true,expansion=false}` が有効になります。

preview.28 より後の開発版では、`article` や `amsart` の先頭に
`% !TeX program = xelatex` と書いておくと、`\usepackage{microtype}` から
`protrusion=true` を取り込みます。行端も無効にしていれば、どちらも有効にしません。
エンジン指定のない通常の `article` は従来どおりです。この指定は `fontspec` を追加しません。
独立した TeX として書き出した場合も、元と比べる際は同じエンジンを選んでください。

自動分綴や複合語のハイフンの直後では、標準でページを分けません。明示した改ページは残ります。
`broken_penalty` は −9999 から 10000 までの整数で、`hyphen_pages` より優先します。
10000 は禁止、0 なら追加のペナルティはなく、負の値はそこでの改ページを優先します。
この指定と `emergency_stretch` は和文の `jsarticle`、`jsbook`、`jsreport` と各 ltjs 版でも同期できます。
TeX を読み込むときは文書全体に適用される直接の指定を順に読みます。
単独行の単純な指定は値だけを更新し、指定がなければ本文の直前に追加します。
コメント、局所的なグループ、無効になっている分岐、未使用のマクロ定義は更新しません。
複雑な式や条件の値は推測せず、書き戻した結果を再度取り込んで確認できない場合は同期を止めます。

1ページだけ長くする `\enlargethispage{2\baselineskip}` は `\enlarge_page(lines=2)` になります。
段落の間に置くと、そのページの本文領域が2行分広がります。`\enlargethispage{-3pt}` は
`\enlarge_page(points=-3)` です。星付きの指定は `compact=true` を付けて書き出します。
プレビューでは1段組で下余白の範囲まで広がり、次のページから通常の高さに戻ります。
レジスタを使った複雑な長さは移行結果に確認事項として残ります。

### 図表の説明文の余白を変える

AMS 論文の標準では1行の説明文を中央に置き、長い説明文は左右を 36 pt ずつ
字下げします。図の下と表の上の間隔はどちらも 12 pt です。次の設定では、
行分割に TeX 式、改ページに Yumark 式を使い、3つの寸法を変更します。

```text
amsart(page_breaks="yumark", caption_indent=18.5,
       above_caption_skip=7.5, below_caption_skip=6, manuscript::get())
```

3つの値は TeX ポイントで 0〜120 の範囲です。左右の字下げの合計は本文の幅より
小さくします。ブラウザーでは「図表の説明文」を開きます。「TeX の設定を貼る」で
`\captionindent=2pc` と `\setlength{\abovecaptionskip}{7.5pt}` をまとめて入力すると、
字下げを 24 pt、図の間隔を 7.5 pt に変更します。

TeX に戻すと標準から変更した寸法が `\setlength` になります。改ページ方式の選択は
Yumark 側に残ります。同期で取り込むのはプリアンブルの文書全体に対する固定寸法です。
マクロの引数、条件分岐の中の指定や、伸縮量を含む寸法は取り込みません。

### 図表と本文の間隔を変える

「図表と本文の間隔」で指定する値も 0〜120 TeX pt です。
空欄は AMS の標準値に従います。0 を入力すると該当する間隔がなくなります。
説明文と図や表の間隔は「図表の説明文」で別に設定できます。

```text
amsart(in_text_sep=8, text_float_sep=10, float_sep=4, manuscript::get())
```

たとえば `\intextsep=1pc` を読み込むと `in_text_sep=12` になります。
標準の自然長と同じ 12 pt でも、この指定は伸縮しません。設定を消して同期すると、
TeX の対応する寸法も標準の `12pt plus 6pt minus 4pt` に戻ります。

AMS の TeX 式改ページでは、`\figure_block(place="t")` はページ上部への
配置を優先します。`place="htbp"` では、収まらなかった図を次のページに
送って、図の後の本文を前のページの残りに組めます。`place="H"` は原稿の順を
保ちます。Yumark 式の改ページでは原稿の順に組み、TeX に書き戻すときは
どちらでも配置指定を保持します。

### 段落がページをまたぐ位置を調整する

たとえば、和文で段落の先頭や末尾に1行だけ残るのを避けたいときは、
次の2項目を既存の文書設定に加えます。

```text
ltjsarticle(size=11, club_penalty=10000, widow_penalty=10000, manuscript::get())
```

AMS の論文でページの選び方を Yumark 式にし、段落末尾の1行を必要に応じて
次のページに送るときは、次のように書けます。英文の行分割は TeX 式のままです。

```text
amsart(layout="yumark", line_breaks="tex", widow_penalty=150, manuscript::get())
```

| 改ページする位置 | Yumark | LaTeX | AMS の初期値 | js・ltjs 系の初期値 | 通常の article の初期値 |
| --- | --- | --- | ---: | ---: | ---: |
| 段落の1行目の後 | `club_penalty` | `\clubpenalty` | 10000 | 150 | 10000 |
| 段落の最終行の前 | `widow_penalty` | `\widowpenalty` | 10000 | 150 | 10000 |
| 別行立て数式の直前にある本文の最終行の前 | `display_widow_penalty` | `\displaywidowpenalty` | 50 | 50 | 10000 |

本文の直後に数式が続く場合は `display_widow_penalty` を `widow_penalty` の代わりに使います。
値の範囲は −9999～10000 です。2行の段落では先頭と末尾の値が同じ境界にかかります。
行末で語を分割していれば `broken_penalty` も加算します。たとえば 150 と 9850 が
重なると合計10000で改ページを禁止します。単独で10000を指定した箇所も常に保護されます。

和文 js・ltjs 系の参考文献では、Yumark の直接出力も各項目の先頭と末尾に
それぞれ最低 4000 を使います。2行の文献を途中で分ける場合は合計 8000 以上になります。
本文でそれより強い制限を指定した場合は、その値を保ちます。

AMS と和文の同期では、プリアンブルの `\clubpenalty=10000\widowpenalty=10000` のような
連続した整数指定も認識します。一方だけ変更したときはその数字だけを書き換えます。
通常の `article` は Yumark の直接指定と LaTeX への書き出しに対応します。

### 行の折り返しと分綴を調整する

単語の途中で行を折り返してもページは分けたくないときは、標準の設定のままで使えます。
辞書による自動分綴を止めて、`finite-dimensional` のような語のハイフンでだけ
折り返す場合は、次のように指定します。

```text
amsart(hyphen_penalty=10000, emergency_stretch=2, manuscript::get())
```

自動分綴は許して複合語のハイフンでの改行を止めたい場合は、
`explicit_hyphen_penalty=10000` と指定します。この2つの禁止指定は Yumark 式の英文にも効きます。
改行する位置のペナルティと連続する行の評価は、TeX 式の行分割で使います。

AMS 論文で段落ごとに調整する場合は、次のように対象の段落だけを字下げします。

```text
\emergency_stretch(1.5):
    The two groups have orders given in the table above by just the integers 1234567890 and 314159.

The document setting applies here.
```

通常の改行で収まらない場合に、1段落目では行あたり 1.5 em の追加の伸びを見込んで改行を選び直します。
2段落目では文書の設定に戻ります。TeX から移すときは、
`{\emergencystretch=1.5em ...\par}` のように段落の終わりまで波括弧で囲みます。
`\par` の前で括弧を閉じると、TeX が改行を決める時点で元の設定に戻っているため、
この段落指定には変換しません。

TeX 式の英文では、空白を挟まない `North--South` や `North---South` も
ダッシュの直後で改行できます。この位置には `explicit_hyphen_penalty` が効きます。
改行しても行末にはダッシュを一つだけ印刷します。

TeX 式の英文と、書き出した LaTeX では、参考文献のページ範囲 `397--423` も
ダッシュの直後で折り返すと `broken_penalty` の対象になります。初期値の `10000` ではその位置で改ページしません。
和文の `jsarticle` から直接 PDF を作るときは、このダッシュで改ページすることがあります。
元の LaTeX が `\brokenpenalty=100` で、再出力でもこの位置で改ページを許したい場合は、
`jsarticle(broken_penalty=100, manuscript::get())` と指定します。分綴した英単語にも同じ値が効きます。

英語の分綴辞書は［基本］の［英語の分綴辞書］または文書の `hyphen_patterns` で選べます。
段落の `patterns="auto"` は文書全体の設定を使い、文書全体も自動なら行分割に合わせて選びます。
Yumark 式は `"yumark"`、TeX 式は `"tex"`、AMS 論文の TeX 式はクラス固有の
例外を含む `"ams"` です。たとえば次の段落だけ AMS の辞書を使い、
`Gaussian` を途中で分けずに組むには次のように書きます。

```text
\language("en", patterns="ams", exceptions=["Gaussian"]){

Every nonempty family contains a Gaussian measure.

}
```

個別の例外は辞書より優先します。辞書の選択は Yumark の PDF に効きます。
LaTeX への書き出しでは自動分綴の候補を本文に埋め込まず、出力先の辞書に委ねます。

| Yumark | TeX | 初期値 | 範囲 | 役割 |
| --- | --- | ---: | ---: | --- |
| `pretolerance` | `\pretolerance` | 100 | -1〜10000 | 分綴なしの許容値。−1 で最初の試行を省略 |
| `tolerance` | `\tolerance` | 200 | 0〜10000 | 分綴を含む試行での許容値 |
| `line_penalty` | `\linepenalty` | 10 | -9999〜10000 | 各行で一定の加点 |
| `hyphen_penalty` | `\hyphenpenalty` | 50 | -9999〜10000 | 辞書による自動分綴 |
| `explicit_hyphen_penalty` | `\exhyphenpenalty` | 50 | -9999〜10000 | 複合語に書かれたハイフン直後の改行 |
| `relation_penalty` | `\relpenalty` | 500 | -9999〜10000 | 文中数式の関係記号の直後 |
| `binary_penalty` | `\binoppenalty` | 700 | -9999〜10000 | 文中数式の二項演算子の直後 |
| `adjacent_demerits` | `\adjdemerits` | 10000 | -100000000〜100000000 | 隣り合う行の詰まり具合の大きな差 |
| `double_hyphen_demerits` | `\doublehyphendemerits` | 10000 | -100000000〜100000000 | 連続する分綴 |
| `final_hyphen_demerits` | `\finalhyphendemerits` | 5000 | -100000000〜100000000 | 段落の最終行にまたがる分綴 |

AMS と和文の両方で、プリアンブルに直接書かれた整数を同期できます。
TeX から移すときは同じ設定の最後の指定を読み、初期値と同じ引数を省略します。
たとえば `\pretolerance=-1\tolerance=600` は `pretolerance=-1, tolerance=600` に対応します。
後者だけを変更すれば、前者の表記や後ろのコメントは残ります。
初期値に戻すには Yumark 側で引数を削除します。

プリアンブルの `\sloppy` からは改行に関係する `tolerance=9999` と
`emergency_stretch=3` を取り込みます。`\fussy` ならそれぞれ 200 と 0 に戻ります。
その後の代入は個別に反映します。グループ内の指定を文書全体には広げません。
同期で値を上書きする場合も、元の `\sloppy` や `\fussy` は残します。

TeX 式で最後まで改行の候補が残らない場合の動作は、`overfull` で選べます。
初期値 `"auto"` は欧文で TeX と同様にはみ出しを許し、和文では通常は全角の半分まで許します。
`"tex"` は通常の和文段落でも TeX と同様に最後の候補を残します。
`"reflow"` なら、語間の許容値を緩めて行の切れ目を探し直します。
この指定は Yumark 側だけに残ります。分割できない長い単語や図表には、別途幅の調整が必要になる場合があります。

### 自分の Yumark で英文の分綴を減らす

共著者へ渡す TeX の設定を保ちながら、手元の PDF で分綴を減らせます。
`amsart` の改ページはそのままにして、行分けだけを Yumark 式にする例です。

```yu
amsart(line_breaks="yumark",
       balance=line_balance(hyphen=4000, consecutive=15000),
       manuscript::get())
```

`line_balance` は段落全体で改行候補を比べるときに、行ごとに加える値を決めます。
初期値は `line=100`、`hyphen=100`、`consecutive=650` です。
それぞれ 0〜100000000 の整数で、値を大きくするほど行数の増加、単語の分割、連続する分割を避けます。
連続して分割した行には `consecutive` だけを分割のコストとして加えます。
単語を自動で分けること自体を禁止するには `hyphen_penalty=10000` を使います。
ページをまたぐ分割だけを禁止する場合は、初期値の `broken_penalty=10000` を残します。

`balance` は `article(english=true, ...)` にも指定できます。
TeX 式の行分けを選んでいる間は効きません。同期しても共著者の TeX に追加されず、
相手の編集を取り込んだ後も Yumark に残ります。

### 行末のハイフンを連続2行までにする

```yu
amsart(hyphen_limit=2, manuscript::get())
```

この上限は TeX 式と Yumark 式のどちらでも英文本文に使えます。
和文中の英単語にも `jsarticle(hyphen_limit=0, manuscript::get())` のように指定できます。
自動で補ったハイフンと複合語の途中のハイフンを数えます。
`0` はどちらでも語を分けず、`1` は2行続けて分けるのを防ぎます。
範囲は 0〜10000 の整数で、省略時と −1 は自動です。
分綴の直後で改ページを禁止した文書では、つながった行が1ページに収まるように上限を調整します。
狭い段で語がはみ出すときは、上限を緩めるか `overfull="reflow"` を試します。
この上限は手元の Yumark に残り、共著者の TeX には書き込みません。

### AMS のカード原稿で所属や謝辞を編集する

`\AtBeginDocument{...}` に `\address`、`\email`、`\subjclass`、`\keywords`、
`\thanks` を並べ、最後に要旨を置く書式にも対応します。要旨だけの指定も使えます。
条件分岐や独自命令を含むフックは実行しません。
対応を確かめられる項目は元のフックの中で同期します。
印刷用の項目順が変わっても、一意に特定できる1行の住所やメールアドレスに移動できます。

謝辞の中で改行した箇所は同じ項目内に残ります。たとえば `\\[0.4ex]` は
`\linebreak(unit="ex", 0.4)`、`\\[2pt]` は `\linebreak(2.0)` になります。
`\textcolor` で色を付けた箇所も、PDF と再出力した TeX で区別できます。
同期では、元の色指定や寸法をそのまま残して本文だけを直せます。

### AMS の参考文献で番号欄の幅を保つ

手書きの `\begin{thebibliography}{99}` は、
`\reference_list(widest="99", "References"):` として取り込みます。
`widest` はラベルの見本なので、文献がまだ9件以下でも2桁分の領域を取れます。
`"99"` を `"999"` に変えて同期すると、この環境の引数だけが変わります。
逆方向の変更も同期できます。マクロなどを含む見本は自動で解釈しません。

AMS 原稿で `\bibliographystyle{amsplain}` を指定した手書きの文献一覧は、
たとえば `\reference_list(style="amsplain", widest="1", "References"):` として取り込みます。
`\bibitem("one", "1")` の番号は一覧で `1.`、本文の `\citation("one")` で `[1]` になります。
TeX に書き出すと `\bibliographystyle{amsplain}` と `thebibliography` 環境が残ります。
`style` がなければ一覧も `[1]` のままです。

和文の `\reference_section(widest="Kirszbraun", "参考文献"):` は、角括弧を含む
見本の文字幅で2行目以降を下げます。`\bibitem[CG-R]{paper}` は
`\bibitem("paper", "CG-R")` となり、指定ラベルを左に、自動番号を右に寄せます。
名前の付いた文献の次も、自動番号は飛びません。

和文の参考文献で `\setlength{\itemsep}{-0.2\baselineskip}` や
`\itemsep=-.2\baselineskip` を冒頭に置くと、次のように行送りの比率を残します。

```text
\reference_section(widest="9", itemsep_lines=-0.2, "参考文献"):
    \bibitem("book", "1")A. Writer. \emph[Book Title], 2026.

    \bibitem("paper", "2")B. Author. Article Title, 2026.
```

`itemsep_lines` を負にすると文献の間が詰まり、正にすると広がります。
同じ文献内の折り返しには影響しません。一定の量だけ空ける場合は `itemsep=1.5`
のようにポイントで指定します。見出しにしおりを付けた `\bibliography_section`
でも同じ指定が使えます。

### 共著者の略名だけを編集する

AMS 論文で複数の `\author` がある場合、略名も著者ごとに残ります。

```text
\author(short="A. West"){Alice West}

\author: Bob East

\author(short="C. Hill"){Carla Hill}
```

最後の略名を `C. A. Hill` に変えて同期すると、元の
`\author[C. Hill]{Carla Hill}` の角括弧の中だけが変わります。
一つの `\author[Team]{Alice West\and Bob East}` に付いたグループの略名は分割しません。
名前が長くて柱とページ番号が重なる場合は、LaTeX 側にも反映できる短い略名を指定します。

### 一つの箇条書きだけ間隔を変える

たとえばプリアンブルの `\setlist[enumerate]{leftmargin=2em,itemsep=0.25em}` を
複数のリストで共有している場合、編集したいリストで `spacing` を変えます。

```text
\enumerate(spacing=0.5, margin=2):
    1. The upper bound.
    2. The lower bound.
```

同期すると、そのリストの開始行が `\begin{enumerate}[itemsep=0.5em]` になります。
共有する `\setlist` は残ります。既存の `label` 指定があれば、同じ角括弧内に追加します。
`enumitem` を読み込む原稿で、項目間の `spacing`、左余白の `margin`、
リスト前後の `around` を em 単位で、開始番号の `start` を整数で指定できます。

一つの項目にだけラベルを付けるには、項目の先頭に `\term[...]` を書きます。
たとえば次の質問は TeX の `\item[\textbf{Q.}]` に対応します。

```text
\enumerate:
    1. 準備

    - \term[\strong[Q.]] この仮定は必要か。

    \strong[A.] 次の反例を考える。

    2. 反例
```

質問と答えは同じ項目に入り、次の番号は 2 のままです。
空のラベル `\term[]` は `\item[]` に戻ります。箇条書きでも同じ書き方で記号を置き換えられます。

AMS の原稿で pt 指定を使う場合は `spacing_pt`、`margin_pt`、`around_pt` を使います。
同じ寸法に em と pt を重ねず、項目ごとに単位を選びます。たとえば
`\setlist[enumerate]{leftmargin=2em,itemsep=3pt,topsep=5pt}` を取り込むと、
次のようになります。

```text
\enumerate(spacing_pt=3, margin=2, around_pt=5):
    1. The upper bound.
    2. The lower bound.
```

この例では、定理の斜体や本文の文字サイズに応じて変わるのは左余白だけです。
`spacing_pt=3.5` に変更して同期すると、このリストに `[itemsep=3.5pt]` が付き、
プリアンブルの `3pt` と他のリストの間隔は保たれます。

和文の定理では `\enumerate(label="(a)")` の番号に本文の書体を使います。
`upright=true` を加えると番号だけが立体になり、TeX では `label=\textup{(\alph*)}`
と表します。番号の書体を変えても、em 単位の余白は定理本文の書体で決まります。
複雑な式や番号の再開指定がある場合は、原本の TeX の設定も確認してください。

### 定理や証明の見出しの次の行からリストを始める

開発中の版では、定理や証明の先頭でリストの直前に置いた `\leavevmode` を
`\heading_break()` として取り込みます。見出しに補足があるときは、その後に置きます。

```text
\lemma(ref="lem_bound"):
    \theorem_note[二つの評価]

    \heading_break()

    \enumerate(label="(a)"):
        1. 上からの評価。

        2. 下からの評価。
```

同じ指定を `\proof:` の中でも使えます。TeX に書き出すと、リストの直前に
`\leavevmode` が入ります。取り込み済みの原稿には、この一行を直接追加できます。
見出しと第 1 項を同じ行に置く場合は、この指定を省きます。

### 証明の見出しだけを立体にする

`\begin{proof}[\textup{[First case]}]` のように、見出しの文字列全体を
`\textup` で囲んだ証明は、次のように取り込みます。

```text
\proof(title="[First case]", upright=true):
    The assertion follows.
```

`title` の文字列を直して同期すると、元の `\textup` の中身を更新します。
証明の本文や次の見出しの書体は変わりません。末尾のピリオドは証明環境が補います。

### 共通の数式コマンドを直す

preview.18 から、取り込み時に作られた数式定義も同期できます。
たとえば `preamble.tex` に次の宣言があり、複数の節で `\Meas` を使っているとします。

```tex
\newcommand{\Meas}{\mathcal M^{+}}
```

Yumark の先頭にある `my Meas = '$cal(M)^(+)$` を `my Meas = '$bb(G)^(+)$` に直して同期すると、
宣言が `\newcommand{\Meas}{\mathbb G^{+}}` になります。本文の `\Meas` は残ります。
書体を変える場合は、渡し先の TeX でその命令を使えることも確かめてください。

`\usepackage{notation}` で読み込んだ手元の `notation.sty` に宣言がある場合は、そのファイルに書き戻します。
取り込みで読み込んだファイルだけが対象です。共通のスタイルを使う別の原稿にも変更が及ぶので、
別の原稿を開いたときはそちらも同期します。

定義名と引数の形を保ったまま、英字、数字、演算子名や書体を置き換える場合が対象です。
別のファイルに同名の宣言がある場合や、置換位置が複数ある場合は同期を止めます。
この場合は TeX 側の定義を編集して同期します。引数や数式の構造を変える場合も同じです。

次の例では、`\times_1` の `1` は添字、`#1` は引数です。

```tex
\newcommand{\Gm}[1]{\Gamma^{\times_1\infty}_{#1}}
```

preview.28 では、TeX 側で `\times_2` と書き換えて同期します。preview.28 より後の開発版では、
Yumark の `my Gm arg = '$Gamma^(times_1 infinity)_(\arg;)$` で `times_2` に変えても同期できます。
元の `#1` と本文の呼び出しは変わりません。添字の候補が複数残るときは同期を止めます。

### 目次の名前だけを変える

英語の章や図表を保って目次だけを「目次」とする原稿では、TeX の
`\renewcommand{\contentsname}{目次}` と `\tableofcontents` を
`\contents(name="目次", depth=3)()` のように取り込みます。
`depth` は収録する見出しの深さです。`name` を省けば文書クラスの標準の名前を使います。
要旨は別に `\abstract(name="概要"):` と指定できます。

主原稿に有効な宣言が一つだけあり、元の名前と変更先が単純な文字列なら、
同期で元の `\renewcommand` の名前だけを差し替えます。
独立した TeX に書き出すときは、目次の前後をグループで囲み、名前の指定をその中に収めます。

### 番号のない見出しを目次に載せる

次のような見出しを一度の編集で直せます。

```tex
\section*{前書き}
\phantomsection
\addcontentsline{toc}{section}{前書き}
```

対応する Yumark は `\section_title(toc=true)[前書き]` です。
「前書き」を「はじめに」に直して同期すると、見出しと目次の両方が変わります。
柱の `\markboth` や本文の「前書き」はそのまま残ります。
同じファイルの見出しの直後に、同じ階層、同じ表記で目次を指定した場合に使えます。
間にラベル、コメント、柱や `\phantomsection` が入っていても構いません。

目次だけに短い表記を使う例は `\section_title(toc_title="概要")[本書の概要]` です。
この場合は「概要」と「本書の概要」を別々に編集できます。
短い表記の中に数式や TeX のコマンドがある場合は、原本側で編集します。

### 同じ章を複数回使うスライドと図のラベル

preview.15 では、Beamer で同じ章を複数回読み込む場合に、
各回の `\newif` の値に応じて表示される範囲を、スライド順に対応付けます。
たとえば最初は解説、2 回目は証明を表示する同じファイルで、証明の文を編集すると、
書き戻す先は証明を記した分岐内です。分岐自体は維持されます。

同じ節を本文と付録に再掲する場合は、元の節の TeX を一度直して同期すると、両方に反映されます。
Yumark 側から直すときは、再掲箇所も同じ文に直して同期します。前後の語句を含めて
同じ原本の 1 か所に対応し、掲載回数が一致し、修正した原本から両方の文を再現できた場合に、
その原本を 1 回だけ更新します。片方だけ変更して再現できない場合は、原本を変更しません。
短い語句や複雑な条件分岐で原本の位置を確定できない場合は、TeX 側で編集します。

本文中の TikZ では、文字のない線画にも `\sketch` を使えます。
たとえば `\draw (0,0) -- (4,0);` は `\segment((0, 0), (4, 0))` になります。
原本と一対一に対応する数値なら、Yumark 側で端点を直して同期できます。
同じ点を複数の辺に使っている場合は、移動したい辺の端点をそれぞれ直します。
式から求めた座標や矢印の経路を変えるときは、TeX 側で図を編集して同期します。
TikZ の短いラベルには、文字を足しても中央や左右の基準点を保つ Yumark の配置を使います。

`(30:2)` のような極座標や、1 本の直線の `shorten >=3pt` と
`shorten <=3pt` を含む図も `\sketch` に変換できます。線を短くしても
`pos` や `sloped` のラベルは元の線分上の位置と傾きを保ちます。
`\pin` の中の語を直すと、対応する TikZ の `node` に書き戻せます。
同じ語がキャプションにもあるときは、図の中のラベル同士を照合します。
`Arm~$1$` と `Arm~$2$` のように番号が違う場合は区別できます。
同じラベルが複数ある場合、出現順だけで変更先を選ぶことはありません。

表の中の式でも、たとえば `cal(P)` を `cal(Z)` に変えたとき、元の `\mathcal P` の
最後の一字だけを置き換えられます。直接置き換えるのは、本文中の式と変数がそれぞれ
一意に特定できる場合に限ります。エディターが保存時に行末の空白を削ったり、
改行コードを変えたりしても、元の TeX の空白と改行は保ちます。変更後は再変換して照合します。

本文と表の変数を一度に直して同期できます。たとえば本文に一語を足し、
同じ表の二つの式で `cal(P)` と `cal(B)` を `cal(X)` と `cal(Y)` に変更したとします。
原本の書き方が `\mathcal P` と `\mathcal{B}` なら、`\mathcal X` と `\mathcal{Y}` になります。
括弧や空白は維持します。変更先を確定できない場合は、本文だけを先に書き戻すこともありません。
preview.17 で表の編集を含む同期が止まる場合は、編集済みの原稿を別に残し、本文と変数を分けて同期します。

古い対応表を使っている場合は、両側を保存し、親原稿を一度同期してから編集を始めます。

## 生成したソースの字下げ

生成したソースの字下げは、開発版 #74 とプレビュー版 preview.20 から利用できます。
TeX から生成する Yumark の複数行の本文を
1 段につき空白 4 個で下げます。証明の中のリストや別行数式では、その中身がさらに 1 段下がります。
証明の次の段落に移るときは、行頭に戻します。

文の途中で TeX を折り返した場合、改行と前後の字下げを合わせて一つの空白にします。
`~` や `\ ` で指定した空白は保持します。行末の `%` でつないだ語に空白は入りません。
ソースの字下げを変えても、数式の対応範囲は元の TeX に対するバイト位置で記録します。

独立した TeX への書き出しでは、ASCII だけで書かれた長い英文をおよそ 96 字で単語の間から折り返します。
和文の字間が変わらないように、日本語を含む行は折り返しません。
証明や箇条書きでは次の行も同じ深さにそろえます。長い数式や引数の途中には改行を足しません。
［同期］で共著者の原本に書き戻すときは、もともとの折り返しを保ちます。

```yu
\proof:
    We use two elementary observations.

    \enumerate:
        1. Expand the square of the sum.

        2. Collect the remaining terms as a square.
```

リストの途中でソースだけを折り返すときは、続きの行を項目よりもう 1 段深く字下げします。
項目と同じ字下げに戻すと、その行からは別の段落になります。

```yu
\enumerate:
    1. Expand the square
        of the sum.
    2. Collect the terms.
```

preview.21 では、1 つの式番号を共有する `aligned` や `multline` も、式の中で行を分けます。
`aligned` の行末の `\` は数式内の改行です。`multline` の引数が複数行にわたるときは、
2 行目からさらに空白 2 個を加えます。

```yu
$$:eq_pair
    x & =k+1 \
    y & =z-2
$$

$$:eq_long
    multline(p+q+r,
      =h+j,
      -g)
$$
```

たとえば、`multline` の 2 行目に行列があるときは、行列の各行をさらに空白 4 個分下げます。
行列の `&` はその行列の中で列を分けます。TeX に書き出すと、`multline` の中に
`matrix` が残ります。

```yu
$$:eq_sum
    multline(A+B,
      = matrix(
          a, b;
          c, d
      ))
$$
```

別行数式の中に場合分けや行列があるときは、各行をさらに 1 段下げます。
本文中の短い数式は 1 行のままです。

```yu
$$
    f(x)=cases(
        frac(1,2) & x<0,
        x+y & x>=0
    )
$$

$$
    A=mat(
        x, y;
        z, w
    )
$$
```

Yumark から新しく TeX を書き出すと、環境の中は空白 2 個ずつ下がります。
見出しは行頭に置き、段落間の空行は 1 行にまとめます。`verbatim` の中の空白と空行は保ちます。
複数行にまたがる `\resizebox` の引数や、TikZ の `\path` に続く
座標と曲線の行も、内側の段ごとに空白 2 個ずつ下げます。

```tex
\begin{proof}
  We use two elementary observations.
  \begin{enumerate}
    \item Expand the square of the sum.
    \item Collect the remaining terms as a square.
  \end{enumerate}
\end{proof}
```

共著者の TeX に修正を返すときは［同期］を使います。元の TeX のタブや改行コードはそのまま残ります。
たとえば証明の中で別行数式の次に `Then` が続く場合、原本に深い字下げがあっても、
生成する Yumark では `Then` を証明の本文と同じ位置にそろえます。TeX で明示した
切れ目のない空白（`~`）やバックスラッシュに続く空白は残します。
AMS の TeX を書き出すときは、数式の前後が一続きの段落なら
`\end{equation*}` の次の行から文を続けます。段落が変わるところには空行を入れます。

書体を指定した語は TeX でも一つの引数にまとめます。たとえば次の対応になります。

| 原本の TeX | 生成する Yumark | 書き出す TeX |
|---|---|---|
| `\mathcal{DM}` | `cal(DM)` | `\mathcal{DM}` |
| `\mathsf{Cov}` | `sans(Cov)` | `\mathsf{Cov}` |
| `\mathrm{Sep}` | `upright(Sep)` | `\mathrm{Sep}` |
| `\mathfrak{su}` | `frak(su)` | `\mathfrak{su}` |

別々の変数を並べる場合は `cal(D) cal(M)` と書きます。書き出すと `\mathcal{D} \mathcal{M}` になります。

既存の組を preview.21 に移すときは、両方を保存して親原稿で同期し、差分を確認してから次の編集を始めます。
旧版の証明で語句や変数を編集していても、行と区切りを対応付けられれば、字下げの変更を先にそろえてから本文を比較します。
別行数式の変数を 1 文字置き換える場合も、対応する式と変数の位置を特定し、再変換で結果を照合します。

### 和文の要旨と表題

`jsarticle` の要旨は、次のように一つのまとまりとして編集できます。

```yu
\abstract(name="概要"):
    距離 $ d $ の近似を調べる。

    次に極限を取る。

\title: 距離空間の近似
```

一段組でこの順に書くと、書き出した TeX でも `abstract` 環境が
`\maketitle` より前に来ます。要旨を表題の後に置いた原稿では、その順番を保ちます。
二段組の全幅の要旨は、Yumark では表題に続き、TeX ではクラスの規則に従って
`\maketitle` の直前に入ります。二段組で表題の後の左段に収める要旨は
`\abstract(name="概要", column=true):` です。

要旨の文や数式を直して［同期］を実行すると、元の TeX のコメントや字下げを保って
編集箇所だけを更新できます。以前の `summary_block` で標準の見出しと本文を
対にした原稿も、クラスを特定できる場合は TeX の `abstract` 環境に戻します。
見出しを独自に装飾している場合には、個別のブロックを使います。

`jsbook` と `ltjsbook` の要旨は、クラスの書式に合わせて見出しを置かず、
`\abstract(name=""):` に続けて本文を書きます。要旨の直後に空行を置いた
原稿では、次の本文の字下げを `\new_paragraph()` で区別します。

### 見出しと式番号を保つ

preview.25 では、段落の先頭に付ける見出しも編集できます。
たとえば TeX の `\paragraph[Short]{Bound} This is a bound.` は次の形になります。

```yu
\paragraph_title(toc_title="Short")[Bound] This is a bound.
```

見出しと本文は別々に直せます。`\subparagraph*{Step}` は
`\subparagraph_title(numbered=false)[Step]` です。
独立した TeX に書き出しても、見出しの階層、目次用の短い表題、星印が残ります。

ラベルを付けずに自動採番する式には `\numbered` が付きます。
たとえば次の `align` では、1 行目だけが式番号を進めます。

```yu
\align:
    $$
        a & =b-2 \numbered
    $$

    $$
        c & =d+3
    $$
```

先に式を挿入すると番号が後ろにずれます。番号を固定したい箇所は `\tag("A")` で指定できます。
ラベルの付いた式や、複数行で一つの番号を共有する式は、それぞれの単位を保ちます。

TeX の `equation` の中で使う `split` は、別行数式全体を次のように書きます。

```text
$$:eq_pair
    split(x & =a; & =b)
$$
```

同じ式を `aligned(x & =a; & =b)` と書くと `aligned` 環境に戻ります。
`split` は複数行の式として上下に空きを取り、`aligned` は一つの数式の中で行をそろえます。
従来の複数行の書き方も引き続き使えます。

式の中で行間を指定するときは、行と行の間に `rowgap` を置きます。

```text
$$ cases(a & x>0, rowgap(0.4em), b & x<=0) $$

$$ split(x & =a; rowgap(-2); & =b) $$
```

TeX ではそれぞれ `\\[0.4em]` と `\\[-2pt]` に戻ります。単位を省くと TeX ポイントです。
`mm` も使えます。`aligned` と `gathered` は `split` と同じようにセミコロンで区切ります。

数式の `hspace(38mm)` は横に 38 mm 空け、TeX に書き出すと `\hspace{38mm}` に戻ります。
単位を明記し、絶対値が `350mm`、`1000pt`、`100em` までの長さを小数第 3 位まで指定できます。
`\hspace{\linewidth}` のような変数を使う指定や星付きの `\hspace*` は、移行時の確認事項に残ります。

手動の式番号は本文からも数式からも参照できます。通常の式番号は手動の番号を飛ばして進みます。

同じ字形の `\perp` と `\bot` も区別します。`$ X perp Y $` は直交関係を表し、
`$ X bot Y $` の `bot` は `top` と対になる単独の記号です。以前の変換で `\bot` が
`perp` になっていた場合は、該当箇所を `bot` に直すか、元の TeX から取り込み直します。

ノルムは縦棒の役割と伸縮の指定を区別します。

- `\sum_i\|x_i\|^2` は `sum_i || x_i ||^2` です。通常の記号として和記号の後ろに細い空きが入ります。
- `\lVert x\rVert` は `fixed(|| x ||)` です。開き括弧と閉じ括弧の高さを固定します。
- `\left\|x\right\|_{(d)}` は `lr(|| x ||)_((d))` です。中身に合わせて伸縮し、ノルム全体に添字 `(d)` を付けます。

以前に作った `.yu` の `lr(|| x ||)` も伸縮します。原文の `\lVert` と
`\rVert` に合わせて高さを固定したい箇所は `fixed(|| x ||)` に変更します。

分数を含む床関数の `\left\lfloor\frac{x}{p}\right\rfloor` は
`lr(floor.l frac(x,p) floor.r)` です。括弧の高さに加え、直後のコンマとの
間隔も変わります。`(\binom{n}{k})` は `fixed((binom(n,k)))` で、
二項係数の外に書いた丸括弧だけを通常の高さに保ちます。

空集合は `\emptyset` を `emptyset`、`\varnothing` を `emptyset.alt` と書き分けます。
添字でも `R_(emptyset.alt)` のように書けます。両者は字形と幅が違うので、
元の記号を残すと推論線の長さや改行にも反映されます。

`mathpartir` の推論規則は、次のように一つの数式に並べられます。

```tex
\begin{mathpar}
  \inferrule*[Right=Var]{P \\ Q}{R_{\varnothing}} \qquad
  \inferrule*[Right=Lam]{A}{B}
\end{mathpar}
```

```yu
$$
    infer(premises(P; Q), R_(emptyset.alt), "Var") wide infer(A, B, "Lam")
$$
```

同じ行に入る前提は横に並べます。`infer(P, R)` は名前のない規則、
`infer("", R, "Ax")` は前提も線もない公理です。規則名、前提、結論はそれぞれ編集できます。
同期では TeX の該当箇所だけを更新します。独立した TeX に書き出した場合は
`mathpartir` が必要です。独自の線や余白など、表せない指定を含むブロックは
変換結果の要確認箇所に残ります。

AMS の別行数式で式全体に色を付けると、式番号は本文の色を保ちます。
たとえば、次の式で共同執筆者が TeX の `H1` を `H2` に変更し、手元で Yumark の `a=3` を `a=17` に直した場合、
同期すると両方の変更が残ります。

```tex
\begin{equation*}
  \textcolor[RGB]{255,0,0}{a=3}\tag{H1}\label{eq:red}
\end{equation*}
```

```yu
\textcolor(255,0,0):
    $$
        a=3 \label("eq_red") \tag("H1")
    $$
```

式の一部分だけに色が付いている場合は、変換後にその箇所を確認してください。

| TeX | Yumark | 表示 |
| --- | --- | --- |
| `\tag{*}` | `\tag("*")` | 括弧付きの文字のアスタリスク |
| `\tag{$*$}` | `\tag("∗")` | 括弧付きの数式のアスタリスク |
| `\tag*{BI$_{12}$}` | `\tag_plain("BI₁₂")` | 括弧なしの BI₁₂ |

たとえば共著者が TeX で番号の添字を変更し、手元で式本体を直した場合、同期で両方の変更を反映できます。
添字は数字をまとめて一つの添字として扱います。任意の TeX 式を番号の中で実行する機能はありません。

`article` と `xearticle` でも、長い式番号が本文幅に収まるように別行数式の位置を調整します。
式が左に寄ると、直前の行の長さによっては数式の上下に通常の間隔が必要になります。
また、式の直後に空行を置いて段落を変えた場合は `\new_paragraph()` が入り、
続く文章に段落間隔と字下げが適用されます。改行だけで文章を続けた場合は入りません。

### 数式の上や下に置いた参照先を変える

preview.26 では、式の中の `\ref{sec:intro}` は `\refnum("sec_intro")`、
`\eqref{eq:later}` は `\eqnum("eq_later")` と書けます。後者は番号に丸括弧が付きます。
リンクを付けずに番号だけを追随させる `\ref*{sec:intro}` には `\refnum_plain("sec_intro")` が対応します。
式の前に別の式を挿入すると、矢印の上の番号も更新されます。

```yu
$$ a overset(\eqnum("eq_later"), =) b $$

$$ A xrightarrow(\refnum("sec_intro") ", " \eqnum("eq_first")) B $$
```

たとえば上の等号の参照を一つ前の式に向けるには、`eq_later` を `eq_first` に変えて同期します。
元の TeX では `\overset{\eqref{eq:first}}{=}` になります。元のキーに含まれるコロンは
対応表から復元されます。矢印上の二つの番号は PDF でも別々にクリックできます。

重複したラベルや参照先が原稿外にある場合は、移行の記録を確認してください。
番号だけが固定された箇所と、参照先を特定できなかった箇所には別々の注意が付きます。
以前の版で数字だけに変換された注記は、数字だけから元の参照先を判定できません。

### 矢印の上にリンクとページ番号を置く

「比較」の文字から別の節に飛びたいときは、式の中で次のように書きます。

```yu
$$ a xrightarrow(\mathlink(page=true, "sec_examples", "比較")) b $$
```

リンクになるのは「比較」の部分です。節が次のページに移ると、横のページ番号も変わります。
ページ番号を添えない場合は `\mathlink("sec_examples", "比較")` を使います。

たとえば TeX のプリアンブルと本文に次の記述があるとします。

```tex
\newcommand{\jump}[2]{\hyperref[#1]{#2}\,{\scriptsize p.\pageref*{#1}}}

% 本文
\[ a\xrightarrow{\text{\jump{sec:examples}{比較}}}b \]
```

表示を「例へ」に変えて同期すると、元の TeX は `\jump{sec:examples}{例へ}` になります。
変換時にマクロの定義を読みます。名前が違っても、同じ形式で二つの引数が
ラベルと文字列なら扱えます。同期では呼び出し箇所を一つに特定できることを確かめ、
再読込で変更を再現できる場合に書き戻します。単独の TeX を書き出すときには
`\hyperref` と `\pageref*` を使います。

本文の `\ref*` と `\pageref*` は、それぞれ `\plain_ref` と `\page_number` に移ります。
たとえば `\hyperref[sec:examples]{第\ref*{sec:intro}節の補足}` では、節番号を含む
「第1節の補足」の全体から `sec:examples` に飛びます。

### 連立式の枝番号を保つ

[二つの結果の確率を求める短い原稿](../examples/tex-sync-equations/main.tex) で試せます。
親の式と各行にラベルを付けた `subequations` は、次のように `$$::` から始まる一つの式になります。

```yu
$$::eq_pair
    p+q & =1 \label("eq_sum") \
    q & =1-p \label("eq_other")
$$
```

最初の組では親が `(1)`、各行が `(1a)` と `(1b)`、次の独立した式が `(2)` です。
証明中の `\eqnum("eq_sum")` を `\eqnum("eq_other")` に変えると、等号の上が `(1b)` になります。
同期すると、元の TeX の `\eqref{eq:sum}` が `\eqref{eq:other}` に変わります。
各行の番号を自動で振る `align`、`gather`、連続する `equation` が対象です。
途中に本文を含む組や、行ごとに `\tag` や `\notag` を使う組では移行時の注意を確認してください。

### 定義と補題で定理の番号を共有する

preview.27 では、`aliascnt` で共有した番号と `cleveref` が使う参照名を別々に引き継ぎます。
たとえば次の宣言では、定義と補題も定理の番号を一つ進めます。

```tex
\newtheorem{theorem}{Theorem}[section]
\newaliascnt{lemma}{theorem}
\newtheorem{lemma}[lemma]{Lemma}
\aliascntresetthe{lemma}
\theoremstyle{definition}
\newaliascnt{definition}{theorem}
\newtheorem{definition}[definition]{Definition}
\aliascntresetthe{definition}
```

Yumark では定義を `my definition = newtheorem(style="definition", alias="definition", "Definition", "theorem", "section")`
と宣言します。最初の節に定義、補題、定理がこの順であれば、本文からの参照も
「Definition 1.1」「Lemma 1.2」「Theorem 1.3」になります。
同じ宣言をプロジェクト内の `.sty` に置いた場合も、親原稿を特定できれば節の単独編集に使えます。

### 文頭と文中で参照名を使い分ける

preview.27 では、本文で参照する表に `\crefname{table}{tab.}{tabs.}` と
`\Crefname{table}{Table}{Tables}` を指定すると、次の設定を引き継ぎます。

```yu
\ref_name("table", "tab.", plural="tabs.")

\ref_name("table", "Table", plural="Tables", capital=true)
```

表のラベルが `data` の場合、`\cref:data;` は「tab. 1」、`\Cref:data;` は「Table 1」になります。
片方だけ指定した場合は、指定した形式だけを LaTeX に書き出します。
頭文字を自動変換する場合は字間が変わるため、標準と同じ綴りの指定も保持します。

### 命題を一時的に例として組む

複数のカードをまとめて組版する文書では、同じ形式のカードを違う見出しで使うことがあります。
preview.25 では、次のような引数のない切り替えを、宣言済みの定理環境として読み取ります。

```tex
\newtheorem{proposition}{命題}[section]
\theoremstyle{definition}
\newtheorem{example}[proposition]{例}
\let\savedprop\proposition
\let\savedend\endproposition
\newcommand{\asexample}{\let\proposition\example\let\endproposition\endexample}
\newcommand{\restoreprop}{\let\proposition\savedprop\let\endproposition\savedend}
```

本文の `\asexample` から `\restoreprop` までの命題は、Yumark では `\example` として開きます。
復元後は `\proposition` に戻ります。独立した TeX に書き出す場合も、例と命題が
同じカウンターを共有します。切り替えの対象は開始と終了を同じ環境に対応付ける
2 個の `\let` だけを含む定義です。

### 旧版で取り込んだ PDF の位置を合わせ直す

preview.25 では、AMS 数式の寸法や日本語の見出しが変わったため、preview.24 以前に
保存した位置情報を同期時に一度更新します。以前の参照 PDF は同じ場所に置いておきます。
新しい版の PDF は元の版と区別します。

組版エンジンが変わると、本文が同じでも改行位置が変わり、以前の座標を使えないことがあります。
変換時の PDF を元の場所に置いたまま、親原稿で同期します。原稿や図に変更がなく、
前回と同じ PDF で座標を取り直せた場合、位置の更新は `*.yu.map.json` だけに入ります。
この更新のために、`*.yu` を消したり、TeX から取り込み直したりする必要はありません。

preview.26 は座標の版を 4 と記録します。preview.27 では、改行、改ページ、AMS の見出しや
図表の配置、和文と文中数式の字幅の変更に合わせて `reference_pdf.layout_version` を 14 に更新します。
preview.28 は版 27 を記録します。preview.27 からの変更は次のとおりです。
版 15 では、和文の見出し、上下の空き、文献番号の幅と数式中の三点リーダーの間隔を調整しました。
版 16 では `split` と `aligned` の上下の空き、AMS 記号の間隔、リストのラベルと直後の見出しの位置、
図表の配置と文献登録だけの段落を反映します。
版 17 では名前付きの文献ラベル、複数行の数式に続く見出し、幅の広い表の配置を更新します。
版 18 は参考文献の行送りと注記の前後、版 19 は目次の見出しと本文サイズ別の行送りを反映します。
版 20 は数式の行ごとの空き、欧文の書体、証明と別行数式が隣り合う箇所の空きを反映します。
版 21 は結合セルと繰り返し罫線、独立した式番号と見出し前の空きを扱います。
版 22 は推論規則と空集合の字形、リストと整列式の空きを、版 23 は多段の添字、
段落の伸び、表の中の空きと図の横のキャプションを反映します。
版 24 は列ごとの文字サイズ、節記号の書体、長い表の行間、XeTeX の欧文の文末と段落見出しを反映します。
版 25 は LuaTeX の等幅文字列のハイフンと、未取得のコードのパスの折り返しを扱います。
版 26 は `tabular*` の列間、段落や図表の空き、文中数式の字幅を反映します。
版 27 は付録の見出し、和文の強調、リスト後の段落、ノルムの縦棒と添字の間隔を反映します。

preview.28 より後の開発版では、版 28 が欧文 `article` の余白と二段組、
節番号の幅、折り返した見出しの字下げを反映します。
版 29 は数式の立体、表題後の空き、罫線付近の改ページ、中央に置く小組の幅と枠を反映します。
版 30 は証明の見出しの書体、独自の項目名で始まる定理の上の空き、含意の矢印と
数式のコンマの字間、和文のダッシュの幅を反映します。
版 31 は `bmod` の前後の空き、累乗や二項係数を囲む括弧の高さ、伸縮する括弧の
字間、ノルムの添字、`(1-|t-s|)` のように括弧に入れた絶対値の中の空きを反映します。
長い縦線は高さにかかわらず線幅を保ち、ノルムの二本の線の間隔も保ちます。
AMS 文書では、冒頭の別行立ての式の上の空きと、改行禁止空白を反映します。
`align` と `align*` で横に複数の組を並べると、各列の最大幅を測り、残りの幅を両端と組の間に配ります。
組の間には少なくとも 10 TeX ポイントを取り、式番号に必要な余白を確保します。
定理の番号の直前では、定理名の最後の字に対するフォントの補正量を使います。
`amsart` では定理の本文が斜体でも、文献の引用部分は立体に戻ります。
`microtype` の字幅調整は引用の角括弧や補足にも効きます。文献番号と証明見出しは元の幅を保ちます。
本文中の `right/left` はスラッシュの直後で改行しません。等幅のパスの改行規則は従来どおりです。
和文では複数文字の添字、星付きの段落見出しの直後、`nomag*` の複数行の式、
ページをまたぐ表の後、括弧を付けない式番号の後の位置も見直しています。
`microtype` のはみ出しが有効なときは、式番号に自動で付く括弧の位置と幅も調整します。
字幅の微調整が有効なときは、文中の `$ 2^n $` や `$ Gamma_i $` でも数字や
立体のギリシャ文字の幅を調整します。添字は大きさと高さを保ったまま左右に移ります。
版 32 は手書きの `amsplain` 文献一覧で番号の後に付くピリオドの幅と、
標準 Beamer の数式の書体、フレーム末尾の数式の下の空きを反映します。
`\eqref` の式番号、`op("tr")` や `bmod` の演算子名は元の幅を保ちます。
座標の版が古いか記録がないときは、前回と同じ参照 PDF がある場合に同期で再計測します。
一度更新した後は、変更のない原稿を同期しても再計測しません。

PDF が移動した場合や、同名の別の版に置き換わった場合は、元の記録を残します。
別の PDF を基準にするには、編集済みの原稿を退避し、新しい PDF と TeX の組から再移行します。
保存した座標が現在の組版に合わない場合、Yumark は原稿から計算した位置を使います。

### 指定したページだけを重ねて比べる

共著者に改行や図の違いを見せるときは、手元にある 2 つの PDF から比較用の HTML を作れます。
このリポジトリのルートで、PyMuPDF を入れた Python を使います。出力先には新しい名前を選びます。

```sh
python3 -B scripts/review-tex-pdf.py paper.pdf paper.yumark.pdf review.html --pages 10 10:11 17-18
```

この例では両方の 10 頁、原文 10 頁と出力 11 頁、両方の 17 頁と 18 頁を比べます。
受け取った側はブラウザーで HTML を開くだけです。指定した紙面の画像が入っているので、
共有前にそのページに見える内容を確かめてください。

［境目を動かす］では左右の紙面を同じ縮尺で表示します。［2色で重ねる］では
青が原文、橙が出力、黒が両者の重なる部分です。［ずれを測る］で原文、出力の順に
同じ文字や図の角を選ぶと、おおよその距離が出ます。［基準点を重ねる］で表示だけを
平行移動すると、配置のずれと図形の違いを分けて確認できます。PDF と対応表は変わりません。

## 文献の題名にある数式とリンク

本文と文献を分けている原稿では、元の `refs.bib` を共著者と編集します。
たとえば `papers/talk.tex` に `\cite{example}` と `\bibliography{refs}` があれば、
同期した `papers/talk.yu` は隣の `talk.yu.bib` を読みます。
文献を更新するには `refs.bib` を保存して親原稿を同期します。

原稿内で `filecontents` または `filecontents*` に書いた文献データも使えます。
同名の `.bib` が既にある場合はそちらを優先し、`[overwrite]` または `[force]` を
指定した場合は原稿内の値を使います。変換中はメモリ上で読み分け、
元の `.bib` の作成や上書きはしません。移行後の `.yu.bib` は生成物です。
原稿内の文献が採用されている場合は `filecontents` の該当項目を直して同期します。

`\bibliographystyle{abbrv}` を指定した原稿では、文献一覧が `\bibtex("abbrv", references)`
になります。`plain`、`abbrv`、`amsplain`、`jplain`、`unsrt`、`tjm` の番号付き文献を対象に、
引用した項目と `\nocite` で指定した項目を並べます。`\nocite{*}` は全件を含めます。
`amsart` の `amsplain` では本文の引用に `[1]`、文献一覧の番号に `1.` を使います。
`\bibliographystyle{styles/tjm}` は `\bibtex("tjm", references)` に移行します。
姓名は姓と名の頭文字の順にし、論文名の大文字と小文字を保ち、雑誌の巻の後に年を括弧で記します。
スタイル名はパスの末尾で判別します。独自に編集した `.bst` は実行しません。
著者名の分解や特殊な表記によっては BibTeX の出力と異なる場合があります。

`amsart` で `amsplain` を使うと、掲載順で同じ著者が続く場合に2件目から著者名の欄が横線になります。
元の `.bib` と文献の索引には全員の名前が残ります。再出力する TeX は `\bysame` を使います。
投稿先の指定で `\renewcommand{\bysame}{A.~Green}` のように名前を繰り返す場合は、
`\bibtex(bysame="A. Green", "amsplain", references)` に移します。`A.` の後ろは改行しない空白です。
`bysame` には文字列を指定します。命令や数式を含む再定義は移行時の注意事項に記録します。

題名に数式がある場合も、たとえば `\emph{The $ L_{p} $ norm}` のように、題名全体が一つの強調範囲に収まります。

```bibtex
@article{example,
  title = {Worked example in $l_p$},
  note = {\href{https://example.org/a--b}{Study}, \textbf{71}, pp.~8--10}
}
```

この例の PDF では p が下付きになり、Study をクリックするとリンク先が開きます。
新たに TeX を書き出すと `thebibliography` の中に次のような項目ができます。

```tex
  \bibitem{example} 「Worked example in $ l_{p} $」 \href{https://example.org/a--b}{Study}, \textbf{71}, pp.~8--10
```

字形や記号、上下付きなどを含む短い式を対象としています。
文献に書いた独自マクロは実行しません。対応していない式は文献中に文字として残ります。
元の `.bib` や `.tex` は、PDF や TeX を書き出してもそのままです。

## しおりと見出しへのリンク

節の表題に数式があるとき、TeX への書き出しでは `\texorpdfstring` で紙面用の式と
PDF のしおり用の文字列を分けます。たとえば `$q=0$` のしおりには `q=0` が入ります。

別原稿を `\externaldocument` で参照する場合は、参照先の親原稿と分割ファイルも一緒に置きます。
取り込み時に解決した番号とページは `\external_ref` と `\external_page` に残ります。
単独で組める TeX を書き出すと、外部の番号を `\newlabel` にまとめて本文から参照します。
番号を更新するには、元の参照先を更新して親原稿を同期し、改めて書き出します。

参照先でラベル名が変わっている場合、次のような旧版の記録を手掛かりにできます。

```tex
% v2: lem:old; prop:previous
\begin{lemma}\label{lem:new}
```

たとえば接頭辞が `P-` のとき、未解決の `\ref{P-lem:old}` に対して
`.yu.map.json` の `project.external_reference_hints["P-lem:old"]` に
参照先のプロジェクト相対パス、コメントの行番号（1 始まり）、版を記録します。
本文の行末にこのコメントを付けた場合は、その行の情報だけを記録します。
すぐ後にラベルがあれば、接頭辞を付ける前の名前も `nearby_label` に記録します。
旧版と新版で結果の範囲が違うこともあるため、番号は `??` のままです。
参照先の内容を確かめてから、参照元の TeX のラベル名を直して同期してください。

同じ表題の `\pdfbookmark` と番号なしの見出しが次の順で並ぶとき、見出しは 1 回だけ生成します。

```tex
\phantomsection\label{local:start}\pdfbookmark[3]{準備}{local-nav}
\subsubsection*{準備}
```

```yu
\subsubsection_title(ref="sec_local_start")[準備]
```

この見出しに対する `\hyperref[local:start]{最初に戻る}` は
`\link_to("sec_local_start")[最初に戻る]` になり、`\pageref{local:start}` は
`\page_ref:sec_local_start;` になります。リンクが見出しより前にあっても、
見出しの識別子が決まってから対応付けます。
同じマクロで複数の節を書くとき、`\label{\PartName:start}` の `\PartName` が引数のない
文字列の定義なら、その場所での値を使います。ラベルが存在しない場合や重複する場合は
リンク先を推測せず、表示する文章を残します。

### 講義録の索引を編集する

preview.26 では、ページ番号と記号を固定幅にした 4 項目の索引を、列幅の定義と行に分けて取り込みます。
ページ番号、数式、説明、参照のうち、元のマクロでリンクを付けた項目を個別に選べます。
次の例では、数式を押すと「準備」に戻ります。

```yu
my entry = index_row(page=0.075, symbol=0.285)
jsarticle(custom=true, manuscript::get())
...

#:intro 準備

\link_to("intro")[準備に戻る] p.\page_number:intro;

\entry[p.\page_ref:intro;][\link_to("intro")[$ X $]][距離空間][A]
```

`index_row` は `std::mark::js`、`link_to`、`page_number` と `page_ref` は
`std::mark::print` の関数です。本文中の `page_number` はページ番号だけを表示します。
番号自体もリンクにするには `page_ref` を使います。どちらも改ページに追従します。
再出力 TeX では前者が `\pageref*`、後者が `\pageref` になり、同じ列幅の行は
プリアンブルで定義した `\indexrow` を共有します。

講義録の小見出しに `\phantomsection\label{…}` が続く場合は、番号を進めずに
リンク先を付けます。スライドでは各節の最初のページにしおりを置き、付録の節は
付録の下にまとめます。

upLaTeX で書き出した jsclasses の原稿には、`pxchfon` と原ノ味フォントを用意してください。
これらを使って dvipdfmx が和文フォントを埋め込むので、閲覧先のフォント設定に左右されにくくなります。

## 共著者に原稿と図をまとめて渡す

元の章立てやコメントを残して変更箇所だけを返すときは、［TeX 同期］を使います。
独立して組版できる原稿を渡すときは、保存が終わってから［執筆］の［TeX一式］を押し、
ZIP の保存先を選びます。［TeX］を押すと同じソースだけを保存できます。

1. ZIP を新しいフォルダーに展開します。先頭の `main.tex` と、その原稿で使った PNG、JPEG、単ページ PDF が並びます。
   同じ図を複数回使ってもファイルは一つです。`.yu`、対応表、元の原稿、同じ場所にあるだけの図は含みません。
2. `main.tex` の先頭の `% !TeX program` に合わせて組版します。たとえば `uplatex` なら、
   `uplatex -kanji=utf8 main.tex` を相互参照が確定するまで実行し、`dvipdfmx main.dvi` で PDF にします。
   受け手の環境にも使用する文書クラス、パッケージ、書体が必要です。
3. 送る前に参照番号、図の位置、本文や図に共有したくない情報がないかを確認します。
   この `main.tex` は再構成した文書です。元の分割ファイルとの同期には、最初の作業場に残したペアを使います。

TeX は 20 MiB、図は合計 32 MiB までで、PNG と JPEG は各 4 MiB、PDF は各 8 MiB までです。
図がないときはファイルを戻してから書き出します。`main.pdf` という図は組版結果と同名になるため、
図の名前と原稿中の参照先を変更します。別サーバーを使う場合は、端末・組版側・保存先をすべて
preview.26 以降にそろえます。

## 図表とキャプション

preview.21 では、`amsart`、`article`、`jsarticle`、`ltjsarticle` などの原稿から
`figure` と `table` を取り込むと、図表の中にキャプションを字下げして置きます。
図を動かすときは `\figure_block` の下をキャプションごと移します。

```yu
\figure_block(place="!htbp"):
    A diagram.

    \figcaption(ref="fig_point"):
        Example.
```

TeX に書き出すと `\begin{figure}[!htbp]` と `\end{figure}` の間に
`\centering`、本文、`\caption{Example.}\label{fig_point}` が入ります。
`table` は `\table_block`、2 段をまたぐ `figure*` や `table*` は `wide=true`、
先頭に `\centering` のない図表は `centered=false` で表します。
配置指定のない図表では `place` を省きます。`place="H"` を使うと、
書き出す TeX で `float` パッケージを読み込みます。

番号なしの `\caption*{補足}` は、図では次のように表します。

```yu
\figure_block:
    \graphic("plot.png")

    \figcaption(numbered=false):
        補足
```

表では `\tablecaption(numbered=false):` を使います。どちらも図表の番号を進めず、
書き出した TeX の元の環境内に `\caption*{補足}` が入ります。

AMS 論文で TeX 式の改ページを使うと、PDF プレビューでも指定に応じて
図表をページ上部に置いたり、収まらない図表を次のページに送ったりします。
Yumark 式の改ページでは本文の順に配置します。TeX での最終的な位置は
文書クラスと配置指定、ページの空きに依存します。［同期］で元の TeX に修正を返すときは、
元のラベルと配置指定を保ったままキャプションだけを変更できます。
図表の外のキャプションは引き続き `\captionof` で書き出します。

## グラフの式と凡例を編集する

[曲線の比較](../examples/tex-sync-plot/main.tex)は、本文、証明、図、文献を一つの
TeX に収めた作例です。コピーした `main.tex` を同期し、隣にできた `main.yu` の
`\framed_plot` を開きます。VS Code では 0.3.23 以降の拡張を使います。

| 直したい箇所 | Yumark での編集 | 同期後の TeX |
| --- | --- | --- |
| 青い曲線の幅 | `exponential(-2.0 * square(x))` の `-2.0` を `-3.0` に変更 | `\addplot[blue,very thick] {exp(-3*x^2)};` |
| 凡例 | `line_key(pen1, "Narrower")` に変更 | `\addlegendentry{Narrower}` |
| 縦軸の名前 | `numeric_axis` の `label = "Height"` を `label = "Value"` に変更 | `ylabel={Value}` |

［同期］では元の PGFPlots の指定を残し、対応する引数を書き換えます。
凡例の文字数が変わると Yumark 側の箱の幅も変わります。
`\addplot ... coordinates` から移した折れ線や散布図では、点の数と順番を保ち、
`pt(1, 0.25)` を `pt(1.25, 0.125)` のように直せます。ほかの点の小数桁やコメントは保ちます。
対応先が一つに決まらない場合や、点の追加、関数の種類、軸の範囲を変えるときは、
元の TeX を直して同期します。独立した TeX の書き出しでは、計算後の線と文字を TikZ で描きます。

対象は一つの `tikzpicture` 内に一つの線形 `axis` があり、横軸の範囲
（`domain` または `xmin` と `xmax`）、`ymin`、`ymax` が分かる図です。
最大 8 系列、関数の標本数は 2〜512、点列は各 256 点までです。
`domain=-2:2` だけで横軸の範囲を決めた関数では、PGFPlots の既定の余白が左右に 10 % ずつ付きます。
軸は −2.4 から 2.4 まで広がりますが、`graph_on(frame, -2, 2, …)` は −2 から 2 までだけ描きます。
`xmin=-2,xmax=2` も指定した場合は、指定した両端まで描きます。
対数軸、未対応の描画指定、枠外にはみ出す線などは確認が必要な図として残ります。

## 文字と表の組み方

preview.25 では、和文の `jsarticle` などで `\setlength{\headheight}{14pt}` とした場合、
Yumark の指定は `headheight=14` になります。柱と本文の間隔は `headsep`、
フッターまでの距離は `footskip` で、単位は TeX ポイントです。柱だけを指定した場合、
再出力する TeX でもクラスの行数や余白を保ちます。

preview.26 では、集合の中に下限や上限がある場合も、
元の括弧が通常の大きさなら途中で改行できます。たとえば
`\{x\mid\inf_i a_i<x\}` は `$ fixed(brace.l x mid limits("inf")_i a_i<x brace.r) $` になります。
`\left\{` と `\right\}` で囲んだ式は `lr(...)` で伸縮させます。

この版で `jsarticle` や `jsbook` を TeX に書き出すと、通常はクラス標準の改行設定を使います。
プリアンブルの `\setlength{\emergencystretch}{1.5em}` は `emergency_stretch=1.5` として残ります。
この値は TeX が通常の改行で収められなかった行に使う追加の伸び幅です。単位は em です。
Yumark の組版でも和文中の英単語の折り返しにこの値を使います。自動分綴のハイフンは
PDF 上に描画し、コピーする単語の綴りには含めません。段落見出しの直後にある中央揃えの表は、再出力した TeX でも次の行から始まります。

和文の `center` の中に `\fbox{\begin{minipage}{0.91\textwidth} … \end{minipage}}`
が単独であるときは `\minipage(width=0.91, frame=true):` に移ります。
幅は枠の内側の本文幅を表します。枠のない中央揃えの `minipage` では `frame` を省きます。

独自環境で `\refstepcounter` と `\textbf` を使った番号付き見出しが
`\par` で終わるときは、`step_heading` を使って本文と区別します。
見出し直後の `\smallskip` と前後の罫線も残ります。カードを追加すると同じ系列の番号と参照が更新されます。

AMS の `quote` と `quotation` は段落を含む引用のまま編集できます。
引用の先頭の `\small` は `\quote(size="small"):` に、`\ttfamily` だけで書いた
ファイル名などは `\code("file_name.tex")` に移ります。
引用の直後に空行を置かず本文が続く場合は `\noindent()` を補って字下げを保ちます。

長い識別子は元の改行規則で書き分けます。たとえば AMS 原稿で
`\texttt{sec:auxiliary-claim}` を取り込んだ `\typewriter("sec:auxiliary-claim")` は
語の途中で区切りません。preview.28 以降では `\verb|spaceMap_preserves_distance|`
のような長い識別子にも `\typewriter` を使います。`\nolinkurl{sec:auxiliary-claim}` に対応する
`\code("sec:auxiliary-claim")` はコロンの直後で改行できます。
AMS 原稿で `\usepackage{xurl}` を使うと `amsart(xurl=true, manuscript::get())` になり、
URL 内の英数字にも改行候補が増えます。文書設定の［数式・字間］からも切り替えられます。

LuaLaTeX の `ltjsarticle`、`ltjsreport`、`ltjsbook` では、等幅の `\texttt` の中でも、
入力されたハイフンの直後に限って単語の途中で行を折り返せます。
`\typewriter("local/first-step/test.py")` の `first-` の後も改行候補です。
既定ではそこで改ページしません。元の文書で `\brokenpenalty=0` と明示した場合は、
行を折り返した位置で改ページもできます。

コマンドのすぐ後ろに本文のセミコロンを置くときは `\code("file");; next` と書きます。
最初のセミコロンがコマンドを閉じ、2 個目が本文に残ります。

AMS 原稿では `\small` や `\large` の大きさが文書の基準サイズに従います。
たとえば 11pt の原稿の `\small[Example]` は 10pt で、TeX に書き出すと
`{\small Example}` になります。本文中の `\verb` は `\code` に取り込み、等幅で組みます。
長い式の断片や識別子を本文中でつなぐ `\allowbreak` は、空白を増やさずに
改行を許す `\allowbreak()` になります。再出力時もこの位置に `\allowbreak` を残します。

`lstlisting` と `\lstinputlisting` はコードをそのまま編集できるブロックに変換します。
`\lstinputlisting` で参照するファイルが未取得なら、パスと行範囲を表示し、対応表に保留として記録します。
等幅で組んだ英数字のパスが本文の一段の幅を超えるときは、`ltjsarticle` などの文書設定に
`xurl=true` を補います。ファイルを後から置いて同期すると、指定行を取り込んだ時点でこの補足も外れます。
元から `\usepackage{xurl}` の指定がある場合は、その設定が残ります。

原稿全体の `\lstset` と個々のコードの指定を読み、後から指定した設定を優先します。
次の例では 61 行目から行番号を付け、薄い灰色の背景と枠を使います。

````yu
```listing Python frame=single shade=3 first=61
def weight(x):
    return x * 2
```
````

TeX の書き出しには `lstlisting` を使います。言語名や装飾の一部は引き継がれません。
環境の終了命令を含むコードなどは別の表現で書き出します。

`\attachfile` と `\textattachfile` はファイル名や表示用の文章を残します。
パスを読み取れた場合は対応表の `project.attachment_requests` に記録します。
記録されたパスには未取得のものも含まれます。Yumark の PDF と再出力した TeX には
添付データが入らないため、受け渡しの際は元の ZIP などを別に添えてください。

引用の直後が行末のコロンになるときは、`\bib_at("paper", "Introduction");:` のように、
コマンドの終わりを `;` で示します。取り込み時はこの区切りを自動で付けます。

通常の `tabular` は、現在のページの残りに入らず次のページに収まるとき、表全体を送ります。
`longtable` と 1 ページを超える表は、同じ行のセルをまとめて行間で改ページします。
preview.28 より後の開発版では、段落幅を指定した列で `\\[5pt]` のように行の深さを
増やすと、再出力する TeX に `array` を読み込みます。すでに複数行にわたるセルの末尾に
同じ空きが重なるのを防ぎます。欧文の `article` で `longtable` の前後に入る空きは、
文字サイズを 11pt や 12pt にしても、文書クラスの `\bigskipamount` に従います。

`\small\resizebox{\textwidth}{!}{...}` の中にある表は、たとえば 10pt の AMS 原稿では
`\table(width=100, size=9)[l,r,r]:` として取り込みます。幅は本文幅に対する百分率です。
引数なしの定義でまとめて読み込んだ行も、セルごとに編集できます。
長い表の直前の `\small` と `\renewcommand{\arraystretch}{1.12}` は
その表の `size` と `stretch` に移します。列を埋める前に改行した行では、
不足した列を空欄で補います。2 列の表なら `\row[One & ]` と書けます。
`gap` は行の最小の深さを増やし、`space_after` は行とその下の罫線の後に
余白を加えます。単位はいずれも mm です。`\noalign{\vskip 4pt}` の余白は
`space_after` に移し、再出力した TeX では `\addlinespace` で表します。
幅を指定した列の各セルに同じ寄せ方が書かれている場合は、列にまとめます。
たとえば、すべてのセルに `\raggedright` がある `p{.18\textwidth}` は `l:18%` になります。
本文と見出しの寄せ方が違うときは、見出し行にだけ `align` を付けます。
行の途中で寄せ方が変わるときは `\cells:` の中でセルごとに指定します。
`\cell()` は列の設定を引き継ぎ、内容を省くと空欄になります。

和文の `jsarticle` では、`\emph{場合分け}` は `\emph[場合分け]` に、
`\textit{反例}` は `\textit[反例]` に移ります。標準の書体では、前者で
日本語がゴシック体になり、後者では明朝体のまま欧文だけが斜体になります。

TeX の `\S4` は、見出しでも本文でも `\section_sign;4` に変換します。
欧文の節記号と和文の `§4` を区別するためです。数字を変えても、
書き出すときは `\S` と新しい数字が続きます。
文献を1件指定した引用でも、`\cite[\S3$\frac12$.1]{key}` は
`\bib_note("key")[\section_sign;3$ frac(1,2) $.1]` に移ります。
節記号や数式は引用の中で編集できます。原本で `§` を直接打った箇所はそのまま残ります。

upLaTeX の `Arzelà–Ascoli` で直接打った `–` は、和文の幅を保つため
`Arzelà\ja_dash;Ascoli` に移ります。TeX に戻すと同じ `–` になります。
欧文の `Arzelà--Ascoli` には従来どおり欧文幅のダッシュを使います。
Yumark で欧文の単語の間に `--` または `–` と直接書いた場合も、TeX には `--` で戻ります。
以前の移行で両方とも `–` になった原稿では、元の TeX で `–` と直接書いた箇所だけを `\ja_dash;` に変更します。

和文の js 系の本文では `← ↑ → ↓ ↔ ↖ ↗ ↘ ↙ ⇐ ⇒ ⇔` を和文書体で組み、TeX にもそのまま書き出します。
既存の `.yu` でも `(a)⇒(b)` のような箇所に和欧文間の空きが入り、改行が変わることがあります。
数式の `$ P => Q $` は `\Rightarrow`、`$ P implies Q $` は `\implies` です。

板書の右列を小さな青文字にする場合は、表の先頭に一度だけ次のように書きます。

```yu
\table[l:60%,l:35%]:
    \column_style(2, size=9, color="#145AC8")

    \row[問題 & 注記]

    \row[答え & 補足]
```

`2` は左から数えた列番号です。後から行を追加しても右列の指定を引き継ぎます。
大きさだけ、色だけの指定もできます。`\multicolumn` で置き換えたセルは
結合前の各列の指定を使いません。元の TeX の `\newcolumntype` で定義した列も、
`>{\raggedright\arraybackslash\leavevmode\color{memo}\small}` のような
指定を読み取って、色の定義を 6 桁の RGB 値に展開します。
TeX へ書き出すと、`array` の `>{...}` に列の指定が戻ります。

セルを横に結合するときは `\cell()` の位置に `\multicolumn(2, "left")` と書きます。
最初の引数は使う列数、次の引数は `"left"`、`"center"`、`"right"` のいずれかです。
たとえば 3 列の表で先頭の 2 列をまとめても、次のセルは 3 列目に収まります。
両端の縦線は表の列指定に従い、結合した範囲の内側の線だけをその行で省きます。

```yu
\table(grid=true)[|l,|c,|r|]:
    \cells(above="line"):
        \multicolumn(2, "left")

        実験条件

        \cell()

        結果

    \row(above="line", below="line")[A & B & C]
```

TeX に書き出すと、この見出しは `\multicolumn{2}{|l|}{実験条件}` になります。
元の TeX で `l`、`c`、`r` を使った結合セルは向きを変えて同期できます。
`p{...}` を指定した結合セルや `\multirow` はこの書き方の対象外です。

```yu
\table[40%,35%]:
    \row(align="left")[Item & Result]

    \row[Height & symmetric]

    \cells:
        \aligned_cell("right")

        Width

        \aligned_cell("center")

        directed
```

幅を指定した段落列と `X` 列では、`"left"`、`"center"`、`"right"` が
それぞれ `\raggedright`、`\centering`、`\raggedleft` に対応し、幅に合わせて改行します。
最終セルで文字寄せを指定した行は、TeX に書き出すときに `\tabularnewline` で閉じます。
元の表の各セルに直接指定した文字寄せを変更して同期すると、対応する命令を置き換えます。
見出し全体が `align="left"` なら、`"center"` に変更すると該当セルの
`\raggedright` がそれぞれ `\centering` になります。列の指定や `\arraybackslash` は残ります。

列の左右の余白は片側 5pt（`amsart`）または 6pt（`article`）が基本です。
既定の余白なら Yumark の表に数値は書きません。

本文の幅いっぱいに列を配置する表は `\table(spread=100)[l,l,l]` と書きます。
`spread=80` なら本文幅の 80% です。列の間に余った幅を等分し、文字や罫線の太さを保ちます。
たとえば、次の表は TeX の `tabular*` と `\extracolsep{\fill}` に戻ります。

```text
\table(spread=80)[l,l,l]:
    \row[条件 & 値 & 単位]
    \row[長さ & 20 & cm]
```

元の表で最初の列の直後から間隔を広げる場合は、残りの列の固定余白も
`padding=6` などで保ちます。同期時に `spread` の値を変えると、元の `\linewidth` または
`\textwidth` の係数だけが変わり、列定義やセルの編集は残ります。
中身が指定幅を超えると、TeX と同じく文字がはみ出すことがあります。
文字を含む表全体を拡大・縮小する場合は `width=80` などと書きます。こちらは TeX の `\resizebox` に対応します。

元の TeX と同期している表では、`p{...}` の列幅を Yumark から変更できます。
たとえば Beamer の `\table[12.5mm,X,r:31mm]:` で `31mm` を `35.1mm` にすると、
元の `p{3.1cm}` が `p{3.51cm}` になります。`>{\raggedleft\arraybackslash}` や
`@{}`、コメントはそのまま残ります。`p{.25\linewidth}` に対応する `25%` も
割合のまま編集できます。独自の列定義などで変更箇所を特定できない場合は、
両方の編集を残して同期を止めます。

preview.21 では、Beamer のスライドで行と列の配置を取得できた表を
`tabular` または `tabularx` にまとめて書き出します。
たとえば次の表では、見出しが太字でも 2 列のまま編集できます。
各 `\row` の間には空行を入れ、1 行ずつ別の段落にします。

```yu
\table(left=0, right=0)[32mm,X]:
    \row(above="top")[\strong[記号] & 意味]

    \row(above="mid", below="bottom")[$ X $ & Metric space]
```

`\multicolumn` と `\shortstack` は列をまたぐセルとセル内の改行を表します。
スライド上の位置は表全体に指定します。複数行の別行数式や独自の装飾を含むセルなど、
表の構造と紙面上の対応を確定できない場合は、配置済みの行ごとに書き出すことがあります。

## Beamer の見出しと余白を編集する

標準 Beamer の数式を移行すると、`classic = true` に
`font = slide_font(math = "sansmath")` が付きます。英字の変数は斜体、
数字や `op("sin")` は立体のサンセリフになり、`upright(Q)` は
`\mathrm{Q}` のまま TeX に戻ります。和文の書体指定は同じ `slide_font` に残ります。
元の `\usefonttheme[onlymath]{serif}` などで数式の書体を指定した場合、
標準のサンセリフ指定は追加しません。既存の `classic = true` の原稿では、
`math` を省くと従来どおりセリフの数式になります。
`\usetheme{Boadilla}` と `\setbeamertemplate{footline}[frame number]` を
組み合わせた場合は `theme = "Boadilla"` を保ち、同じ規則で数式書体を引き継ぎます。
第1階層の番号と箇条書きには、テーマに合わせて丸いマーカーが付きます。
`\usecolortheme{seagull}` を指定すると、番号は灰色の丸の中に黒字で入ります。
`\setbeamertemplate{itemize item}{$\bullet$}` は箇条書きだけを黒丸にします。
`\item[(*)]` のようなラベルはそのまま表示し、その項目は番号に数えません。
通常のフレームで項目の間に置いた `\pause` は、書き出し後も同じリストに残ります。
項目の直前で `\pause` を追加・削除して同期すると、元の `\item` の字下げと改行形式を保ちます。

和文を含む Boadilla では、フォントによって `1em` の実寸が変わります。
例えば 8 pt で組むと、標準の Computer Modern Sans では約 8.5 pt、
OpenType の Latin Modern Sans では 8 pt です。書き出した XeLaTeX の
`\setCJKsansfont` と和欧文間の空きから `japanese` の指定を復元するため、
再び取り込んでも既定の余白は `margin` として追加されません。
元の `\setbeamersize` で明示した余白はそちらを優先します。

pLaTeX・upLaTeX で書いたスライドでは、和文文字の直後にあるソース上の改行は
通常の空白になりません。例えば「比較で」の次の行が `normalized` なら、
`.yu` では `比較でnormalized` となり、組版時に和欧文間の空きが入ります。
同じ行で打った空白や段落を区切る空行は残ります。LF と CRLF で同じ扱いです。

標準の Beamer で `slide_font(japanese="ptex")` を指定した場合は、
既存の原稿も upLaTeX 用に書き出します。書き出したファイルの先頭が
`% !TeX program = uplatex` なら、[組版の手順](../tools/tex-layout/README.md#beamer) に従って
upLaTeX と dvipdfmx を使います。絶対配置の図を含む場合や別の和文書体を指定した場合は、
従来どおり出力先のエンジンを確認します。

標準のスライドで数式だけをセリフに変えるには、移行した `.yu` の
`font = slide_font(math = "sansmath"),` の行を削除して同期します。
和文書体も指定している場合は `, math = "sansmath"` だけを削除します。
元の TeX の `\begin{document}` の前に `\usefonttheme[onlymath]{serif}` が入ります。
指定を戻して同期すると、この宣言だけが外れます。本文にも効く `\usefonttheme{serif}` や
複数のテーマを組み合わせた指定は、元の TeX で編集します。

標準の `sansmath` を使った本文と数式のスライドは、TeX に戻したあとも
`\begin{frame}{結果}` や `\begin{equation*}` の中で編集できます。
128 × 96 mm の標準スライドは `aspectratio=43` で書き出します。
標準外の用紙では `\geometry` に実寸を残します。
配置を指定した図やパネルがあるスライドでは座標を保持します。
共著者のコメントや独自のプリアンブルを残すには、元の `.tex` と同期します。

書き出した TeX を新しい原稿として取り込む場合も、節タイトルだけのフレームは
`\sectionpage()`、手書きの文献一覧を参照する別行数式末尾の
`\text{\cite[Thm. 2]{key}.}` は文献キーを持つ引用に戻ります。
Yuami が `\resizebox` で囲んだ TikZ の図は、対応する線分・曲線・塗り・文字からなる場合、
`\drawing` として編集できます。未知の命令を含む図や範囲外のラベルがある図は、
一部分だけを取り込まず、図全体を保留します。

preview.24 では、対応するテーマのスライドで、見出しの字下げを `title_style`、
下線の長さや色を `title_rule` で調整できます。見出しの本文は `\frame[実験結果]` のように
書きます。一行に収まる見出しは TeX にも `\frametitle{実験結果}` として書き出します。
複数行や独自の配置を含む場合は、行ごとの位置を指定することがあります。

色付きの枠は `callout` の `radius` で角を丸くできます。
段組み全体を下げるには `\columns` の前に、片側の本文を下げるには該当する `\column` の中に
`\vspace` を書きます。倍率指定がない xeCJK のゴシック体を取り込んだ場合は、
`slide_font` の `japanese = "full"` が全角幅の基準になります。

## Beamer の図を編集する

preview.21 では、対応するテーマの `\includegraphics` を、本文と同じ順序で `\graphic` に変換します。
例えば、`\column{.48\textwidth}` の中の `\includegraphics[width=.8\linewidth]{plot.png}` は、
その列の幅の 80% で組みます。`\\[.1cm]` の追加の空きはミリメートルで表します。

```yu
\frame[実験結果]:
    \columns(align = "T"):
        \column(0.48):
            \centering()

            \graphic(width=80, "talk-figure-1.png")

            \vspace(1.0)

            図の説明。

        \column(0.48):
            測定条件。
```

画像の縦横比が変わると、画像の次の段落も移動します。座標を指定して配置した画像はその位置を保ちます。
TeX を共著者に送るときは、同じフォルダーの画像も一緒に渡します。
同期を続ける場合は、原本で読み込む画像に加え、`.yu` が使う画像も元の名前でコピーします。
たとえば移行時に `talk-figure-1.png` が使用中で `talk-figure-2.png` が生成された場合、
コピー先で 1 番が空いていても、対応表に記録された 2 番の画像が同じ内容なら名前を保ちます。
別の内容に編集された画像は上書きしません。

原稿だけが届いて図を一枚も読み込めない場合も、対話の `/tex` で本文を保存できます。
対応表の `project.media_outputs` は空の配列になり、見つからなかった図の候補は
`project.awaiting_inputs` に残ります。図が届いたら、TeX から参照できる場所に置いて
親原稿を同期します。変換案の作成と保存の間に図が届いた場合は、最新の素材で変換し直します。

TikZ の図を `\drawing` に変換できた場合、角丸の矩形は `rounded_rect`、楕円は `ellipse`、
`to[bend left=25]` のような曲線は `bezier` で編集できます。矢印やラベルの位置には近似が含まれます。
書き出した TeX で図の線を編集するときは `tikzpicture` 内の `\path` を探します。

## コマンドから使う

`--root` で指定したフォルダを基準に原稿のパスを書けます。
たとえば作業フォルダの外から `--tex-preview --root lab papers/talk.tex` を実行すると
`lab/papers/talk.tex` を開きます。実行場所を基準にした従来のパスも使えます。
両方の解釈で作業フォルダ内の異なる原稿が見つかる場合は、絶対パスで区別します。

```sh
# 新規の PDF だけを書き出す。既存の PDF は上書きしない。
fuzukue-v3-server --tex-preview --root . --output talk.yumark.pdf papers/talk.tex

# 変更予定だけを確認する
fuzukue-v3-server --tex-sync --check --root . papers/talk.tex

# 初回は隣に作成し、次回からは編集した箇所を同期する
fuzukue-v3-server --tex-sync --root . papers/talk.tex
fuzukue-v3-server --tex-sync --root . papers/talk.yu

# 同期済みの原稿から、対応する文字の範囲だけを取得する
fuzukue-v3-server --tex-sync --positions --root . papers/talk.yu
```

`--root` には親とすべての節を含むフォルダを指定します。省略時は入力ファイルのフォルダです。
対話で既存の移行結果を丸ごと作り直す前に、日常の編集ではまず同期の差分を確認します。

`--positions` の出力は JSON です。`originals` と `revision` は元ファイルと
Yumark の SHA-256、`spans`、`commands`、`includes` はそれぞれ一致する本文、
対応するマクロ、読み込み箇所を元ファイル別に記録します。
`[a,b,c,d]` は保存された TeX の `[a,b)` と Yumark の `[c,d)` の組です。
単位は BOM や改行を含む UTF-8 バイトです。

カーソル 1 箇所だけなら、`fuzukue-v3-server --tex-sync --json` の標準入力に
次の形式のリクエストを渡します。

```json
{"action":"positions","root":".","path":"papers/talk.yu","position":{"line":15,"character":8,"encoding":"utf-16"}}
```

行と列は 0 始まりです。列は既定で UTF-16 のコード単位数、`utf-8` ならバイト数で、
先頭の BOM と行末の改行を除きます。応答の `target` は対応先の `path`、版を示す
`revision`、`kind`、`start`、`end` を含みます。対応がない位置は `null` です。
クライアントは移動元の `opened_revision` と移動先の `revision` を照合し、
編集中のバッファや外部更新で位置が変わった場合は移動を中止します。
