# Lounge

## ラウンジの使い方

普段の作業中に［＋］→［ワークスペースのフォルダー］で[参考資料の追加と切り替え](workspace-navigation.md#ワークスペースのフォルダーを追加する)ができます。ラウンジにも残したいフォルダーだけ、ファイル一覧の［⋯］→［ラウンジに追加］でピン留めできます。

### いつもの会話でひと息

作業を頼んだチャットで、そのまま「やっと例を 2 行に絞れた」と話せます。モードの切り替えや計画の登録は不要です。進行中の作業からは引き続き報告が届きます。「その 2 行を説明書に入れて」と続ければ、同じ会話で新しい依頼として扱います。

入力欄の上のカップを押すと、この会話の TODO、作業中の報告、最近の結果を選んで見られます。作業詳細の［ひと息］でも開けます。［下書きに引用］は表示中の項目の短い引用を本文の末尾に追加します。送信前に編集・削除でき、作業が進んでも引用は変わりません。ファイルや根拠の中身は添えません。閉じるにはもう一度カップを押します。

**In ordinary chat**, share a win while the worker keeps going. The cup above the composer shows this chat’s progress. **Quote in draft** appends editable text. Check it before sending. A later work request goes through the same Send button, even with the panel open.

### ラウンジで送信範囲を絞って話す

1. Ctrl+Shift+H →［ひと息］を開きます。問いの進捗や作業計画の工程にある［ひと息］からも、その話題を開けます。［送信先］で会話を選ぶか、新しい会話を作ります。
2. ［話題］で作業を選びます。狭い画面では上が進捗、下が会話です。作業役の報告や根拠、元の会話を見て、［進捗を添える］で短い抜粋を確認・編集します。進捗が更新されても、［抜粋を差し替える］までは入力内容を保ちます。［外す］でメッセージだけに戻せます。記録がなくても「式を並べたら共通の分母に気づいた」と話せます。
3. 送信すると本文と表示中の抜粋が宛先のチャットにも残ります。AI は同じ会話の直近の「ひと息」を振り返ります。資料の本文、証拠ファイル、ほかの会話は自動で添えません。TODO や計画を変更せず、作業を依頼しません。作業の依頼には通常のチャットを使います。
4. 戻る矢印で元のラウンジへ、別のタブからは画面上部の［ラウンジ］で会話に戻れます。下書き・抜粋・送信確認用の記録は接続先と会話ごとにこの端末に平文で残ります。切断後は再接続して受付を確認します。未確認なら［同じ内容で再送］で同じ送信番号を使います。

**Take a break** opens from the Lounge, a milestone or a plan step. Check **To**, choose **Work**, then **Include progress** to edit a short excerpt. You can also share a discovery with just a message. Updates leave the excerpt alone. Only your message and optional excerpt are posted to the selected chat. The assistant sees recent breaks there and has no work tools. Drafts and pending sends are stored locally in plain text per server and chat. After a disconnect, refresh before using **Retry send**.

### まず一つの仕事に戻る

**開発はいつものチャットから。** Yulang なら「内側の x を選ぶよう直して、回帰テストも動かして」と話します。窓口が[その会話の TODO](thread-todos.md#開発の会話から進める)を更新し、任せた範囲から着手できる 1 件を選びます。作業中も同じ会話でひと息つけます。変更内容とテストの報告もここに届きます。ラウンジや作業計画を開く必要はありません。

1. Ctrl+Shift+H でラウンジを開き、［ファイル］から原稿とよく見る資料を［ラウンジに追加］で並べます。開発なら仕様・実装・テスト、証明なら原稿・ノート・参照 PDF が一組です。普段の会話と TODO だけで開発を続ける場合は、計画を作らずに使えます。
2. 節の下書きやレビューを書きながら、Ctrl+Tab で直前の資料へ移り、もう一度押すと入力欄に戻れます。並行作業の結果は手を止めたいときにピンの問いから開き、報告の根拠と保存版の引用箇所を照らし合わせます。
3. 終了前に原稿は保存し、節は［下書きと出典を保存］を押します。翌日はグループの［作業計画］から［レビュー］や［差し戻しを直す］を選びます。理由を見ながら直し、保存して再びレビューに回します。合格しても原本は変わりません。

| 操作 | どこに残るか・会話が必要なとき |
|---|---|
| ピン、グループ、再開位置、［ここに残す］、計画・節の保存と判定 | この端末の接続先別の記録です。会話は不要です。ファイルやメモ自体の保存先は元の接続先です。 |
| 会話を選んで［問いを保存］ | 接続先のその会話に、問い、未解決点、資料の参照情報（文書 ID・版・位置など）が保存されます。この段階ではチャットに投稿されません。 |
| 質問の送信、AI への依頼 | 会話が必要です。送信前に宛先、本文、抜粋、作業先を確認します。節の依頼には執筆方針、下書き、前提の要約も含まれます。作業役は設定先のプロジェクトも読めます。送った内容は会話や作業履歴に残ります。 |

Ctrl+Shift+H または［＋］→［ラウンジを開く］でホームを開きます。会話がまだなくても、原稿を開いたり、メモを書いたり、資料を並べたりできます。作業タブから画面上部の［ラウンジ］を押すと、最後に見ていた画面に戻ります。もう一度押すとホームが開きます。［問い］や［昨日の続き］からは左上の矢印でもホームに戻れます。

［前の作業］（Ctrl+Tab）を押すと、ラウンジから直前の原稿などに戻ります。ソースとテストを続けて開いたら、同じキーで二つを往復できます。履歴はウィンドウごとに独立していて、再起動すると空になります。翌日はラウンジのグループか［タブ］から作業を選びます。

［タブ］（Ctrl+Shift+O）では開いているものだけを名前やパスで絞り込み、上下キーと Enter で選べます。Esc で元の入力先に戻ります。Ctrl+B または一覧の下のボタンで縦タブを隠したり表示したりできます。隠してもタブや接続は閉じません。[使い分けと比較](workspace-navigation.md)

### いつもの資料と最近の作業

- **ピン**は自分で残す目印です。ファイル一覧の文書やフォルダーを画面上部の［ラウンジ］にドラッグします。一覧とラウンジを並べているときはラウンジの行にも直接置けます。ファイル一覧や文書タブの［⋯］→［ラウンジに追加］でも追加できます。タブ自体の固定とは別の操作です。
- **作業中**には開いている文書とメモが並びます。**最近書いたもの**と**最近読んだもの**は、この端末での編集や閲覧に合わせて入れ替わります。同じ資料はピン、作業中、最近の順に一か所だけに表示します。履歴から外すと再開位置も消えます。ピンや原本には影響しません。
- 何度も使うものだけをピンにすると、翌日も同じ順序で探せます。開いたままの未保存の編集は、そのタブに残ります。終了前には原稿を保存してください。ラウンジの再開位置には本文を保存しません。

### 名前を付けて並べる

1. ［グループを作る］で「第3章の推敲」などの名前を入力し、［決定］または Enter で確定します。グループがあるとピンがホームの上に並びます。
2. 作業中や最近の資料、端末内の問い、会話をまたぐ問いをグループ名に重ねると末尾に置けます。行に重ねるとその直前に入ります。成果だけを残すには［結果］をドラッグします。過去の成果は［詳細］の各成果の横から選べます。問いと成果は別の目印で、それぞれ元の会話に戻ります。成果の行には元の問いと送信番号が表示されます。後から別の成果が届いても、置いた成果の行き先は変わりません。
3. タッチ操作では行の［⋯］から移動先や［上へ移動］［下へ移動］を選びます。キーボードでは Tab／Shift+Tab でボタンへ移り、Enter で開き、上下キーで選んで Enter で決定します。Esc で閉じます。
4. グループ名の横の［⋯］で名前や順序を変更できます。［解散してピンを残す］は中身をその順で［グループなし］の末尾に移します。［−］で外すのは目印だけです。文書、フォルダー、メモ、問い、会話、成果は削除されません。

### グループで作業計画を立てる

普段の開発は会話と[スレッドの TODO](thread-todos.md)だけで進められます。成果物や資料、工程をまとめたい場合に計画を使います。

1. グループ名の横で［作業計画］を開きます。「海辺の観察ガイド・潮位の章」のように作りたいものを書き、グループのファイルやメモから使う資料を選んで［この端末に保存］を押します。会話は不要です。フォルダーを丸ごと読むことはありません。
2. ［工程を追加］で工程名、作るもの、合格の条件を記入します。たとえば「朝夕の記録を比べる」「潮位の比較表」「各行に日付と単位がある」です。次の工程で［先に終える工程］から比較表の工程を選びます。依存順を保てる範囲で矢印で並べ替えられます。ピン留めした問いや成果、その会話の TODO も選べます。［会話の TODO から］では、問いを作らずに会話と未完了の TODO を選べます。題名と仕様が工程名と合格の条件に入ります。作るものを補い、条件を整えて保存します。元の TODO は変わりません。保存後は工程の TODO 番号から元の会話に戻れます。
3. ［計画を承認］で作業を始めます。承認だけで会話への投稿や作業の実行は起きません。［成果を記録］して［レビューに回す］と、合格の条件と実際の成果を照らし合わせられます。［レビュー］に判断の根拠を書き、合格か差し戻しを選びます。合格すると後続の工程に進めます。先頭の案内は着手できる工程のうち、レビュー待ち、差し戻し、本文のある工程の順に優先し、同じ状態なら計画の順を保ちます。
4. 工程を変更すると、その工程と依存する後続工程の合格が取り消されます。計画を編集したら再度承認します。資料の版が変わったら［目標と資料］で選択を見直して保存します。目標と資料は全工程で共通なので、変更時はすべての成果を再確認します。以前の成果欄は書き直せます。

**AI に計画案を頼む場合**は、［AI に案を頼む］で依頼文と資料名を確認して会話を選び、通常の問いとして編集・保存します。送信前のプレビューで内容と宛先を確認します。原本の本文や未選択の資料は自動で含めません。資料名と版の一覧は 3 KiB までで、残りは件数だけを示します。返信後、同じ計画で［更新］→［返信を編集］、または［案を取り込む］で JSON 配列を貼り付けます。［工程をプレビュー］から戻って修正できます。［下書きに追加］した工程は手入力と同じように編集できます。追加と承認は別の操作です。

計画は一つのグループに一つです。保存前に［戻る］で編集を離れると入力内容は残りません。グループ名を変えても計画は残ります。グループを解散すると、その計画はラウンジから開けなくなります。同じ名前で作り直しても引き継ぎません。

### 教科書の章と節を作る

1. ［作業計画］で使用を許可したファイルやメモを選んで保存し、［教科書］を開きます。読者、到達目標、既知の概念、記法、文体を保存します。計画と執筆には会話の作業役を別々に指定できます。初期値はどちらも軽い作業です。
2. ［章立てを計画］または［節を追加］を選びます。[本のカード](book-harness.md)の `structure.yaml` から手入力を始めることもできます。章と節の題名、到達目標、合格の条件、前提と導入する概念を記入します。前の節が既定の依存先です。必要なら先に終える工程を変更します。
3. ［下書きを編集］で検索語を追加し、［該当箇所を探す］で保存版を検索します。明示した語、カード ID、題名、目標、概念、関連する kyogo の箇所から候補を選びます。不要な行を除外し、［引用］で本文末に記号を付け、［下書きと出典を保存］を押します。行頭に `?` を付けた仮説は事実と分けて表示します。定義は `名前 = 値` と書くと照合できます。
4. 手で書く場合も［計画を承認］してからレビューに回します。作業役に頼む場合は［下書きを依頼］から会話と作業先を確認します。抜粋に加え、執筆方針、下書き、合格した前提の目標・概念・冒頭を送ります。作業役は設定先のプロジェクトも読めます。機外に出せない資料は送らないでください。
5. 構成案の合格後、［節の取り込みを確認］で JSON を編集し、追加して再承認します。本文は節ごとに編集・保存してからレビューします。出典の欠落、版の相違、前提の不足、同一の記述や値の矛盾を確認します。変更時は表示された依存先まで合格が取り消され、以前の下書きは残ります。証拠の強さや意味の一致は人が判定します。

二つの数値を比較するときは、文を書いて改行する前に両方の行で［引用］を押します。文末の記号をそれぞれ保存した候補と照合します。原文の言い換えや計算結果については、表示された行に戻って確かめます。

#### 論文や補足資料の PDF を使う

1. 手元の PDF を［ファイル］から同じグループにピン留めし、［目標と資料］で使うものを選びます。［ピン留めした PDF をすべて選択］はこのグループ内の PDF だけを追加します。同じファイル名は親フォルダーと文書 ID の先頭で区別します。独立した PDF として保管した補足資料も選べます。計画からフォルダーを走査したり外部サイトから取得したりすることはありません。
2. ［下書きを編集］で［該当箇所を探す］と、選択したテキスト、メモ、PDF を横断して検索します。PDF は資料を順番に切り替えながら、一度に最大 16 ページずつ抽出します。32 回分でいったん区切り、続きがあれば同じ検索語で［PDF の検索を続ける］を押します。中止しても編集欄と検索前の出典は残ります。再検索では引用済みの出典を優先して残します。
3. ページが分かる場合は PDF 名を押して資料を選び、表紙を 1 としたページ番号を入力します。印刷されたノンブルとは異なる場合があります。［このページから探す］で、検索語と一致しない場合もそのページから候補を出せます。［PDF を開く］で原本を確認し、必要な箇所だけを残して［引用］します。
4. 文字を抽出できないページは資料番号とページ番号で示します。画像のみのページに OCR は行いません。ほかのページの文字は利用できます。抽出には資料があるホストの Poppler（`pdftotext`）と対応するサーバー、Toryo が必要です。使えない場合や図を直接参照したい場合は［ページだけ追加］を使い、先に主張を書いてから［引用］します。この場合、AI の抜粋欄にページの画像や本文は入りません。下書きの記述と引用記号は送信前の確認対象です。
5. ［下書きと出典を保存］で、文書 ID、版（PDF 全体の SHA-256）、ページ、抜粋が主張の記号と結び付きます。再起動後もレビューから［PDF を開く］で同じページに戻れます。版や権限が変わった場合は元の出典のまま照合できません。計画を更新し、［目標と資料］で版を選び直して、本文に残った古い記号を削除して引用し直します。同じ文献名や kyogo の記録から別のファイルやページへ読み替えることはありません。

原本に[「補足」で結んだ資料](files-reading.md#論文と補足資料を行き来する)は、原本の版を選び、下書きで［関連する補足資料］を開きます。図表ごとに［出典に追加］を選ぶか、補足 PDF の該当ページから抜粋を選びます。出典には原本のページと補足資料内の位置の両方が残ります。解説用の印と出典の選択は独立しています。補足資料は端末内のコピーを照合し、作業役のファイル閲覧範囲には追加しません。

作業計画で使う PDF はビューアと同じく 1 ファイル 50 MiB までです。大きな本は分割した資料を別々に選びます。抽出の上限は 1 回 15 秒、出力 128 KiB です。候補はテキストを含め 1 件 640 バイト、合計 6 件・3 KiB までです。作業役への依頼文は 12 KiB を超えると送れません。

[合成データでの比較手順](textbook-comparison.md)では、章をまたぐ 3 節を題材に検査と採点の仕組みを試せます。

### 承認した工程を作業役に依頼する

1. ［工程を依頼］で先行工程が合格済みの工程を1〜4件選び、会話と作業役を指定します。作業役はサーバーの既定の Toryo プロジェクトを読めます。会話の権限が広くても、工程の提案ではファイルの変更、ネットワーク、公開は許可しません。
2. 資料を引用する場合だけ行番号を入力します。例えば「3-4」で保存版の3行目と4行目を各工程に渡します。空欄なら本文は送りません。ピンや TODO から送信先や許可を推測しません。未保存の編集や版の変更があれば原稿と計画を見直します。
3. ［依頼内容を確認］で会話、作業先、引用、目標、成果物、合格の条件、権限、上限と各依頼文を確認します。［この内容で依頼］で初めて会話に記録し、作業役に渡します。同時に最大2件、会話の上限が低い場合はその範囲で進めます。［送信を一時停止］は未送信分だけを保留します。［工程を中止］は選んだ1件だけが対象です。計画を開き直すと未送信分は［送信を再開］まで待機します。
4. ［会話で進捗を見る］から元の問いや作業中の確認事項を開けます。切断後は計画の一覧を開くと受付を再照合します。受付未確認のときは同じ依頼 ID で再試行できます。失敗や中止が確定した工程をやり直すときは、もう一度内容を確認して依頼します。
5. ［下書きを確認］で引用と提案の差分と根拠を読み、［レビューに回す］から判断と理由を記録します。根拠が欠けていたり一致しない場合は計画の見直しに戻ります。合格だけでは原稿もメモも変わりません。［新しいメモに採用］で初めて編集用のメモができます。取り込みの再試行でも編集済みのメモは上書きしません。

依頼文と引用、作業履歴、確認した下書きは端末の計画ファイルに平文で保存されます。送信した内容は会話と作業履歴にも残ります。依頼履歴がある計画を編集するには、この機能に対応したクライアントが必要です。

### ファイル一覧から Yulang と mm-CLT を並べる

名前は入力例です。初回は空のラウンジから始まります。

1. ［ラウンジ］の［グループを作る］で「Yulang」と「mm-CLT」を作ります。［作業中］の［ファイル］から、普段使っている接続先のファイル一覧を開きます。
2. **Yulang** には開発フォルダー、ソース、Lean の証明、仕様書、テストを選びます。各行を画面上部の［ラウンジ］にドラッグするか、行の［⋯］→［ラウンジに追加］を使います。ラウンジに戻り、［グループなし］の各行の［⋯］から「Yulang」を選びます。フォルダーの中のファイルも個別に置けます。
3. **mm-CLT** には原稿、別の場所にある研究ノート、参照 PDF を同じ手順で置きます。ファイルを移動したり、同じフォルダーにまとめたりする必要はありません。
4. ［会話をまたぐ問い］から、開発の問いは「Yulang」、論文の問いは「mm-CLT」へ移します。残したい成果は［結果］も置きます。［ピンなし］はまだ置いていない問いの数です。グループは送信先を決めません。送るときに会話を選び、プレビューで確認します。
5. 広い画面では左右の資料を直接開けます。狭い画面では上のグループ名で切り替え、［すべて］で一覧に戻ります。翌日は［＋］→［ラウンジを開く］で、前日の順番のまま行やページ、元の問いに戻れます。

ピンを置くだけではチャットに送信されません。名前や保存場所は端末に残るため、画面を共有するときは実際のファイル名や問いが映らないようにします。

### 本を書くときの例

架空の「海辺の観察ガイド」を例に、章をまたいで書き進める手順を紹介します。

1. ラウンジで本の名前のグループを作ります。［ファイル］から目次案、各章の原稿、共通の参考 PDF と観測記録をピンにし、行の［⋯］から同じグループに移します。参考資料は元の場所のまま、どの章からも同じピンで開けます。
2. 目次案を先頭に置き、章を執筆順に並べます。同じ `Chapter.md` でも、行の下の `Part 01 / Drafts` と `Part 02 / Drafts` で見分けられます。
3. 第1章を書きかけのままタブを残し、ラウンジから参考 PDF の例を読み、第2章に比較方法を書きます。第2章を保存してから第1章のピンを開くと、書きかけの原稿に戻れます。終了前に第1章も保存します。
4. 「朝と夕方の潮位をどう比べる？」は［新しい問い］→［ここに残す］で端末に保存し、行の［⋯］から本のグループに置けます。会話の作成も送信も不要です。
5. 翌日は本のグループから第2章、参考 PDF、第1章の順に開いても、それぞれの続きに戻れます。例では第2章の9行目、PDFの2ページ目、第1章の5行目です。ファイルの版が変わった場合は古い位置を使いません。

### 問いを送るときと、翌日の戻り方

［新しい問い］で書いた内容は［ここに残す］で端末に置けます。会話の絞り込みは表示用です。送るときは問いを開いて会話を選ぶか、［新しいチャット］を作り、［この会話で続ける］でその会話の下書きに移します。移した後は別の会話に切り替えても宛先は変わりません。似た名前は番号と ⓘ で見分けます。問いを保存し、送信前のプレビューで宛先と実際に送る本文を確認します。最後の送信操作までチャットに投稿されません。原稿から直接聞くときは引用範囲も確認します。

翌日は、ピンか最近の行から原稿や PDF を開きます。アクセス権と版が一致すれば、記録のある行やページに戻ります。版が変わっていたら新しい版を通常どおり開きます。考えていたことから戻るには［昨日の続き］で会話を選び、下書き、残った疑問、最後に読んだ箇所やその後の報告をたどります。［進行中・待ち］や［成果］では置き場所にかかわらず会話を横断して確認できます。開くだけで確認済みになったり、再送されたりすることはありません。

## Work plans

When a section or review is open, Ctrl+Tab switches to your last document and back to the same input. Save your draft and sources before exiting. On return, open the group's work plan. The first action prioritizes pending reviews, requested revisions and existing drafts in that order. **Revise draft** keeps the reviewer's reason beside the text. A normal visit to the Lounge leaves your previous pair of tabs intact.

For development work such as Yulang, start in ordinary chat. The front desk records concrete requests as [thread TODOs](thread-todos.md), refines the same items as the discussion develops and picks one ready, authorized task to verify. It is instructed to leave brainstorming and break conversations free of automatic dispatch. A work plan is optional.

Open **Work plan** on a named group, describe the intended artifact, select pinned files or memos and save. A plan can start in an empty Lounge without a conversation. Use **Add step** for a title, expected output, testable criteria and any earlier prerequisites. The arrows move adjacent independent steps. A step can reference a pinned local question, a chat question or an exact result. For a chat link the editor also offers existing TODOs from that conversation. The plan keeps the ID and opens the linked work. It never creates or completes a TODO.

Use **From chat TODO** to select a conversation and one of its open TODOs without pinning a question. The step starts with the title and specification. Supply the expected output, adjust the acceptance criteria and save. The link stores the conversation and TODO ID and opens the original conversation. The editable text is a local copy. Later changes to the TODO do not update the copy. Selecting an item sends no message, changes no TODO state and grants no permission to start a job.

**Approve plan** enables recording work. **Submit for review** stores the actual output or evidence. Review the submission against the criteria and record a reason to accept it or request changes. A worker finishing or a chat reply arriving cannot accept a step. This is a separate human decision on the local device. The app does not authenticate a second reviewer. Reopen the group's plan and use **Review** for a pending submission or **Revise draft** for a returned section.

**Ask AI for a draft** shows the exact proposed request. It includes the goal, selected file basenames or memo numbers, and saved versions. No source bodies are attached. Choose an existing chat, edit and save its question, then use the normal message preview and send controls. A busy draft stays intact. The question board negotiates support with the peer and reconciles an uncertain send by request ID. An older server without research questions cannot receive this handoff. Manual plans need no new protocol capability.

After the reply, refresh the plan and choose **Edit chat reply** for the latest completed reply on the linked request, or paste a proposal under **Import draft**. For example,

```json
[
  {"title":"Compare readings","output":"Tide table","criteria":"Date and unit for every row","after":[]},
  {"title":"Write the chapter","output":"Chapter draft","criteria":"Every level matches the table","after":[1]}
]
```

Use one-based indices within the proposed array. Ordinary steps accept only these four fields. Preview validates the whole array, assigns fresh local IDs and leaves the saved plan untouched. Back returns to the edited JSON. **Add as draft** appends the steps and clears plan approval. Edit the steps to connect them to existing work before approving. A plan holds up to 64 steps, with 8 KiB per text field and 64 KiB per import.

### Write a textbook

After saving the allowed materials, choose **Textbook**. Supply readers and learning goals, prior concepts, notation and style. Set **Planner** and **Writer** independently to Light, Heavy or Bulk. Both initially use the common Light role. The chat determines the actual model. Check the resolved destination before sending.

Use **Plan chapters** for an outline or **Add section** to start directly. With a saved [book deck](book-harness.md) structure among the materials, **Use structure.yaml** previews its ordered sections and card IDs. This copies the outline once. Select each source card or text file separately. The app never follows paths from a card, question or proposal. To import an accepted planner draft, use **Preview sections**. In textbook mode each object may also contain `requires`, `teaches` and `cards` as comma-separated strings. New sections depend on the last book step by default. Adjust dependencies before approval.

**Edit draft** opens the section and its saved sources. **Find passages** ranks UTF-8 lines and PDF excerpts by search terms, title, goal, concepts, card IDs and linked kyogo references. Existing citations take priority when replacing results. Inspect and exclude passages before saving. The search processes one text document (including view-only ranges up to 4 MiB) or one PDF batch at a time. It skips standalone images and text lines over 640 bytes. Long PDF lines split at UTF-8 boundaries. The shortlist holds up to six items and 3 KiB of text. A linked pinned question or result can supply device-local kyogo metadata for a unique overlapping text span or exact PDF page in that revision. Edition differences and unknown labels require human review. No bibliography lookup grants access.

In Files, open a paper and choose **Suppl.** to [read and link supplements](files-reading.md) without a chat or a plan. To cite one, select that edition of the parent PDF in the plan and open **Linked supplements** in the draft. Choose a figure and add a visual reference or select text from its linked PDF page. The citation distinguishes the parent page from the supplement digest and page, image or ZIP entry. The local file stays outside the worker’s file permissions.

For independent PDFs, pin each local paper or supplement to the group and choose it in the plan. **Select all pinned PDFs** adds the group’s PDFs. Check the folder and short document ID for duplicate names. PDF search rotates among documents, reading up to 16 pages per batch for 32 batches. Use **Continue PDF search** for more. The viewer limit of 50 MiB per document applies. Extraction needs Poppler’s `pdftotext` on the host. It has a 15-second timeout and a 128 KiB output limit per batch. Select a PDF and enter a page counted from 1 to **Find on page**. For scans, figures or unavailable extraction, **Add page only** creates a visual reference. Write the claim first. No OCR, downloads or page images are included. **Open PDF** returns to the verified page in the draft or review without leaving the plan.

Write one claim per line. **Cite** appends a marker for the exact source, edition, one-based line or PDF page and selected text. For a comparison, click **Cite** on both sources before pressing Enter. On an empty line the button inserts a quotation with its marker. Start a hypothesis with `?`. Use `name = value` for definitions and notation.

Review checks each trailing marker and flags missing or outdated references, wording requiring verification, hypotheses, missing concepts, identical claims and conflicting assignments. These are literal checks against selected lines and accepted dependencies. They cannot establish entailment or detect arbitrary contradictions. Record your decision in **Review**. New material editions clear the selected passages. Select and cite them again.

Save a manual draft locally or use **Delegate draft** after approval. A book request contains the saved brief, current text, selected quotations with edition and line or PDF document ID and page, and accepted prerequisites with their goals, concepts, draft hashes and opening text (480 characters for the most recent, 100 each for earlier steps). Oversized requests stop at preview. Read-only workers can also read their configured project. Human edits and the worker receipt remain distinct. Submitting binds the draft and its sources to a digest. Edits reopen the listed downstream steps and preserve their text. The book deck stays untouched. See the [offline comparison](textbook-comparison.md) for reproducible harness checks.

### Delegate approved steps

Choose **Delegate steps** on an approved plan. Select one to four ready steps, a chat and one worker role. Dispatch a dependent step separately after accepting its prerequisites. TODO and question links remain navigation aids. Dispatch does not modify TODOs or grant folder access.

Leave a material blank to omit its contents. A single line number or an inclusive range such as **3-4** quotes up to 100 lines of saved UTF-8 text from a file or memo. Line endings are preserved. Folders, PDFs and unsaved text cannot be quoted this way. **Preview dispatch** shows the excerpts, exact instructions, chat ID, project, role, model setting, permissions and limits. The worker receives numbered excerpts, goal, title, requested output, criteria and request metadata. Source labels and versions are local. The same excerpts go to each step. Nothing is posted until **Send these instructions**.

Check the destination carefully. The worker can read the default project snapshot independently of these quotations. The proposal has a read-only grant even in an edit-enabled chat, no network grant, no implicit memory, attachments, publication, test configuration or integration. Ordinary jobs keep their existing permissions, TODO behavior and integration checks. Automatic model selection stays automatic. Each instruction can be up to 12 KiB and each draft up to 8 KiB.

The client reserves the batch locally before sending. It admits up to two jobs at once subject to the chat limit and normal scheduler. **Pause queue** holds unsent steps. **Cancel step** targets one reservation or worker. Failures and lost connections pause further releases. Reopening a plan leaves the queue paused. **Resume queue** checks editions and dependencies before releasing more work. While the summary is visible the client checks active jobs every five seconds. Use **Chat activity** for prompts and the originating handoff. An uncertain submission can be retried with the original ID. Confirmed failure, cancellation or a request for changes requires another preview and explicit dispatch.

**Inspect draft** compares the quoted lines with the proposal. Check the criteria yourself. A matching digest establishes provenance. It cannot establish whether a claim is true. **Submit for review** and **Accept** are separate actions. After acceptance, **Adopt into new memo** creates a memo with the complete proposal via an idempotent tab request and a revision-zero save. Retrying uses the same opening. A changed or closed memo blocks the save. No manuscript or project file is overwritten.

### Dispatch protocol and recovery

Both peers must negotiate `research_desk_v1` and `plan_dispatch_v1`. Older peers retain manual plans. No unsupported request falls back to plain chat. `PlanDestination` resolves the existing default route and chat role settings. `DispatchStep` checks the destination and atomically records a research question, message, worker origin and closed desk turn. Replays must match the original scope and instruction. The ordinary worker queue runs the job. Its terminal event does not initiate another desk turn. `CancelStep` remembers a stop even if it arrives before dispatch.

The client checks the exact request and handoff, local worker status, outcome and result link, then fetches the scoped `GetResult` receipt. It compares the remote job, workspace, read-only request, successful exit, unchanged project, outcome summary and `brief_sha256` evidence. It repeats verification on submission, acceptance and adoption, and checks accepted predecessors before dispatch. A missing or inconsistent result invalidates approval and cancels unsent reservations. Admitted jobs remain available for inspection or cancellation. Revisit the plan and evidence before authorizing more work.

### Storage and revisions

Each group has one [plan](../crates/fuzukue/src/client/research/plan.rs) in plaintext under the client profile at `research-desk/plan-<hash>.json`. The key covers endpoint and stable group ID. Plan text, evidence, decisions and source addresses may be sensitive. Saving locks the pin layout, checks group membership and the last saved plan revision, and atomically replaces the plan. Concurrent edits fail without overwriting the other window. Copy pending edits before reloading. Only saved changes survive closing. Renaming a group preserves its plan. Dissolving the group leaves the local file detached. Reusing the name creates a different group. Older clients can still read and edit the unchanged pin format.

The Lounge checks saved editions when opening or refreshing the plan, saving materials, approving, submitting and reviewing. An unavailable or dirty source blocks verification. A detected change of edition or removal from the group invalidates approval and all reviews. Check **Goal & materials**, remove missing pins if needed, and save again. Editing a step invalidates that step and its transitive dependents. Independent acceptances survive. Earlier output stays visible for revision. A plan can keep the latest attempt per step, including the reserved instruction, excerpts, identifiers, progress and verified draft in plaintext. Plans that contain attempts require a client that understands this field. Sent instructions also remain in the destination chat and job history. Already admitted jobs run on the server independently of the client. The client checks files at action boundaries.

<a id="lounge-navigation"></a>

## Personal Lounge · Stage 4 of 4

Use **New group** to name a group. On a wide screen two groups appear side by side. In a single column select a name above the groups to focus on its pins or **All** to restore the list. A group name there also accepts drops. This view leaves the chat filters and send destination alone. Drag a row onto a group heading to append it or onto another row to insert above it. Drag **Result** separately to pin that exact artifact. Drag a Files entry to the Lounge button in the top bar or to a visible group. The **⋯** controls offer destinations and ordering using touch or Tab, Enter and the arrow keys. The group menu supports renaming, changing order and **Dissolve and keep pins**. Dissolving appends the shortcuts to Ungrouped in order. Unpinning removes just the shortcut. When you pin a question, the unfiltered Questions list becomes **Unpinned** and counts only the remaining questions. A result pin shows its source question and handoff number. Results from the same handoff are numbered separately. Hover to check the full result ID. Active, Results and explicit filters still cover the full overview.

Press **Ctrl+Shift+H** or choose **＋ → Open Lounge** for the overview. From a work tab, the **Lounge** button in the top bar returns to the last Lounge view. Press it again for the overview. The button stays available with zero tabs. Only work tabs appear in the sidebar, switcher and tab count. Use the back arrow in Questions or Resume to return home. Links from a manuscript or a result retain their question and destination. The usual application startup tab is unchanged.

**Previous** (Ctrl+Tab) returns from the Lounge to your work. Press it again to alternate between the last two items in this window. Each window starts with fresh navigation history. **Tabs** (Ctrl+Shift+O) filters open items by title or path. Use the arrow keys and Enter to select one, or Esc to cancel. Ctrl+B or the button below the list hides or shows the sidebar while keeping tabs and connections open.

- **Work in progress** (作業中) shows open document and memo tabs. Open a file, start a memo, or browse **Files** from an empty Lounge. Select a row to return to the editor. A pin moves the item to **Pinned resources** (いつもの資料), where open and unsaved indicators remain visible. Only one row represents each item.
- **Add to Lounge** (ラウンジに追加) opens the file chooser. Select a file, use a folder’s **⋯** menu in the tree, or use the pin on an open work row. The **⋯** menu in either Files pane or on a document or memo tab offers the same action. Pinning the sidebar tab itself is independent. The manuscript comment action of the same name still saves a question.
- Select a pinned row to open its original. Rust and Lean sources open in the source editor. Markdown specs, test notes, TeX manuscripts, Beamer slides and PDFs use the existing document editor or viewer. Memos use their own editor. Folders open in Files. An existing editor retains unsaved changes. Use **−** (Unpin from Lounge / ラウンジから外す) to remove only the shortcut. An open editor then appears under Work in progress. A closed file may reappear in its recent list.
- **Questions** (問い) opens the conversation board, including **Archived** (保管済み). **Resume** (昨日の続き) goes straight to the return view for the selected conversation. You can choose a chat there. With no conversation, creation requires an explicit **New chat** action.

### Across chats / 会話をまたぐ問い

**New question** (新しい問い) on the Lounge overview starts a private, unassigned question. Write several, use **Keep here** (ここに残す) and reopen a row to edit it. The text stays on this device. Leaving the Lounge or refreshing activity never creates a chat, saves a server question or posts a message.

1. Open a local question. Choose a chat, or explicitly create one with **New chat**. Creating a chat leaves the question local. Numbered labels distinguish matching names. Use the information button beside a selection to check its full identity.
2. **Continue in this chat** (この会話で続ける) moves the text to that conversation’s working draft. An existing draft or open preview blocks the move. The destination is fixed before the transfer. Switching chats later changes which board you see. It leaves this draft and every saved question, source and pending send in their original conversation.
3. Add open points or select verified sources there. **Save question** stores the question in the selected chat’s research data. Check the full text and destination in **Preview message**. Only **Send to chat** posts. The separate manuscript flow still rechecks the quote and source permissions.

The Lounge overview shows linked work across conversations. A dot marks unreviewed activity. A running count includes actual linked turns and workers. An accepted request can still be waiting to start. Step fractions come from worker milestones. A finished reply can leave workers running. Questions retain their slots when updates arrive. Selecting a question opens its own board and history. **Active** (進行中・待ち) shows questions with running, queued or waiting work across all pages, including archived questions. **Results** (成果) includes archived questions with outcomes, replies or linked results. The result shortcut opens the latest linked artifact in its own chat. Older handoffs and individual results remain in Details. Opening an item never marks it reviewed.

Combine **All chats** (すべての会話) and **Papers & files** (原稿・ファイル) filters. A manuscript, specification or source file matches by the document identity of a saved, scoped reference. A matching open, recent or pinned file supplies its name, including its closest pinned project folder when available. The overview row shows the selected file or one linked file and a count of additional files. Otherwise the label is generic. Titles with the same opening receive a number, and compact labels preserve the end of a long title. Conversation tabs share the numbering used in the Lounge. Menus and send previews show the full title. Renaming still edits the original title. The information button reveals the selected identity. Labels are display hints only. The overview does not open files or authorize reading a passage. A question with no saved reference has no inferred paper. Local questions appear in the Questions view with both filters clear.

#### Parallel development and research

For example, a Yulang resolver check and an mm-CLT lemma check can run in conversations with similar titles. Keep both in **Active**, select a conversation to focus on one workflow, or choose its linked file. A follow-up can run while the earlier work remains in **Results**. Neither workflow needs a predefined project, file path or group.

- **Evidence** (根拠) opens the original question with its reports expanded. Each verification reference appears under the worker summary that supplied it, also in Resume. Use ⓘ to inspect the reference. Opaque references are never treated as file paths, links or result IDs.
- **Result** (成果) opens the linked artifact at its original chat and handoff. The result pane names that conversation and offers the same identity check. A result ID is meaningful only within that chat. Reading either shortcut leaves review state and pending sends alone.
- The overview exposes an evidence count only. An older overview lacking the count still shows linked artifacts and summaries. Open Details for individual references.

The plaintext local notebook lives in `research-desk/questions-<endpoint hash>.json` in the client profile. Like the per-chat drafts it locks, compares the last read version and replaces the file atomically. The transfer first persists a fixed chat binding and the same question ID, then writes the scoped draft and removes the local entry. An interrupted transfer can continue only in that conversation. The unassigned question type has no references, revisions or pending sends.

#### Read contract

The regular server negotiates `research_overview_v1` alongside `research_desk_v1`. Each request passes the normal access check with the same conversation visibility as ListThreads. A v1-only peer retains the original board. An older peer receives no overview operation and the local notebook still works. The overview never falls back to one query per chat.

- Send `{"op":"research_overview","after":0}` for the first page. Continue with the last sequence as exclusive `after` and the original `through` watermark while `has_more`. After the last page, use that watermark as `after` and omit `through`. A row changed during a sweep can move past its watermark and arrives in the next sweep.
- The [index](../crates/fuzukue-server/src/store/research/overview.rs) stores one compact projection per thread and question. Save, title and linked event changes advance the sequence in the same transaction. Initial migration reads existing linked events in cursor order. Ordinary reads use the indexed range and at most 32 summaries per page. No transcript, open points, source bytes or attachment bodies are requested. The server retains short excerpts for status and results. The underlying event links remain authoritative.
- While the Lounge overview is active, one reader checks for changes every five seconds and on activation. It reads at most four pages at a time and continues unfinished sweeps. The [client](../crates/fuzukue/src/client/research/overview.rs) checks generation, page order, scope and bounds before installing a sweep. The overview is memory-only and separate from the working boards. After 15 seconds without confirmation, old observations are out of date. A lost connection is shown separately. Refreshing never changes keyboard focus, initiates a send or advances a review cursor.

### Recent work and positions / 最近の作業と再開位置

**Recently edited** (最近書いたもの) and **Recently read** (最近読んだもの) use deliberate visits and edits on this device. No conversation, question or project setup is required. Opening a document or memo, selecting an existing tab or opening a file in Files counts after a successful read. Editing a manuscript, source, block or memo counts even before saving. Saving a Files annotation or changing a local slide deck also counts. Startup tab restoration, automatic previews, file watches, listing a directory and pinning a resource do not create visits.

- Each endpoint keeps up to 12 items per list, newest visit first. An edit moves a reading item to Recently edited. Revisiting keeps it there until removal or eviction. Empty recent lists are hidden. Closed memos use a generic label and local visit time so the first line stays private.
- A pin wins over an open tab, which wins over a suggestion. The open work row shows its recent activity when known. All open document and memo tabs remain available even with no history. The limits apply to the underlying history, including items currently shown in another section.
- Use the pin icon to keep a suggestion in **Pinned resources**. Visits never reorder pins. **×** (Remove from history / 履歴から外す) forgets one suggestion and its position. **Clear history** (履歴を消去) forgets all Lounge visits and saved positions for this endpoint, including those behind pins and open tabs. When all recent items are already open or pinned, look below the pin list for this action. The original files, open editors, pins, notebooks, slide decks, Files server history and question Resume records are independent. A later deliberate visit can create a new entry.

After a restart, select the item in the Lounge or reopen it normally. Existing editors keep their live cursor, scroll and drafts. A newly loaded editor only applies a saved position after the ordinary authorized read matches the stored identity and edition. A changed edition opens normally without the old position. A missing file, revoked read or changed binding leaves the row available for removal or retry. Dirty buffers and in-flight writes never supply a replacement position for a saved edition. The Lounge neither saves nor recovers unsaved text.

| View | Position check |
| --- | --- |
| TeX manuscript and Beamer | Restore the caret and scroll offset after the complete projection is ready. Check the root revision and a fingerprint covering the projection, source and included files. |
| Source, read-only text and memos | Restore the UTF-8 caret and viewport in the matching editor. Memos require both revision and content digest. Rendered documents keep their body scroll offset. |
| PDF | Restore the page, normalized viewport offset and zoom or fit mode using the viewer's reading position. |
| Files annotations and slides | Match a local annotation ID in the verified source notebook, or a slide index in the same local deck revision. Opening an item in the Lounge can return to the Files reader and its previously paired study file. Recheck the sibling binding and access before reading it. No annotation text or slide content goes into the history. |

### Switching between development, research and book writing

The following examples use invented files from the Linux scenario. A new Lounge starts empty. All three workflows use the same controls and require no conversation or project setup.

- **Yulang development** — Pin a repository folder from Files, then add the Rust resolver, a Markdown specification, a Lean proof and the test notes. The folder opens in Files. The nearest pinned folder gives short labels such as `Yulang / src` and `Yulang / spec`. Each file keeps its own caret in source view. After closing the resolver, use Recently edited to return to the exact line. A pinned specification keeps its place in the pin list.
- **mm-CLT research** — Switch to a TeX manuscript, its PDF and a separate notebook. The manuscript caret, the notebook line and the PDF page, scroll and zoom are independent. Switch back to the proof while leaving the manuscript open. Its unsaved draft remains in the editor.
- **Book writing** — Create a group with the book's title. From Files, pin an outline, the chapter drafts and shared references such as a PDF and field notes. Put a question in the group with **Keep here** and its **⋯** menu. Leave the first draft open while checking the reference and saving the second chapter. Return to the first draft and save it before quitting. After restart, the parent folders and line numbers distinguish two drafts called `Chapter.md`. Open either chapter from its pin, or from **Recently edited** if it is unpinned and closed. The PDF keeps its own reading position.

Source rows can show the last line and PDF rows the last page. These one-based hints come from the local record. A closed row describes the last visit and says nothing about the current edition. The Lounge hides the hint for an unsaved buffer or a known version mismatch. Opening checks access and the edition again.

An open viewer can receive a PDF rebuild through its usual file watch. A changed PDF starts at its initial position even if the old page number still exists. Builds do not promote an output into recent work or disturb the other files' positions. The Lounge never runs a build, scans for outputs, or infers a relationship from a shared filename.

Rows show the file type and a short folder label. For matching names across the Lounge, the label uses the first differing ancestor and the immediate parent, eliding intermediate folders. On narrow screens, matching filenames give the folder label priority over the file type so the distinguishing part remains visible next to the line number. An ordinal distinguishes otherwise identical labels without exposing endpoint identifiers. Removing a folder pin leaves individual file pins in place.

### Storage and access

The [local pin list](../crates/fuzukue/src/client/research/pins.rs) is a plaintext layout under the client profile at `research-desk/pins-<endpoint hash>.json`. The original ordered array loads as ungrouped pins. An edit saves named groups with stable IDs, ordered cards and a separate ordered list of ungrouped cards. Resource pins contain document IDs and locators, folder roots and paths, or memo IDs. A local question uses its notebook ID. An assigned question uses its chat and question IDs. An artifact additionally records its exact handoff cursor and result ID. Paths and filenames can be sensitive. Memo headings come from open editors only. Group names are private user text. The layout contains no file or memo bodies, quotations, question text, result contents, credentials or grants. Each change locks, rereads and atomically replaces the list. A failed write is reported and unreadable data is preserved.

Adding the same item again keeps its place. Scope is the endpoint, profile, Toryo host, root and resource kind. Files match by stable document ID or scoped path, folders by scoped path, and memos by their own ID. The resource sections use only local shortcuts, local history and open tabs. Pinning and unpinning never scan directories, send a list of pins, create chats or post to a model.

The separate [recent list](../crates/fuzukue/src/client/research/recent.rs) is plaintext in `research-desk/recent-<endpoint hash>.json` in the same profile. It stores identity, activity kind, local visit time, a random visit identifier and optional edition and position metadata. A paired study locator can be present. Treat paths and activity times as private. A file lock, reread and atomic replace merge window changes. A delayed position update must match the latest visit identifier, so another window's clear, dismissal or newer visit wins. Returning to the Lounge or activating its window reloads the lists locally. Building the resource sections never scans a folder, fetches previews, reads document bodies or uploads history.

Opening a document checks the server ID and locator, then requests the first revision event through the ordinary file grant. Failed checks leave the shortcut available for retry or removal. A changed binding requires selecting the current file again. A folder must still belong to a listed root. Files checks the requested location on navigation and shows its usual unavailable state if it cannot list it. Opening a memo requires a matching server memo. Browsing and opening use the existing connection to the selected endpoint.

The six phases below describe the question and manuscript features this redesign builds on.

### Synthetic check

```sh
out=$(mktemp -d)
RUST_FONTCONFIG_DLOPEN=1 cargo test --offline --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot,fuzukue-client --bin fuzukue-client research::
bash scripts/shot.sh tests/shots/files-reading.json "$out/files"
for lang in ja en; do
  FUZUKUE_HARNESS_LANG="$lang" bash scripts/shot.sh --research-desk-home "$out/$lang"
  FUZUKUE_HARNESS_LANG="$lang" bash scripts/shot.sh --research-desk-groups "$out/$lang/groups"
  FUZUKUE_HARNESS_LANG="$lang" bash scripts/shot.sh --research-desk-book "$out/$lang/book"
done
```

The [groups scenario](../crates/fuzukue/src/client/shot/desk_home/groups.rs) starts with an empty Lounge and creates two user-named groups. It pins files from Files, attaches passages from the same specification and manuscript to two synthetic chats, and compares the full layout before and after both workers finish. Compare `desk-active` with `desk-updated`, then `desk-day` with `desk-return` after a fresh process. Use the suffixes `-light.png` and `-dark.png` for both groups at 1280 px. Insert `-narrow` for Yulang or `-narrow-research` for mm-CLT at 420 px. The runner checks both groups' geometry, keyboard and touch placement, the two original questions, and the exact result. It alternates between seven closed documents, checking each saved caret and the PDF viewport. Compare `groups-page-day.png` with `groups-page.png` for page two at 170%. It reopens the memo, checks both transcripts and fetches the artifact again after dissolving its group and removing the shortcut. The [handoff suite](../scripts/test-manuscript-handoff.sh) runs both earlier research-day paths and the manuscript checks in both languages.

The [scenario](../crates/fuzukue/src/client/shot/desk_home.rs) uses four launches against one disposable loopback fixture. It creates an invented Yulang repository and an mm-CLT example using the [synthetic TeX and compiled PDF pair](../tests/fixtures/reading-companion/synthetic/note). The examples exist only in the test. The scenario opens the repository, Rust, Lean, a Markdown specification, test notes and a separate research notebook with the same filename, then verifies that the PDF renders. It checks zero-chat entry, pin actions, a closed memo and reading suggestion, dismissal, preserving unsaved Rust and TeX edits, missing files, pin order and removal. Across restarts it checks the manuscript, memo and Beamer carets, a scrolled second PDF page and a changed Markdown file. A second window clears the history while pins and tabs remain. The focused tests cover concurrent writes and isolation across profiles, endpoints, roots and same-name paths. The Files scenario checks returning to a saved annotation and a second slide and reopening slides with a text companion from the Lounge.

The first restart checks the rendered notebook scroll. The next switches from the closed Rust source (line 4) to the PDF (page 2, 170% zoom), the closed spec (line 5), the research and test notebooks (lines 6 and 3), the Lean proof (line 7) and the TeX example. While Rust is active the fixture replaces the watched PDF twice, first with a one-page draft and then with a two-page rebuild. The test compares the complete history before and after each change. It checks that a new auxiliary file and unrelated PDF stay out of suggestions, then reopens the rebuilt PDF from Recently read at page one and returns to the same proof line.

The standalone `--research-desk-book` check creates a fresh synthetic profile. The author pins the outline, two identically named draft files, a PDF and tide readings from a shared folder, and an unsent question in a single named group. Both chapters are saved and all five documents are closed before restarting. Compare `book-day` and `book-return` with the suffixes `-light.png`, `-dark.png`, `-narrow-light.png` and `-narrow-dark.png`. The `-outline`, `-first`, `-second`, `-reference` and `-readings` pairs show the restored passage in each document. This check exercises the same Lounge actions as the other projects.

The [recent-work book example](../crates/fuzukue/src/client/shot/desk_home/book.rs) in `--research-desk-home` edits two files called `Chapter.md`, both under `Drafts` in different parts of a field guide. It checks that the first draft survives a visit to a reference PDF and a save in the other chapter. It saves the first draft, removes the temporary pins and closes both chapters. On the fourth launch it opens the chapters from Recently edited in reverse order, checking the exact UTF-8 carets on lines 9 and 5 and returning to page 2 of the reference at the saved scroll position and 160% zoom between them. All four launches check that the chat list remains empty.

Compare `desk-empty`, `desk-home`, `desk-projects` and `desk-book` with suffixes `-light.png`, `-dark.png`, `-narrow-light.png`, `-narrow-dark.png` at 1280 and 420 px. Inspect `desk-repo.png`, `desk-rust.png`, `desk-lean.png` and `desk-pdf.png` for the openers, `desk-rebuilt-pdf.png` for the new edition, `desk-folder-menu.png` and `desk-tab-menu.png` for the two menus and `desk-missing.png` for a failed read. See [headless setup](headless.md) for dependencies.

## Five UX criteria

1. Start with a question, even with no file open. Keep several questions in one conversation.
2. Return to the exact passage and edition that prompted it. Show when access or freshness is unknown.
3. Edit what remains open. Preview the destination and exactly what will leave the Lounge before sending.
4. Follow the accepted request to replies, worker evidence and results, including after a TODO leaves open work.
5. Resume after an interruption. Distinguish work completed by the system from what the researcher reviewed or archived.

## Question roadmap

| Phase | Deliverable and acceptance check |
| --- | --- |
| 1. Foundation | Persist questions and link explicit chat posts to durable evidence. Retry a lost acknowledgement without duplicate work. |
| 2. Lounge | List, edit, send, review, archive and restore questions. Show failures and retain unsent drafts. |
| 3. Manuscript | Start from a [selection or comment](manuscript-comments.md). Pin it or explicitly send one reviewed question and TeX quote in place. Return to the passage or explain what changed. |
| 4. References | Follow [existing citation and kyogo links](research-connections.md). Check permissions and editions before showing a passage. Keep Git retention and model disclosure separate. |
| 5. Resume | Return to the selected question, location, open points and linked results across sessions. Reconcile edits on reconnect. |
| 6. Validation (here) | Compare two synthetic paths across a Linux restart and changed editions. Check older peers and revoked reads separately. Windows interaction remains a device check. |

## Phase 1 contract

Use the regular conversation server. Offer `research_desk_v1` in the first `hello` on **each** connection and check `enabled_capabilities`. If absent, keep the draft and disable handoff. The [types](../crates/fuzukue-server-protocol/src/research_desk.rs) add one operation. Older chat requests and event streams stay unchanged.

Scope local state to the server profile, `thread_id` and `question_id`. Generate a random stable question ID once on the client (1–128 ASCII letters, digits, underscores or hyphens). A thread must already exist. Devices with access to that conversation share its questions. A save alone never starts work.

```json
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"save","question_id":"q1","expected_revision":0,"content":{"text":"Which bound is sharp?","open_points":["Check equality"]}}}
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"post","question_id":"q1","expected_revision":1,"client_request_id":"send-1","text":"Check equality in the bound."}}
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"get","question_id":"q1","after":0}}
{"op":"research_desk","thread_id":"thread-a","action":{"kind":"list"}}
```

| Action | Response and client rules |
| --- | --- |
| `save` | `research_question_saved` includes the new revision. Create at 0, then replace **all** content at the observed revision. Text and each open point must be nonblank. Defaults are `open_points: []`, `sources: []`, `reviewed_through: 0`, `archived: false`. Limit the whole UTF-8 line including newline to 16 KiB. An identical retry at the immediately preceding revision returns the current receipt. On conflict reload and merge. |
| `post` | Only after user confirmation. Supply current revision, nonblank text and optional ordered `attachment_ids`. The server uses normal chat admission and returns `accepted` with the actual thread and turn cursor. The question revision stays unchanged. |
| `list` | `research_questions` includes up to 16 questions, archived ones included, ordered by ID. While `has_more`, pass the last ID as `after`. Refresh from the start to see concurrent insertions. |
| `get` | `research_question` includes the current question and linked events in ascending order. While `has_more`, pass the last **event.cursor** as `after` (exclusive). Pages hold up to 48 events with a 256 KiB body budget, allowing one larger event. |

### Invariants for clients

- Use [SourceReference v1](source-reference.md) with a thread-scoped resolver (`scope == thread_id`). Persist only opaque IDs, digest and location. Saving records an assertion about a selection. The server neither reads files nor verifies the edition. Only explicit post text and chat attachments enter the conversation. Before resolving or sharing a selection, recheck the grant, binding, exact bytes and separate disclosure permission. Never relabel a reference from another scope.
- Freeze the post until acknowledged. On disconnect retry the **same** request ID, question, revision, text and ordered attachments, even after subsequent edits. A different binding, plain chat collision, stale revision or new post to an archive yields `conflict`. `busy`, `not_found` and `invalid_request` leave no new turn or link. Retain the draft. A storage or transport failure requires reconciliation.
- `handoff_cursor` identifies the accepted user message. Each link carries the posted `revision`, producing `turn_cursor`, optional local `job_id` and existing chat `event`. Follow worker creation origin, worker notification turns and regenerated replies. Ordinary follow-ups need their own explicit post to create a handoff. Never infer ownership from time, proximity, title or text.
- Use `turn_finished` for desk completion, worker reports for evidence, and `result_linked.result_id` with existing `get_result` in the same thread. The job ID **inside** that event is remote. A result may be unavailable. Negotiate `document_events` to see document creation. Live reply previews are omitted.
- Only a user save changes review or archive. Set `reviewed_through` to a linked cursor actually inspected, or zero to clear. Compare with `latest_cursor` (zero before handoff) for new activity. Archiving preserves history and lets work finish. Restore by saving `archived: false`.
- Refetch on reconnect, chat activity or focus. Question metadata has no push stream. On a replay gap reload from zero. The [store](../crates/fuzukue-server/src/store/research.rs) adds three tables on open, with no historical guesses. It keeps current metadata and event pointers. Earlier edits, transcript bodies and remote artifacts have no second archive. The offline Dev history importer excludes questions and links along with live turns.

Focused checks use temporary databases and loopback fixtures. Run `cargo test --offline --locked -p fuzukue-server --lib research::` and `cargo test --offline --locked -p fuzukue-server-protocol --test research_desk`.

## Phase 2 · Lounge / ラウンジ

Open **＋ → Open Lounge → Questions** (ラウンジを開く → 問い). When entered from a chat, Questions starts with that destination. Choose another conversation in the header or create one there. A manuscript is optional. The server still admits only one chat turn at a time. Workers for earlier questions can continue during later turns.

1. Choose **New question**. Write a question and optionally list open points, one per line. **Save question** stores both in that conversation's research data. No chat message is created.
2. Check **Preview message** for the chat title and exact text. Use the information button for the full thread ID. **Send to chat** sends only the displayed question. Open points and source references stay out of the model input. A busy chat leaves the saved question available for a later explicit send.
3. Expand **Details** to see earlier handoffs, worker milestones, brief outcomes and replies. **Open chat** returns to the accepted message. **Open result** uses its linked result ID in the same thread. A server can withdraw a result.
4. **Mark reviewed** saves the displayed linked cursor. Newer activity stays unread. **Archive** moves a question out of the active list without stopping it or marking it read. **Archived → Details → Restore** brings it back. Neither visiting a chat nor opening an artifact changes these flags.

While visible, the question board checks its destination every five seconds and on activation. Refresh also reloads the conversation list. It pages through metadata and fetches only changed histories from the last linked cursor. After an interruption it reads from zero. Polling has no send path. A missing capability disables saves and handoffs. A dropped connection, an inconsistent snapshot, and an unknown state are distinct from a failed turn. The last successful check uses the client's local clock. After 15 seconds without confirmation the previous observation is stale. Step counts come only from linked worker milestones. A desk turn finishing does not complete outstanding workers.

The client keeps one working draft per conversation and unconfirmed posts per question, in plaintext under the client profile's `research-desk/` directory. The filename hashes the endpoint and thread ID. Leaving the Lounge keeps drafts. Returning never posts. An unconfirmed send is reconciled against the linked user message, request ID, revision and any acknowledged cursor. An explicit retry uses the frozen binding. A revision conflict preserves the edit for comparison and offers to save it as a separate question. Phase 5 adds an explicit return view. Drafts remain device-local and the researcher resolves conflicts.

### Isolated Linux validation

Run the server and protocol checks above. For the separate client workspace and the headless scenario, use the following commands with an offline Cargo cache and loopback access.

```sh
RUST_FONTCONFIG_DLOPEN=1 cargo test --offline --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot,fuzukue-client --bin fuzukue-client research::
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/research-ja
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client /tmp/research-en
```

For parallel workflows run the following isolated checks. The fixtures create a temporary Markdown specification and TeX passage. They use the source picker to attach each to its own question and invent all worker milestones, verification summaries and evidence. They require no real repository or paper. Inspect `parallel{,-narrow}-{light,dark}.png`, `parallel-report-{0,1}.png` and `parallel-result-{0,1}.png`. The two similarly titled conversations each receive exactly two explicit messages. The scenario opens both reports and the corresponding result contents and checks the transcripts again.

```sh
FUZUKUE_SHOT_RESEARCH=parallel FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/parallel-ja
FUZUKUE_SHOT_RESEARCH=parallel FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client /tmp/parallel-en
```

The original research scenario starts an unassigned question with no chat and revisits it after testing the original board. It creates a separate destination, verifies an empty transcript at preview, sends once, opens the original result from the Lounge overview and checks the messages in all three chats. Inspect `desk-local.png`, `desk-local-preview.png` and `desk-overview{,-narrow}-{light,dark}.png` at 1280 and 420 px.

The positional fixture uses temporary SQLite storage, real chat admission and synthetic worker checkpoints. The scenario creates a first chat from an empty Lounge, then chooses a different conversation for the handoffs. The fixture drops the first post receipt after commit. The client recovers the handoff by reading its linked message. The first worker returns a result during the second question's turn. That turn fails, and a third question asks for input. The scenario checks the actual chat transcript before and after confirmation, follows the result and tests review and archive separately. See [headless setup](headless.md) for fonts, link libraries and Windows-only checks.

## Phase 3 · Manuscript questions / 原稿からの問い

In an editable TeX manuscript, select text or math in SudaRe and choose **Comment**. You can also edit a saved comment. Check the destination (title, with the thread ID available on demand), quoted TeX and question. When no conversation is associated, choose one in this editor. This choice applies to the single note. The existing batch chooser still binds unassigned saved comments as a group. The editor checks Lounge support while loading conversations. Each save negotiates it again and cannot fall back to a plain chat message.

- **Save** keeps an ordinary local comment. **Add to Lounge** (ラウンジに追加) moves only the displayed note to that conversation's question board. The manuscript stays open. Other notes, the chat composer and the question draft in the Lounge are independent. Neither action writes the manuscript or posts to chat. **Send comments** still batches only ordinary saved drafts for its chosen chat.
- **Ask AI…** (AI に聞く…) opens a review in the editor. Check the destination and entire raw message. **Back** leaves the original comment input intact. **Send to AI** (AI に送る) posts the question followed by a blank line and the mapped selection in a TeX code fence. No surrounding text, file paths, source metadata, other drafts or attachments are appended. For an unsaved manuscript, **Include this unsaved quote** is off on every new review, including a retry. The send button stays disabled until explicitly enabled. Sending never saves manuscript edits.
- For a question already pinned, use the same action in its margin inspector while its original revision, location and quote are current and unsent. A changed, reattached or already posted question cannot silently become a new editor handoff. Review a new selection to ask about a different passage. The Lounge still offers its own question-only preview.
- The note becomes the question text. Pinning keeps the quotation, manuscript locator, context and mapping on this device. The explicit editor send shares the displayed quote with the conversation. For a clean manuscript, each verifiable source span contributes a thread-scoped SourceReference with an opaque document ID, the whole saved file's SHA-256 and its UTF-8 byte range. Each slice must match the selected bytes and the digest must match the loaded revision. An unsaved manuscript, a save in progress or any unverified span yields **no** saved references. The client never hashes the expanded projection as a saved edition.
- Select a mark in the manuscript margin to inspect a question. The book button beside the comments count works even with no visible mark. **Next** cycles through the manuscript's questions, including overlapping selections. Refresh loads linked activity. Opening a result follows the linked conversation and cursor. Opening the Lounge expands the question, including one in the archive. Inspection never marks it reviewed.
- While the editable manuscript is open, the expanded Lounge card shows the local quote and can reveal an exact match. The local fingerprint covers the projection, root and included files, including their document IDs. A changed edition, context, file mapping or missing text requires a fresh selection and **Attach to selection**. Reattachment moves only the local mark. The original quote, saved references, question ID and worker history survive. A legacy comment without a projection fingerprint can still be sent in a batch. Select its passage again before adding it to the Lounge.

The existing endpoint-and-locator scoped plaintext comment book now has an optional `links` array. The comment ID becomes the question ID. A locked, atomic replacement moves exactly one note out of the batch and freezes the creation request before network I/O. A definite initial rejection returns the note to drafts. Uncertain saves remain visible with **Retry save**. Reopening does not submit them. A retry repeats revision zero, the same ID, destination and content. Only the matching revision-one receipt confirms creation. A conflicting later edit cannot be overwritten. The local association does not follow a rename or sync to other devices.

An editor send uses that same creation record and requires a successful local confirmation. Before saving for handoff and again before posting, the client checks the active tab, destination, live projection, mappings and saved base editions. It resolves the root and each selected input through the existing source reader with a fresh authorized read. A clean quote also requires exact saved UTF-8 selections. For an unsaved quote, the client checks the mapped bytes in the live buffer and verifies read access and the base revision without inventing saved ranges. A changed or unreadable source stops disclosure. While checking or posting, the client never rewrites the selection or moves focus on a delayed reply.

Only a live send confirmation can continue from creation to posting. **Retry save** never posts. The post requires the matching unarchived, unsent question at revision one. The Lounge persists the exact text (including quoted TeX), request ID, revision and manuscript flag in its ordinary plaintext pending store before posting. The request ID is stable for this conversation and question. A rejection leaves a saved question available for another review. An uncertain response remains pending until a linked user event matches the binding. Refreshing the margin or the Lounge only reads saved data. If still unsent, retry in the manuscript with the same payload and fresh source checks. The Lounge cannot bypass these checks by replaying a pending quotation. Reopening a tab, restarting, polling and visiting Resume never send.

### Isolated editor checks

Run `bash scripts/test-manuscript-handoff.sh <output-directory>` for the focused tests, both editor languages and both Phase 6 paths. To run the editor scenario separately, use the following from the repository root.

```sh
RUST_FONTCONFIG_DLOPEN=1 cargo test --offline --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-client -- manuscript_comments:: research:: rich_document::tex::tests
FUZUKUE_SHOT_MANUSCRIPT_COMMENTS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-editor /tmp/manuscript-ja
FUZUKUE_SHOT_MANUSCRIPT_COMMENTS=1 FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client-editor /tmp/manuscript-en
```

The editor fixture uses synthetic documents, temporary profile storage and a loopback server. It drops the first Lounge save receipt after commit, restarts the client with the same isolated profile and retries only the save. The first explicit post disconnects before admission. The retry must regain unsaved consent and reuse the original key. Both posts use the editor controls. The first worker returns a result during the second, failed turn. The scenario checks IME composition, nonzero scroll, selection direction, independent drafts, a saved byte range, overlapping marks, undo and a linked result. The series includes 1200 px and 420 px light and dark captures of the handoff and linked inspector. Native IME candidate windows, touch and Windows rendering still require device checks.

## Phase 4 · Saved references / 資料との往復

1. Start a question or choose **Edit**. **Link a passage** (資料を紐づける) lists open documents, Files previews and recent documents from this server. Open another document in Files first if it is absent. Opening the chooser reads no new document content.
2. Choose a file to inspect the saved edition. Select a nonempty text or TeX range and choose **Link selection**. For PDFs use the page controls and **Link page**, or drag a box and choose **Link region**. A single verifiable manuscript selection can preselect a range in its backing file, including an input. The Files reader can carry over an area. Check the selection before attaching. A PDF quote alone cannot identify a rectangle.
3. **Unlink** changes only the working draft. **Save question** stores the ordered [SourceReference v1](source-reference.md) records in the existing question metadata. Drafts written before Phase 4 retain the sources of their base revision. No file, excerpt, path, Git operation or chat attachment is added. Sending still requires the separate text preview and explicit confirmation.
4. Open a numbered link under **Details**, in the manuscript question inspector or on the corresponding chat message. **Back** dismisses the temporary read-only reader. The original tab and its scroll, focus and working buffers remain in place at both widths. Chat links show the **current** question references. The server retains no snapshot of the reference list at post time. The client uses the question history's exact handoff cursor within the same thread, including after reopening a conversation. Ordinary messages with identical text have no link.

The [resolver](../crates/fuzukue/src/client/research/sources.rs) checks the thread, question, membership and optional handoff again on each visit. It looks up the opaque document ID with GetDocument, then requires a fresh authorized document read from the selected server. A tab or a saved digest cannot supply that permission. The reader checks the complete saved bytes, including line endings, and uses that snapshot for both location checks and display. Text ranges are half-open UTF-8 byte offsets. The display substitutes a space for the CR in CRLF to keep byte positions unchanged. A PDF box uses normalized edges on the intrinsically rotated page. Out-of-range pages fail before display. The link action freezes the location and verifies it against another read before updating the draft.

An unsaved or saving buffer blocks new attachment to that document. An existing link can show the verified saved version with an explicit warning while the editor keeps its changes. Changed editions, invalid locations, ambiguous bindings, missing files and denied access stop the visit. Peers that cannot distinguish a missing file from a read failure show an unverified status. A disconnected or unsupported Lounge never falls back to a chat attachment. Return to the draft to select a replacement explicitly.

### Citation review and edition identity

After opening an exact target in the existing [review checklist](writing-navigation-citations.md#review-needed), choose the kyogo entry in the source chooser. Only the selected saved target range is eligible. Its literature query and graph revision stay in the local profile alongside the question ID and reference. Each use rechecks the literature revision as well as the target file. A unique evidence edge also supplies the existing release comparison and labels in record, source, cited order. A missing or non-unique edge leaves the comparison unknown. This workflow never infers a page from a citation key or free-form location, equates editions, writes a review, or moves acceptance to another edition. Another device with only the v1 record can verify the document bytes and location but has no local review context.

### Isolated checks

Run the preceding phase checks and the commands below. The source scenario uses a synthetic two-page PDF and a CRLF TeX document with repeated Japanese text. It checks selection, unlink and discard, exact destinations, saved bytes, chat correlation, changed content, focus, scroll and an independent unsent draft. The manuscript restart scenario checks inspecting saved bytes during a local edit and then undoing that edit. The client tests include a loopback peer that grants a read, denies the next visit and then reports the file missing.

```sh
RUST_FONTCONFIG_DLOPEN=1 cargo test --offline --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-client -- research:: document_content:: manuscript_comments:: rich_document::tex::tests
cargo test --offline --locked -p fuzukue-server-protocol --test source_reference --test research_desk
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_SHOT_SOURCES=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/sources-ja
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_SHOT_SOURCES=1 FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client /tmp/sources-en
```

## Phase 5 · Resume / 昨日の続き

Choose **＋ → Open Lounge → Resume** (ラウンジを開く → 昨日の続き). The usual startup tab and document home remain the defaults. There is no notification, deadline, or automatic visit at midnight. A question or draft is enough to start.

- The selected chat stays in the header. Return to a draft or pick up the most recently used question first. Shortcuts lead to up to three other recently used chats still in the conversation list. The header chooser covers the rest. Only the selected conversation supplies the cards. A missing question gets a notice on a successful refresh. A connection failure leaves local drafts available and hides unverified history.
- The heading is the current saved question. **Sent to chat** identifies each original message by its handoff cursor and repeats the actual text if it differs or there were multiple posts. A worker report shows its own event number, supplied summary, reason and evidence identifiers. Chat replies are labelled separately. Use **Open chat**, **Open result** or **Details** to check the linked records. A worker can finish long after another handoff. Each question shows the handoff with the most recent linked event first. Archived questions with activity beyond their review cursor can appear with their archive label.
- **Still open → Edit** uses the normal draft and explicit save. Open points stay out of chat. Continue an existing draft before starting another in the same conversation. If a different device changes the saved revision, compare the retained draft with the current card and choose whether to save a new question. Reconnect refreshes the evidence and never resubmits the edit. Only the Lounge's explicit actions can send, mark reviewed, archive or restore. Finishing work says nothing about the author's decision.
- **Last read** identifies the exact saved reference previously visited. Use the numbered link for a fresh Phase 4 check. If that reference disappears, a different link at the same list position never inherits the mark. A missing file, changed edition or denied read cannot be replaced with cached text. For a local manuscript mark, **Return to manuscript** can reopen the document and its inspector. The Phase 3 projection and range checks gate selection, including after explicit reattachment. A stale or missing mark needs the author's attention. Ordinary document visits can appear in the separate recent lists on the Lounge overview and leave this question history unchanged.

### Local history and dates

The [return index](../crates/fuzukue/src/client/research/resume.rs) lives in the client profile under `research-desk/resume-<endpoint hash>.json`. It keeps up to 96 distinct conversation and question pairs in visit order. The plaintext records contain opaque IDs, a timestamp, the linked cursor observed if known, an optional SourceReference and a local manuscript document ID. They contain no quotations, chat bodies, conclusions, access grants or review flags. The locked read-modify-write and atomic replacement are independent of working drafts. With the client closed, removing this index clears the visit order and remembered locations for the endpoint. It leaves the separate drafts, comment books and server records intact.

Explicit question edits, saves, handoffs, details, evidence links, manuscript interactions and verified passage visits record a place. Repeated typing is coalesced for a minute. Background checks and incoming replies do not move that place. Today and yesterday use the local calendar. Older visits show their date and time without a one-day cutoff. Activity since a visit compares linked cursors for that question. It is independent of review and does not estimate an event's wall-clock time. The client rebuilds evidence from the current server, so removed records and withdrawn artifacts may be unavailable.

### Isolated restart checks

Run the preceding focused checks and `cargo test --offline --locked -p fuzukue-i18n --lib`. For the client use its own manifest and `RUST_FONTCONFIG_DLOPEN=1` as in Phase 4.

```sh
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_SHOT_RESUME=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/resume-ja
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_SHOT_RESUME=1 FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client /tmp/resume-en
FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_SHOT_RESUME=1 FUZUKUE_SHOT_SOURCES=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/resume-source-ja
```

The first process leaves a private draft in one chat and a worker running in another. A synthetic peer advances the worker before the second process opens the Lounge. Check the 1280 and 420 px light and dark captures, edit open points, follow the exact result and verify the transcript and review cursor. The source variant returns to the second identical TeX passage after restart, removes the synthetic file, then removes the link. The Phase 3 editor scenario also closes the manuscript tab and reopens a reattached selection from Resume. Calendar boundaries use synthetic dates in unit tests. Native Windows rendering, IME and touch still require device checks.

<a id="phase-6"></a>

## Phase 6 · Two ways back to work / 二つの入口から翌朝まで

Run from the repository root with the [Linux headless dependencies](headless.md) and a populated offline Cargo cache. Each path gets a fresh home, document root, profile, SQLite store and loopback server. Launches share state only within their path. The [runner](../crates/fuzukue/src/client/shot/research_day.rs) uses [invented questions and documents](../tests/shots/fixtures/research-day.json). No account, live workspace, provider or external worker is needed.

```sh
set -e
export RUST_FONTCONFIG_DLOPEN=1 CARGO_NET_OFFLINE=true
out=$(mktemp -d)
for lang in ja en; do
  for path in proof explore; do
    FUZUKUE_HARNESS_LANG="$lang" bash scripts/shot.sh "--research-desk-$path" "$out/$lang"
  done
done
printf 'Paired captures in %s\n' "$out"
```

Pair `proof-` and `explore-` by stage within a language. Each has `-light.png`, `-dark.png` (1280 × 960), `-narrow-light.png` and `-narrow-dark.png` (420 × 960). The nine stages are `entry`, `preview`, `offline`, `working`, `index` (scrolled), `source`, `morning`, `return` and `changed`. The proof changes **after** returning to write. Exploration replaces a changed reference **before** continuing the draft. For regressions run the Phase 1 server, Phase 4 protocol and client, and Phase 5 localization checks above, then `RUST_FONTCONFIG_DLOPEN=1 bash scripts/test-desktop.sh` for the full desktop suite.

### Compare the two paths

These counts describe button activations in this script through the first explicit send. Each path requires a selection and question text. The survey adds an open point before sending, the proof after recovery. Setup, selecting text, typing, moving focus and scrolling are excluded. The fixture prepares the selection through the editor API and enters text programmatically. The counts give no timing or preference data.

| | Writing a proof | Exploring without a manuscript |
| --- | --- | --- |
| Starting point | Clean `proof.tex` in an existing chat. Select the displayed formula (10), R(h) = h² + h³. Ask its exact order as h → 0. | Empty Lounge, no chat or manuscript tab. A previous Files preview makes `survey.txt` available. Ask which slope advanced more, including both values in the question. |
| To send | **3** · Comment → Ask AI… → Send to AI. Review the actual formula with the question. | **11** · ＋ → Open Lounge → Questions → New chat → New question → Link a passage → survey.txt → Link selection → Save question → Preview message → Send to chat. Record elevation as an open point. |
| Focus | The editor keeps the formula selected with manuscript typing focus through handoff and disconnection. | Typing starts in the draft. The temporary reader returns focus to the question after linking. No manuscript tab is opened. |
| Visible source | The local TeX quote and mark accompany the saved byte range. On return the inspector shows the question, reference and result beside the selected formula. | The link shows a byte range and short digest. The reader highlights the **second** identical CRLF survey row under Main survey. The pilot row would give the same text. |
| Back to work | Return to manuscript, close the inspector, move to the end, write a sentence and save. Revisiting the open tab shows a stale mark, leaves the caret alone and refuses the old saved link even though (10) survived. | A new first line invalidates the old link. Go back, edit, unlink, choose the file and reselect the main row. Save and verify it. Edit → Resume → Continue draft restores typing focus and the question. |
| Still up to the researcher | Check the chat and quoted formula, decide whether the sign case is settled and whether the old answer applies to the revision. | Find the right file and occurrence, include the needed observations in the message and decide if comparing elevations is justified. Replacing the link leaves the earlier answer in place. |

Both previews leave chat empty. The proof posts the exact question and TeX quote. The survey posts only the question. Open points and reference metadata stay outside both messages. The fixture drops the first receipt **after** admission and interrupts Lounge list reads. The proof client restarts with the pending post, recovers the accepted message from the margin and then adds the open point about negative h. The survey stays open and checks that Resume hides unverified records. Refresh recovers each original post without resending. A synthetic peer then asks about duplicate index entries in the same conversation. Its handoff #5 finishes with its own result while #1 still shows step 1/2. The runner checks both the exact saved selection and the transcript before closing.

The morning process takes three actions to reach **＋ → Open Lounge → Resume**. Four more check the numbered source, go Back, open the linked result and return via the Lounge button in the top bar. Last read, yesterday's visit, the open point, activity since that visit, the report and evidence identify where to resume. The researcher need not remember byte offsets, the date, handoff numbers or result IDs. The test checks distinct artifacts, the original message without attachments, exactly two posts across all launches, a zero review cursor and an unarchived question. Work finished and unreviewed activity can appear together.

### Short dogfood exercise / 短い試用

1. Use only these synthetic examples. Pause at each preview and write down what will reach chat. Compare with the draft and the saved passage.
2. Look at the offline and working pairs. Identify the evidence that the first send was accepted. Scroll to the index result and check which job actually finished.
3. Take a break. Start with the morning pair alone. Reconstruct the next action without opening chat, verify the passage and result, then inspect the return and changed pairs. Note any unexpected focus change, hidden evidence or fact you had to recall.

架空の例だけで試します。送信前に、会話へ渡る情報を書き出します。切断後、どの問いが受け付けられたか、先に終わった仕事はどれかを見分けます。少し時間を置いて「昨日の続き」だけを見て、次に何を確かめるか考えます。式 (10) または本調査の行と結果を開き、原稿か下書きへ戻ります。版が変わったときに選び直す箇所、入力先を見失った場面、覚えておく必要があったことを記録します。

### What this leaves open

- A real client restarts against the same running fixture. The script backdates only the isolated visit timestamps to yesterday at 18:40 local time. The first morning Lounge request completes the scripted worker. Long outages, a server restart and the quality of real answers remain untested.
- Resume covers the selected chat. The proof needs an existing conversation and an extra edit for the open point. Exploration assumes a recent file. Long answers and the other card can require scrolling. Exact links need a fresh read. Replacing a saved reference and moving a local mark are separate decisions.
- Older peers and revoked reads have focused client tests. These two UI runs exercise lost receipts and changed editions. Windows rendering, native IME, touch, actual selection gestures and how people prefer to work still require observation.
