# TeX 移行用の組版エンジン

[固定した Yuami（旧 Yulang）](https://github.com/momota1029/yuami/tree/7ae766fa834287ac6450ed6dafe3f1c035441b45) のソースから、対話・執筆・単体変換で使う組版エンジンをビルドする。TeX と Yumark の変換、寸法表、図表の組版と LaTeX 出力は Yuami のリポジトリにある。配布ビルドとローカルの再現には [同じスクリプト](../../scripts/build-tex-layout.py) を使う。元の Yuami の作業コピーには書き込まない。元のコードには同リポジトリの MIT / Apache-2.0 ライセンスが適用される。

```sh
python3 -B scripts/build-tex-layout.py --source-only --yulang ../yulang --out /tmp/yulang-tex
```

固定版には Yumark の字下げブロックと本文不足の診断が含まれる。
`yumark_canvas` は、波括弧と字下げの両方でスライドへの挿入位置を返す。
`\slide[題]:` と `\frame[題]:` では、字下げした本文の最終行の直後を使う。
末尾に図がある場合は図の閉じ括弧の後になる。波括弧でスライド全体を囲んだときは、その閉じ括弧の前になる。
実行時に生成されたスライドなどで位置を一意に定められない場合は挿入位置を返さない。
手元でも配布版と同じ動作を試すには、展開先で `yumark_canvas` をビルドする。
Windows の `scripts/fuzukue-v3.ps1` では展開先を `-Yulang` に指定する。
`python3 -B scripts/test-v3-indent.py /path/to/fuzukue-v3-server` で、
本文・資料の組版、編集位置、診断からの復帰、PDF と TeX の出力を検査できる。

展開時に [通過曲線の定義](through.yu) を `std::mark::drawing` に加える。
［通過曲線］で描いた原稿には、この組版エンジンか、同じ `through` を提供する Yuami が必要になる。
［角］を使った原稿は `corners` 引数のある版が必要。以前の組版エンジンを使っている場合は再ビルドする。
既存の `std::mark::drawing` が使える環境では、原稿の `use std::mark::drawing::*` の行を
`through.yu` の内容で置き換えてもよい。組版用の標準ライブラリには変更を加えずに済む。
[作例](through-example.yu) と [実装、測定条件、制限](../../docs/experiments/through.md) を参照。

同じ手順で [関数グラフの定義](graph.yu) も `std::mark::drawing` に加える。
関数グラフの [作例](graph-example.yu) は fuzukue で各図を再編集できる。
作図機能だけを備えた Yuami で試す場合は、作例の `use std::mark::drawing::*` の行を
`graph.yu` の内容で置き換える。[式と原稿の対応、描画上の制限](../../docs/experiments/graph-editor.md) も参照。

指定する Yuami のローカルリポジトリに固定コミットが含まれていることを確かめる。出力先には存在しないパスを指定する。通常のローカルビルドでは `--source-only` を外し、必要に応じて `--release` と `--fonts` を指定する。実際の配布版では [フォントの収集処理](../../scripts/release/tex-fonts.py) により配布許諾文と一緒に書体を用意する。[Yuami の寸法表生成スクリプト](https://github.com/momota1029/yuami/blob/c15106186c7ae7112ee1006af190acf939dd0b02/tools/tex-layout/metrics.py) は TeX Live の TFM から寸法を取得し、`ams_symbols.py` は AMS の記号から改名した補助書体を作る。原稿内の TeX コマンドやスクリプトは実行しない。

TeX の段落が行内数式だけのとき、移行先では `\in_text[$ x_i $]` として本文の位置と文字サイズを保つ。対応表では数式の範囲に外側の `\in_text` を含めない。独立した数式は引き続き `$$ … $$` で表す。

`\left|x\right|` は `lr(| x |)` に移し、短い式でも伸縮の指定と添字の範囲を保つ。例えば `limits("sup") lr(| x |)` は記号の前に細い空きが入る。`\lvert x\rvert` に対応する `abs(x)` は演算子の直後に空きを入れない。高さのある中身を固定の縦線で囲むには `fixed(| frac(a,b) |)` を使う。

配布版の `ams_symbols.py --subscripts --math` は、配布用フォルダの `LiberationSans-Regular.ttf` から下付き文字を、TeX Live の `amsfonts/cm` からサイズ別の Computer Modern 数式字形を取り込む。下付き文字には同じフォルダの `Liberation-LICENSE.txt` も必要となる。補助書体 `FuzukueSymbols-Regular.otf` と、両書体のライセンスを収録した `FuzukueSymbols-OFL.txt` は一緒に配布する。
拡大用の括弧・積分・総和などには同じ配布元の `cmex10` と、利用できる場合は `cmextra` の `cmex7`〜`cmex9` を使う。直接 PDF とプレビューでは、4 段階の字形を超える括弧や根号を TeX の部品から組み立てる。丸括弧は中央を 0.6 em ずつ、波括弧は中央の上下を 0.3 em ずつ伸ばす。根号の横棒は上部の部品の右端から始まる。部品が一つでも不足する場合は記号全体に従来の MATH 書体を使う。

原稿には例えば `sqrt(matrix(a; b; c; d))` と書く。組み立てた記号も PDF の文字列では一つの根号に対応する。和文の js 系では、添字内の分数線や根号の太さをページ拡大前の書体サイズから決める。添字で伸縮する括弧や根号は、本文サイズまでの通常字形を試してから、拡大用の書体に移る。行列の各セルは本文の数式サイズで組み、行列全体は添字の数式軸にそろえる。

補助書体 1.004 以降は、TeX Live に `amsfonts/symbols` と `amsfonts/euler` があれば、AMS 記号、黒板太字、フラクトゥールの 5・7・10 pt 用の字形も取り込む。例えば `sqrt(r_(bb(K))n slash 2)` の添字と `frak(g)` の本文では、それぞれの大きさに合う字形を使う。旧版の補助書体でも未収録の字形には従来の数式書体を使える。

補助書体 1.005 では、太字の数式に Computer Modern の太字ローマン体（CMBX）と太字数式イタリック体（CMMIB）を追加した。例えば TeX の `\bm{v^+(z,w)}` では上付きのプラス記号に CMBX、コンマに CMMIB を使う。数式中の文字コードは変えず、本文と添字で字形を選ぶ。該当する太字が未収録の補助書体では、記号の太字用の送り幅を保って従来の字形を使う。

長い式の上の帽子とチルダは `widehat(A(n))`、`widetilde(M(n))` と書く。`amsart` の既定や `amsfonts`・`amssymb` を読み込む原稿では設定を省略する。`amsmath` だけを読み込む場合や `amsart` で `noamsfonts` を指定した場合は、該当する数式があれば `article(amsfonts=false, manuscript::get())` のように元の文書クラスに設定を加える。TeX への再出力では使った記号だけ LaTeX 標準の定義に戻す。

根号の横棒は太さにかかわらず下端を根号に合わせる。jsclasses でも、添字に書いた `Big(bar)` や `bigg(paren.l)` は本文の数式サイズを基準にし、中の文字は添字のサイズを保つ。

別行数式の高さと深さは、ページ上で合計を一度だけ丸めてから基準線の上下に分ける。標準の AMS 論文では高い数式どうしの最小間隔に 1 TeX pt（約 0.9963 bp）を使う。

AMS 論文で `{\[x=y\]} Next` のように数式のグループを閉じた後に本文が続く場合は、行頭の単語間隔を `\space;Next` として残す。再出力時は `{\space}Next` として、別行数式の直後にも空白が消えないようにする。本文中の通常の空白と数式内の `space` は従来どおり扱う。

標準の `article` と `jsarticle` では、著者の `\thanks{所属\\連絡先}` を `\thanks[所属\newline()連絡先]` に移す。原稿の折り返しと明示した改行を区別し、`\\[.4ex]` のような行間指定も残す。

和文の `jsarticle`、`jsbook`、`jsreport` では、最終段階の行分割に upLaTeX が本文書体を選ぶ前の全角 3 字分を使う。`emergency_stretch` の明示値は本文の em 単位で優先する。定理の直前に `\smallskip()` などを置いた場合は、空きの前後を改ページ候補として比べる。

証明が列挙で終わるときは、最後の項の後に証明終了記号の行を置く。和文の列挙でも本文の英単語を分綴し、欧文の節見出しでは単語間の空きを縮めて収まるか調べる。図表直後の別行数式では改段落の有無を区別する。可換図の基準線は、単行なら文字の基準線、複数行なら行列の中央にそろえる。

`jsarticle` の概要では、行内数式を小さいサイズの字形で測る。未解決参照の `??` は直接 PDF では太字になり、TeX に戻すと元の参照キーを使う。

和文の章題が2行以上になるときは、章題用の行送りで組む。定理とその中の列挙が同時に終わる場合は末尾の空きをまとめ、証明冒頭の空きは見出しの前に置く。説明リストの項目名は自然な幅を保つ。複数行の数式では式の中の `aligned` などにも文書設定の `jot` を適用する。

単段で次ページに送られた図表の後に `\newpage()` を置くと、次ページでは図表の下から本文が始まる。`\clearpage()` では図表の出力を終えてから、さらにページを改める。

表題を表の上に置く場合は、表題下の空きを使う。ページ上部の図表と本文の間隔は、改ページの位置を決めてから調整する。定理末尾の数式に続く節見出しでは、数式と定理の下の空きの大きい方を残す。固定ページの講義原稿で `display_spacing` を指定した場合は、その縮み量で収まる限り、本文の行間を保って通常の別行数式の前後を詰める。

和文の `jsarticle`、`jsbook`、`jsreport` では、定理と命題が共有する通し番号を式の親にできる。
たとえば `\renewcommand{\thepfstatement}{P\arabic{pfstatement}}` は `\counter_prefix("pfstatement", "P")`、
`\numberwithin{equation}{pfstatement}` は文書設定の `equations="pfstatement"` に移す。
本文に出るのがこの系列を共有する補題だけでも、補題と次の証明中の式は「補題 P1」「(P1.1)」になる。
変換対象は英字の接頭辞と、文書内で使われた通し番号の系列。複合的な番号書式は展開しない。

単段の和文リストに続く長い別行数式は、項目の左端を保ち、通常は紙の右端に1文字分を残せる場合に限り余白を使う。`\left[x\right]^2` は `lr([x])^2` に移し、括弧全体に肩を付ける。既存の `[x]^2` の扱いは変わらない。

数式の列をそろえる位置で、`={}&` の空グループは等号の右に関係記号の空きを作る。この場合は `=thick &` と書き出す。`=&` は従来どおり空きを足さない。

TikZ の `\node[circle,draw,minimum size=8mm] (a) at (0,1.8) {$a$};` は `\pin(circle=true, min_width=0.8, (0, 1.8))[$ a $]` に移す。座標を拡大しても最小直径は 8 mm のまま。斜めの矢印も円周に接続し、再出力 TeX にも `circle` を残す。自動変換の対象は座標が明示され、最小直径が 2.25 em 以上で、数式の英小文字または数字1字を囲む標準の円。追加の装飾やクリッピングを含む場合は、この変換を適用しない。

行内の `(x,|dot|,y)` では中央の点の両側を行幅に合わせて伸縮する。`a,wide |x|` や `a,wide || x ||` では、広い空白に加えて数式のコンマに続く細い空きを残す。

Computer Modern を使う AMS 論文、標準の `article`、jsclasses の別行数式では、TeX のフォントメトリックから文字の高さと深さを 100 万分の 1 em 単位で読み込む。横に並んだ根号や分数は、最も高い上端と最も深い下端を独立に選ぶ。総和記号の上下限では添字用の書体と実際のサイズ比を使う。横の空きだけを詰めて 1 行に収める場合も、元の上下の寸法を保つ。

jsclasses の数式では、同じ文字に付いた上下の添字の間を、文字のサイズに対応する数式用フォントの罫線 4 本分以上空ける。例えば `limits("inf")_(x in B^2_-)` の `B` が 7 pt のとき、上下の添字の最小間隔は約 1.36 TeX pt になる。上付きだけ、下付きだけの場合はこの調整を行わない。

行送りの検査では AMS の 8・10・12 pt で同じ式を繰り返し、最初と最後の基準線の間隔を原本、直接 PDF、再出力 TeX で比べる。

`TEX_SYMBOLS=/path/to/FuzukueSymbols-Regular.otf python3 -B tools/tex-layout/test_ams_symbols.py` で、サイズ別の字形の輪郭と横幅を TeX Live の元フォントと照合できる。

AMS 論文、標準の `article`（`japanese="ptex"` を含む）、jsclasses で Computer Modern を使うとき、プレビューと直接出力の PDF は数式の大きさに応じて 5・6・7・8・9・10・12 pt の字形を選ぶ。12 pt の記号用書体は TeX と同じく cmsy10 を拡大する。jsclasses で紙面を一括拡大するときは、拡大前の大きさで字形を選ぶ。`nomag` では実際の大きさを使う。補助書体の内部番号は原稿や PDF の選択テキストに書き込まない。旧版の補助書体や未収録の字形では、従来の数式書体を使う。

`\texttt` と行内の `\verb` は `\code("...")` に変換する。
配布版には等幅の Latin Modern Mono の 8・9・10・12 ポイント用の書体も含める。
WSL へのコピーでは書体一式を照合する。旧版の配布物にこの四つの書体がない場合も起動できる。

jsclasses で使う欧文斜体は Latin Modern Roman Italic の 7・8・9・10・12 ポイント用の書体をまとめて読み込む。
Beamer の欧文斜体には Latin Modern Sans Oblique の 8・9・10・12・17 ポイント用を使う。
この 5 書体がない旧版でも通常のサンセリフ体で表示できる。
拡大率を適用する前の文字サイズで書体を選ぶ。旧版のフォント一式でも読み込めるように、
追加書体の位置はファイルの有無と PostScript 名から決める。
論文の `flushright` と `flushleft` は `\flushright:` と `\flushleft:` に移し、各段落を字下げする。行内の `\\` は `\newline()` として残す。手書きの文献内では `A. Writer. \newblock()Title.` のように区切りを扱う。直前の空白と `\newblock()` の幅は別に計算する。amsart は区切り自体に幅を加えない。Beamer の配置指示は従来どおりスライドの指定で扱う。

Computer Modern の文字幅、斜体補正量、単語間の空きと伸縮量は TeX Live の TFM から再生成できる。

    python3 -B /tmp/yulang-tex/tools/tex-layout/metrics.py /tmp/tex-tables
    for file in examples/math_pdf/measure/tex_metrics.rs src/typeset/pdf/mixed/latin/widths.rs
    do
        cmp "/tmp/tex-tables/$file" "/tmp/yulang-tex/crates/yu-core/$file"
    done

元の TeX と照合するときはフォント一式を揃えてから、補正なしでの検査を実行する。
表題の著者・日付が空の場合、節・式の番号、証明の見出し、欧文斜体の書体と直後の文字位置を調べられる。

    python3 -B scripts/test-jsclasses.py target/debug/examples/tex_to_yumark --only undated book-number italic proof

### 編集後の TeX を再度組版する

同じ版の `tex_to_yumark` と `fuzukue-v3-server` を用意する。
検査には Python 3.11 以降、PyMuPDF、TeX Live の日本語・欧文環境、原ノ味フォント、
XeLaTeX、LuaLaTeX、upLaTeX、dvipdfmx を使う。パッケージには
`enumitem`、`etoolbox`、`emptypage`、`xeCJK`、`amsmath`、`amsthm`、`array`、`longtable`、TikZ などを含める。

    python3 -B scripts/test-tex-roundtrip.py target/debug/examples/tex_to_yumark \
        target/debug/fuzukue-v3-server --all --out target/tex-roundtrip

出力先には新しいディレクトリを指定する。`--out` を省くと一時ディレクトリに出力し、終了時に削除する。
`--all` を省くと代表例に絞り、`--only grid picture` なら表と図の編集だけを試せる。
`--only formula-index` は、式の幅に応じて同じ行と次の行を使い分ける索引を検査する。
短い式と長い式を含む 6 項目で、見出し、式の先頭と右端の項目の位置を比較する。
`--only longtable-c longtable-l longtable-r` は複数ページの表と、左右に寄せた短い表を検査する。
85 行の表では、各ページの罫線の位置を元の PDF と照合し、見出しの「列名」を「項目」に一度書き換える。
再出力した PDF の全 3 ページで見出しが変わり、表題が最初のページだけにあることも検査する。
TeX エンジンに渡すファイルはスクリプト内の固定例とその変換結果に限る。外部の原稿を渡す機能はない。

1. 元の TeX を組版し、参照 PDF なしで生成した Yumark の PDF と比較する。`positions.csv` に和文の文字数、位置、サイズの最大差を記録する。
2. 実際の編集サーバーで原稿を開く。表の地名と図の説明を変更する例では、保存後に読み直した版から TeX を書き出す。
3. 出力を再コンパイルし、用紙寸法、ページごとの和文、内部リンクの移動元と移動先、式番号、保存した変更を照合する。
   箇条書きでは、アルファベットや数字が途中から始まる場合と、証明の冒頭が第 1 項になる場合に、ラベルと本文が同じ行にあることを調べる。
   `roundtrip.csv` にページ数、リンク数、余白の警告数を記録する。表と可換図式では長い罫線と矢の軸の位置、
   一段組・二段組の段落、見出し、概要の代表例では和文の文字順、座標とサイズも比較する。距離の単位は PDF ポイント。

和文の jsclasses 原稿を XeLaTeX に書き戻すときは、行内数式の前後で通常の改行候補を選べるよう
`\tolerance=1000` を使う。数式の縮小や強制改行は行わない。長い式の前後では空きの大きい行が
残ることがあるため、ログの Underfull と Overfull は分けて記録する。

### AMS の別行数式

    python3 -B scripts/test-ams-roundtrip.py target/debug/examples/tex_to_yumark \
        target/debug/fuzukue-v3-server

pdfLaTeX で `amsart` の固定例を組み、参照 PDF を使わずに移行する。Yumark の PDF と、
編集サーバーで書き出した TeX を再度組版した PDF の両方を元の PDF と比較する。
8〜12 pt の 5 サイズで左・右の採番を試し、各 25 例の式番号と行数を照合する。
測るのは直前の文から各等号と次の文までの基線の距離、番号の基線と横位置。
いずれも許容差は 0.06 PDF ポイント。ページの余白や数式の全字形はこの検査に含めない。

### 標準 article の和文

標準の article を upLaTeX で組む原稿には、移行時に
`article(japanese="ptex", manuscript::get())` を使う。
本文や表題などの和文と、エディタのエンジン指定や dvipdfmx などの手がかりから判定する。
コメント中の和文だけでは切り替えない。fontspec や xeCJK などの指定がある場合は従来の扱いを保つ。

直接 PDF では、和文の字間の伸縮と和欧文の境界の空きを upLaTeX に合わせる。
再出力した TeX は `pxjahyper` を含む環境で `uplatex main.tex` を実行し、
参照が確定したら `dvipdfmx main.dvi` で組む。
既存の `japanese_scale=0.962216` だけの指定は倍率のみを変える。
元の組版が標準の upLaTeX なら、この倍率指定を `japanese="ptex"` に置き換えて切り替えられる。

### Beamer

標準の Beamer で `slide_font(japanese="ptex")` を使った原稿は、既存の `.yu` も含めて
upLaTeX 用の TeX に書き出す。`pxjahyper` を含む環境で `uplatex main.tex` を実行し、
参照が確定してから `dvipdfmx main.dvi` で PDF にする。絶対配置の図やほかの書体を使う場合は、
出力先の TeX の先頭にある `% !TeX program` に従う。Yumark の直接出力には TeX のインストールは不要。

移行後の原稿では `std::mark::beamer::theme` の `beamer` で書式を一度設定し、
本文には `\frame`、`\itemize`、`\columns`、`\table` などを置く。
タイトルや本文の位置は組版時に計算する。移行と再読み込みの手順は
[プロジェクト対話](../../docs/experiments/project-dialogue.md)を参照。
以下の値は組版処理の中で使う。

自作 Beamer テーマの段落には `slide-v1` の `flow` で本文領域と整列方法を渡す。
用紙や左右の余白に端数がある場合、配置用の整数座標から元の行幅を復元できない。
そこで `flow width W` に本文の行幅を残す。段組みの中では各段の幅を使う。
以前の原稿のように `width W` がない場合は配置枠の幅を使う。
`s` に続く値は段落間隔、リストの深さ、前・中・後の空きと各空きの縮み量、周囲の文字サイズ。
距離は 1/1000 PDF pt、文字サイズは TeX のサイズ指定に従う。
旧形式ではこの列を省略し、段組みの指定または末尾へ進む。行折り返しと段の高さが決まった後に
`slides/tex/flow.rs` が残りの高さを配分する。元 PDF の文字座標は必要ない。

別行立ての式の直前は、折り返した最終行の右端から 2 クワッド先と、数式の左端を比較し、
通常の空きと短い行用の空きを選ぶ。空行や `\par` を明示した場合だけ、式と本文の境界に
`new-par` を加える。段組みの場合は段の指定の直前に置く。本文から連続する式の後で
段落間の空きを二重に足さない。文字や式を編集すると、行の長さと上下の空きは再計算される。

Beamer が本文の書体を数式にも使うときは、欧文変数の指定を本文の書体名に加える。
`-sansmath` は Liberation Sans Italic、`-serifmath` はサイズに応じた Latin Modern Roman Italic を使う。
LuaLaTeX では字形の右側の張り出しと下付き添字の位置も考慮する。
`\usefonttheme{professionalfonts}` では通常の数式用フォントを使う。
オプションなしの `\usepackage{newtxmath}` もある場合は `-newtx` を選び、
欧文・ギリシャ文字と一部の記号の計 87 字に newtxmath の寸法を使う。
字形は STIX Two Math なので、細部の輪郭には差が残る。
対応する書体を持たない環境や以前の原稿では通常の数式用フォントを使う。

背景色を指定する `slide-fill R G B` に `top H R G B` を加えると、上辺の帯が用紙の端まで届く。
続く `progress N M R G B` は全 M フレーム中の N 番目を示す。帯の高さ H は 1/1000 PDF pt。
同じフレーム内の `\pause` で進捗を進めず、ヘッダーとフッターの `strip` は最初から表示する。

    python3 -B scripts/test-beamer-layout.py target/debug/examples/tex_to_yumark
    python3 -B scripts/test-beamer-themes.py target/debug/examples/tex_to_yumark

後者は固定した TeX 原稿を XeLaTeX と LuaLaTeX で組み、参照 PDF を渡さずに移行する。
和文の順序と各文字の位置・サイズに加え、上辺の帯の色と長さ、見出しの罫線、
フッターのフレーム番号、段階表示の途中の本文と背景を検査する。
16:9 と 4:3 の数式例では、本文の折り返し、別行立ての式の連続、段落を切った場合の上下の空き、
`onlymath` と `professionalfonts` を指定したときの欧文変数の書体も調べる。
箇条書きは段ごとに三角印や番号の位置と色を照合する。
検査には TeX Live の newtx と配布用の補助書体 `FuzukueSymbols-Regular.otf` も必要になる。
2 区間の進捗表示は [beamer-phases.tex](../../crates/fuzukue-v3-chat/tests/beamer-phases.tex)
を Rust の生成コード検査と PDF 比較の両方で使う。LuaTeX が線で引く部分を矩形に直し、
上書き後に見える帯の長さと色を各ページで比べる。

組版の照合方法、元 PDF を使う場合の制約は [プロジェクトの対話と移行](../../docs/experiments/project-dialogue.md) を参照。
