# Yumark プレビュー

TeX 原稿は［対話］でプロジェクトを選び、`/tex papers/main.tex` と送信すると、
元の原稿の隣に `papers/main.yu` と対応表ができます。
分割原稿を通しで読むときは、親原稿から作った `main.yu` を開きます。
[節だけを編集する方法と未解決箇所の探し方](experiments/project-dialogue.md#節だけを移す場合と原本が足りない場合)も参照してください。

編集可能な `.yu` の主原稿を開き、ツールバーの［Yumark プレビュー］を選びます。左は通常のソースエディターで、右は原稿の位置に対応した紙面です。矢印でページを移動できます。紙面が小さいときは［100%］を押し、上下左右にスクロールして読みます。［幅に合わせる］で元の表示に戻ります。［Yumark プレビュー］をもう一度押すとプレビューを閉じます。下書き、選択範囲、取り消し履歴はエディターに残ります。保存は従来どおり［保存］で行います。

組版後、普通の原稿では［文書を編集］、発表原稿では［スライドを編集］を選ぶと、
紙面が中央いっぱいに広がります。スライドでは同時に一覧も開きます。
［ソースも表示］で元の分割と倍率に戻れます。編集によって診断が出たときもここから原稿に戻れます。

[一つの作業領域を持つ Toryo](experiments/toryo-workspace.md) でも同じエディターを使えます。
文書の保存と会話はホスト、組版と未保存の編集履歴はクライアントが担当します。

## 紙面から編集する

主原稿の本文をクリックして入力します。左のエディターと同じ下書き、選択範囲、取り消し履歴を使います。章の本文や文献ファイルはそれぞれのタブで編集します。自動で付いた番号など、書き換え元が一つに決まらない箇所はソースを使います。

1. 対応する式やコマンドをクリックすると、その部分が原稿表記に開きます。
2. 入力直後は表示中の段落を手元で折り返し、後ろの行や図も仮に動かします。この時点では改ページや文字幅は概算です。スライドの固定位置を伝えるエンジンでは、本文が `\place` の枠を避け、図はその場に残ります。重ね描きのあるページや枠内の編集など、表示を分けられない場合は再組版まで直前の紙面を保ちます。
3. 開いた部分の編集が約 105 ms 途切れると、対応エンジンが同じ書体で組み直します。未完成の入力は文字列として扱い、直前の組版で登録した `defer` だけを再評価できます。応答が古ければ破棄し、失敗時は手元の表示を維持します。
4. Esc または範囲外への移動で原稿全体の処理に戻ります。Esc は入力を取り消しません。通常の本文編集では手元で表示したあと全体を処理します。

［TeX］は最後に組版に成功した最新の下書きから LaTeX ソースを作ります。リモート原稿の場合も、保存先はクライアント側の［名前を付けて保存］で選びます。原稿や章の保存は別操作です。仮表示中やエラー中は書き出せません。物理的なページに依存する `defer` など、変換できない内容はエンジンが診断します。

この機能に対応する `yumark_canvas` は Yulang のルートで `cargo build --release -p yu-core --features syntax,pdf --example yumark_canvas` で作れます。実行ファイルは `target/release/examples` にあります。配布版が古い場合はエンジンが提供している機能だけが使えます。

## スライドを段階ごとに表示する

段階表示に対応するエンジンでスライドを開くと、プレビュー上部に［一覧］が現れます。押すと、番号、題名、段階数を表示します。題名を選ぶとそのスライドの最初の段階に移ります。現在のスライドは一覧で強調されます。もう一度［一覧］を押すと閉じます。

段落の間に空行で区切った `\pause()` を置くと、同じスライドの途中で一度止められます。

```yu
\slide[中点を求める]{
線分の端を A と B とします。

\pause()

A と B の座標の平均が中点です。
}
```

［‹］［›］で前後の段階に移ります。たとえば `1 / 2 · 2 / 2` は、2 枚のうち 1 枚目を開き、2 段階のうち後半まで表示した状態です。もう一度［›］を押すと 2 枚目に進みます。

編集中に `\pause()` を追加・削除しても、スライド番号と段階番号を保ちます。その段階がなくなった場合は、同じスライドの最後の段階を表示します。

後の段階で現れる図も、最初の段階から本文が回り込むように場所を空けます。図をクリックしたり動かしたりできるのは表示後です。`wrap=false` の枠を重ねた段階では、本文編集の結果を組版の完了後に表示します。

原稿や関連ファイルに変更がなければ、ページの移動には直前の組版結果を使います。最近表示した 3 ページは画像と原稿位置も再利用します。編集中の仮表示はこの履歴に含めません。

## スライドの配置を変える

`place` 操作に対応するエンジンと、Yulang の `examples/yumark_slides/main.yu` で試せます。

1. 一枚目の曲線の上にポインターを置きます。移動カーソルで図をつかみ、左下に動かします。青枠が移動先を示します。プレビュー上部の座標は用紙の左上からの距離（pt）です。移動中は原稿を保ち、最新の配置で本文を組み直します。`wrap=false` の枠は本文に重ねます。
2. 放すと、配置が収まることを確認してから左側の `\place(x=420, y=90, width=240, height=180){\curve()}` の座標だけを更新します。赤い枠は配置できない位置です。移動中の Esc で中止できます。移動後は Ctrl+Z 一回で両方の座標が戻り、Ctrl+Y でやり直せます。テキスト枠も同じ操作です。動かさずにクリックすると枠内の文字やコマンドを編集できます。
3. `x=420` を `x=400+20` に変え、組版後に曲線をクリックします。どちらかの座標が式なら、紙面に外側の `\place` 全体を開きます。式を編集して Esc で組み直します。展開した原文が一枚に収まらない場合は左のエディターで編集します。

ドラッグの対象は、主原稿の `...` より後で直接呼ぶ標準の `\place` で、両座標が十進整数のものです。一つの呼び出しから複数回描いた配置、プリアンブルや別ファイル、ラッパーが生成した配置、古いプレビューからは座標を書き換えません。表示倍率を変えても座標は整数 pt です。枠の大きさはソースで変えます。

## スライドに画像をドロップする

1. `use std::mark::slides::*` を使う主原稿を開き、［Yumark プレビュー］から［スライドを編集］を選びます。
2. `\slide[題]{本文}` の紙面に PNG または JPEG を一枚ドロップします。通常の分割表示の紙面でも使えます。
   画像は自動的に原稿と同じフォルダーにコピーされます。`図.png` があれば `図-2.png` などの空き名を使います。
3. カーソル位置を中心に、幅は用紙の 1/3、高さは 1/2 以内で縦横比を保ち、枠を用紙内に収めます。
   枠のドラッグで位置を調整できます。取り消しで配置を消してもコピーは残るので、元のファイルを移動した後もやり直せます。
   原稿自体の保存は［保存］で行います。

たとえば次の行が現在の段階の最後に入ります。単位は pt です。既定では本文の上に重ねます。
本文を回り込ませるには `wrap=true` に変えます。

```yu
\place(x=420, y=90, width=240, height=180, wrap=false){\image("図.png")}
```

- 画像は 4 MiB 以下、各辺 8192 px 以下、16777216 画素以下にします。
  一画面の異なる画像の合計は 33554432 画素までです。
  画像名に使えない文字を含む場合は `image.png` などの名前に変わります。
- 組版エンジンが現在の段階と主原稿を一意に結べるときだけ挿入できます。
  コピー中に原稿や表示ページが変わると、古い原稿には挿入せずコピー名を表示します。
  取り込みには対応するクライアント、ホスト、Toryo、組版エンジンが必要です。
- PDF・PPTX は保存した原稿を使い、画像と同じホストで `yulang` から書き出します。
  クライアントで保存した beamer の TeX は画像を名前で参照します。TeX を組む場所にも画像を用意します。
  表示中の画像を外部で差し替えたら、プレビューを開き直します。

## クライアント側の準備

Yumark は任意の外部ツールです。クライアントと同じ OS・CPU 向けの、信頼できる Yulang / Yumark 拡張機能の `dist` ディレクトリを用意します。VSIX を展開した場合は `extension/dist` です。Windows 版クライアントには Windows 版の `yumark_canvas.exe` が必要です。原稿の置き場所が WSL の場合も同様です。

- `FUZUKUE_YUMARK_CANVAS` に実行ファイルの絶対パスを指定するか、そのディレクトリを `PATH` に追加します。
- 既定では実行ファイルと同じ場所にある `fonts` ディレクトリを使います。別の場所を使う場合は `YUMARK_FONTS` に絶対パスを指定します。
- エンジンと同じ配布物のフォントを一緒に使います。現行のソースでは `HaranoAjiMincho-Regular.otf`、`HaranoAjiGothic-Medium.otf`、`latinmodern-math.otf` を読み込みます。旧版で `STIXTwoMath-Regular.otf` が同梱されている場合は、そのまま旧版のエンジンと組み合わせます。

設定した環境からクライアントを起動します。環境変数の変更後はクライアントを再起動します。実行ファイルやフォントが見つからない場合もソースの編集は続けられます。ファイルを補った後にプレビューを開き直します。

拡張機能を使わずにビルドする場合は Yulang のルートで次を実行します。既定の出力先は `target/release/examples` です。上記のフォントは別に用意し、`YUMARK_FONTS` で指定します。エンジンの `build` / `view` は拡張機能用の内部プロトコルなので、互換性のある版を使用してください。

```sh
cargo build --locked --release -p yu-core --features syntax,pdf --example yumark_canvas
```

## 更新範囲

主原稿のプレビューを開いたまま、同じウィンドウの別のタブで章原稿や参考文献を編集できます。主原稿のタブが背面にある間も組版が進みます。例えば、`main.yu` で読み込む `chapter.yu` と `refs.bib` を順に書き換え、どちらも保存せずに `main.yu` に戻ると、両方の変更を反映した紙面を確認できます。

- 対象は同じ作業環境・文書ルートで、主原稿と同じフォルダー直下の `.yu`、`.bib`、`.toml`、`.txt`、`.csv` です。サブフォルダーや別の作業環境にある同名のファイルは対象外です。関連ファイルは文書サービスで通常のテキストとして読めるものに限り、合計 512 ファイル、16 MiB までです。
- 編集中はタブの下書きを優先します。別の端末が同じファイルを保存しても、下書きが残る間はその内容を使います。下書きを破棄して閉じると、その時点の保存版に戻ります。保存中に追加で入力した分も引き続き下書きとして扱います。プレビュー自体はファイルに書き込みません。
- 保存版の変更は文書サービスの版の通知で検出します。タブを閉じたファイルも対象です。ファイルの追加・削除は約 2 秒ごとに一覧で確認します。別ウィンドウや別端末の変更は保存後に反映されます。

短い間隔で入力をまとめ、変更のない関連ファイルは再利用します。常駐エンジンには変更分を送り、古い応答は画面に反映しません。エラーの間は最後に成功した紙面を残し、エンジンから位置情報が得られた場合はファイル名と行番号を表示します。原稿の修正や読み込みの復旧後は自動的に再組版します。主原稿のプレビューやタブを閉じると監視と組版を終了します。

[実際のサンプル原稿を使った Linux 画面検証](headless.md#yumark-の原稿と組版結果を並べる)

## Yulang アプリを動かす

Yumark で書いた画面を中央の編集領域と右の Inbox に分け、ネイティブ部品で表示する実験機能です。
信頼できるローカルのプログラムで試してください。クライアントと同じ OS 向けの
`yumark-app desk` が必要です。Yulang のチェックアウトで次を実行し、
その環境から fuzukue クライアントを起動します。

```sh
cargo build --locked -p yumark-app
export FUZUKUE_YUMARK_APP="$PWD/target/debug/yumark-app"
```

Windows での設定例です。

```powershell
$env:FUZUKUE_YUMARK_APP = (Resolve-Path .\target\debug\yumark-app.exe).Path
```

1. 左下の［本］を押します。アプリはクライアントに同梱され、作業フォルダーを選ばずに起動できます。
2. 中央の［原稿］に本文を書きます。右の Inbox の［作業］で［章を追加］を押すと、目次に「第1章」が入ります。
   目次を「序章」「本文」の 2 行に書き換えると、Inbox に「目次を編集」と出ます。本文の内容は変わりません。
3. Inbox の下端にある［章一覧］と［作業］を切り替えます。幅が狭い場合は下端の［作業領域］で中央に戻れます。
4. 左の作業領域の［＋］を押すと、もう一冊の空の本が開きます。縦のタブで元の本に戻ると、原稿、目次、
   選択中の Inbox、チャットが残っています。他の画面からは左下の［本］で戻れます。

**原稿と目次はメモリ上だけに保持します。** 必要な文章は閉じる前に別の場所にコピーしてください。
編集した本を［×］で閉じるときやウィンドウを閉じるときには、破棄の確認が出ます。

### 開発用のソースを開く

同梱版の定義は `crates/fuzukue/assets/apps/book.yu` にあります。ビルド時に取り込むため、同梱版を更新するにはクライアントの再ビルドが必要です。変更をすぐに試すには、
このファイルか Yulang の `apps/yumark-app/examples/book.yu` を作業フォルダーにコピーして開き、
［アプリ］を選びます。これは左下の［本］とは別のアプリです。
［章を追加］を一度押し、歯車の［ソース］を開いて、
`outline::append ch.title` を `outline::append: "改訂 " + ch.title` に変更します。
末尾の `[章を追加]` を `[新規章]` に変え、その直後に空行を挟んで次の行を追加します。

```yu
\button("undo", "undo_chapter", removal {count:count, confirm:true})[末尾を取り消す]
```

保存せずに［新規章］を押すと「第1章」に続いて「改訂 第2章」が入ります。
新しいボタンで最後の章を取り消せます。型エラーがある間は、診断を表示して直前の版を使います。

［アプリ］は作業領域ごとにクライアント側で子プロセスを起動します。
同じ文書のすべての作業領域に、未保存のソースを含む同じプログラムを渡します。
状態、画面の版、選択中の Inbox、会話とチャットの下書きは作業領域ごとに保持します。
今の［＋］は空の作業領域を作ります。ファイルやフォルダーからの起動は今後の予定です。
その際に登録した接続先とフォルダーは、共通の選択ツリーで使う設計です。
ソースの変更は短い間隔でまとめ、実行中はボタンを一時的に無効にします。
各応答の画面と版を一緒に反映し、同じ ID のエディターを再利用します。
アプリ用の実行環境にはホストのファイルやネットワークへの直接アクセスを渡しません。
信頼できないコードの隔離機能はありません。
［アプリ］を閉じる、組版プレビューに切り替える、ファイル名を変更する、
タブを閉じるとプロセスとメモリ上の状態を破棄します。

原稿と目次は IME の変換が確定し、入力が 200 ms 途切れると全文をアプリに送ります。
同時に編集できる入力欄は一つです。操作が拒否されると、元の画面と入力中の下書きが残ります。
入力を直すか、［再試行］または［下書きを破棄］を選びます。下書きがある間は
ボタン、ソースの再読込、受付からの読み書きを保留します。アプリの状態や下書きはファイルに保存されません。

### 中央下のチャット

［チャット］にポインターを重ねると入力欄がせり上がります。クリックでも開けます。
入力中はポインターを外しても開いたままです。Esc で畳めます。
送信ボタンで通常の会話に本文だけを送ります。［編集を依頼］のようにソースを添付することはありません。
最初の送信時に作業領域専用の会話を作成し、次の送信でも使います。ファイルの親会話は変更しません。
入力欄の会話アイコンから応答を読めます。送信が失敗した場合は本文が残ります。
未送信の下書きがある間は、アプリ終了とプレビューへの切り替えを保留します。
作業領域を閉じても会話履歴は Toryo に残ります。新しい作業領域には引き継ぎません。

### チャットから本を編集する

例として、［作業］タブを選んで「目次を読んで、末尾に『付録』を追加」と送ります。
この欄から送った依頼は、送信元の作業領域を選択している間だけ、
[画面の取得と登録済み操作の実行](mcp-actions.md#yumark-アプリ)ができます。
画面には中央と選択中の Inbox の確定した入力値も含まれます。ソース、別の Inbox、未確定の入力は含みません。
同じ会話を通常の会話画面から開いて送った依頼には、アプリを操作する権限がありません。
別の作業領域に移ると、新たな読み取りや操作は拒否されます。すでに始まった操作は完了する場合があります。
アプリの操作には対応する版のクライアントとサーバーが必要です。
別に起動した `yumark-app serve` は独立した状態を持ちます。

[アプリの Linux 画面検証](headless.md#yumark-アプリを操作する)

## Runtime setup

To try the native app panel, build `yumark-app` in the Yulang checkout.
Set `FUZUKUE_YUMARK_APP` to the absolute path of that executable before starting the client.
Select **Book** at the bottom left to start writing. The client includes the app definition.
Write in the centre and manage chapters in **Inbox**. Select **+** above the workspace tabs
to start another empty book. Each workspace has its own local `yumark-app desk` process,
manuscript, outline, Inbox selection and chat. Copy your work before closing a workspace.
Closing it discards its in-memory state.

Hover over the chat bar or click it. The first message starts a dedicated conversation.
Only the message text is posted. While this workspace is active, requests sent through its
composer can read the centre and selected Inbox, including accepted editor values, and invoke
registered operations. Normal conversation posts do not grant this access.

For development, open a trusted copy of `apps/yumark-app/examples/book.yu` and select **App**.
Use the gear to open **Source**. Changes to the program update all instances of that file.
The last working view survives a failed reload. After IME composition ends and typing pauses
for 200 ms, the app receives the edited field. A rejected edit stays local until corrected,
retried or discarded.

Use the `dist` directory from a trusted Yulang / Yumark extension build for the **desktop client’s** platform. A VSIX contains it under `extension/dist`. Set `FUZUKUE_YUMARK_CANVAS` to the absolute executable path or add the directory to `PATH`. Keep the matching `fonts` directory next to the executable or set `YUMARK_FONTS` to its absolute path. For example, with `YUMARK_DIST` set to the extracted directory, launch the client from the same shell after running the appropriate command.

```sh
export FUZUKUE_YUMARK_CANVAS="$YUMARK_DIST/yumark_canvas"
```

```powershell
$env:FUZUKUE_YUMARK_CANVAS = Join-Path $env:YUMARK_DIST 'yumark_canvas.exe'
```

Open the entry manuscript and toggle **Yumark preview**. Use **100%** for a closer look and **Fit width** to return. Keep the preview open while you edit a chapter or bibliography in another tab of the same window. It updates in the background. A draft takes precedence over external saves until you save or discard it. Discarding a draft restores the latest saved text. After a tab closes, saved changes still reach the preview.

With a matching engine, click text or a supported formula on the page to edit the entry buffer. Both panes share undo history. An open command stays literal until Esc or a move outside it. The client reflows the paragraph immediately, then asks the engine to typeset the literal spelling and update captured layout computations. If the engine reports fixed slide panels, the preview wraps text around them. For overlays or edits inside a panel, it keeps the last rendered page until the next layout. Choose **TeX** after a successful build to save the current document as a local LaTeX file. The export includes unsaved companion buffers.

The client tracks readable `.yu`, `.bib`, `.toml`, `.txt` and `.csv` files directly beside the entry in the same workspace and document root, up to 512 companion files and 16 MiB in total. Revision notifications refresh saved files. A directory check about every two seconds picks up additions and removals. The preview keeps its last good page on errors and updates again after a correction. You can continue editing without the optional runtime.


In a slide, drag a placed drawing or text panel to preview the surrounding text at its new position. Release to update both coordinates in one undo step, or press Esc to cancel. Only unique, direct calls to the standard `\place` in the manuscript after `...` with decimal integer coordinates can be dragged. If either coordinate is an expression, click the panel to edit the whole command. Use the source pane if it cannot fit on the slide.
