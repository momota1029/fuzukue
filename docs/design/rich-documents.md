# リッチ文書の構文と画面案

## 目的と前提

資料を左右どちらかに、文書を反対側に置き、論文を参照しながら文章と図を組み立てる。文章そのものも図のように配置できるよう、レイアウト情報を文書に十分書ける形式とする。表、絵文字、数式グラフ、進捗、タブ、固定表示する図、薬の作用機序グラフを扱う。

以下は要望と先行提案をもとにした**未実装の設計案**である。構文や画面の細部は決定事項ではない。薬 A、受容体 R は架空の例であり、実際の薬効を主張しない。

「HTMX 的」は段階を分ける。まず外部ファイルや既存の結果を読み表示する。後に画面操作から文書を編集することを検討する。ボタンからのコマンド実行は別途判断し、この案では定義しない。既存ライブラリの解析・配置・描画機能を優先し、足りない接続だけを作る。

## 構文案

UTF-8 の Markdown を正本とし、段落、表、絵文字、通常のリンクは Markdown で書く。拡張ブロックは行頭に置き、前後を空行で区切る。既存の会話用 `<fuzukue:…>` に倣うが、以下の文書要素は新しい提案であり、既存パーサーが受理するとは限らない。名前空間は各最外要素で `xmlns:fuzukue="urn:fuzukue:doc:v1"` と明示する。子要素にも接頭辞を付ける。

ブロック要素と図内のノード・辺には文書内で一意な安定 `id` を付ける。並べ替えや文言変更では ID を変えず、新しい要素を追加するときだけ新規 ID を作る。参照先の欠落、重複 ID、不正な属性は位置と理由を示し、元のテキストを残す。未知の要素は生の開始・終了タグと内容を表示し、隣接する Markdown は通常どおり読めるようにする。未知の入れ子も削除しない。

要素の属性は二重引用符で囲み、XML と同じく `&amp;`、`&lt;`、`&quot;` でエスケープする。Markdown を含む領域は `<fuzukue:markdown>` の中で XML の文字エスケープを解いた後に Markdown として解析する。したがって本文の `<` や `&` も `&lt;`、`&amp;` と書く。コード例としてタグを表示するときは通常の Markdown コードフェンスを使う。対応しない構文では入力を保存したまま表示する。

| 要素 | 役割 |
| --- | --- |
| `grid`, `cell` | 行・列の配置、名前付き領域、範囲指定と入れ子 |
| `markdown` | 独立して置換できる文章や表 |
| `tabs`, `tab` | タブと各タブの内容 |
| `progress` | TODO やジョブの実状態を読み取る表示 |
| `plot`, `slider` | 式・範囲による数理グラフとパラメータ |
| `mechanism`, `compartment`, `node`, `edge` | 作用機序の構造、区画、要素、関係 |
| `sticky`, `focus` | 読んでいる段落に応じた図の固定と強調 |

### グリッドと文章・図の配置

`columns` は空白区切りの幅（`fr`、`px`、`auto`）、`areas` は `/` 区切りの各行、`gap` は間隔を表す。各 `cell` は `area` または `row`・`column`・`row-span`・`column-span` で配置し、`align`（start / center / end / stretch）と `padding` を指定できる。数値付き寸法は `px` を使う。矛盾する範囲や領域名は診断する。指定のない項目はソース順に配置する。グリッドはセル内に入れ子にできる。次は両方式を別々のグリッドで示す。

```markdown
# 架空の作用機序

<fuzukue:grid xmlns:fuzukue="urn:fuzukue:doc:v1" id="overview"
  columns="2fr 1fr" areas="intro figure / details figure" gap="12px">
  <fuzukue:cell id="intro-cell" area="intro" padding="8px" align="start">
    <fuzukue:markdown id="intro">
薬 A &amp; 受容体 R の例。濃度が 1 &lt; 2 の場合を考える。

| 対象 | 注記 |
| --- | --- |
| R | 架空の受容体 🧪 |
    </fuzukue:markdown>
  </fuzukue:cell>
  <fuzukue:cell id="details-cell" area="details">
    <fuzukue:grid id="details-grid" columns="1fr 1fr" gap="8px">
      <fuzukue:cell id="note-cell" row="1" column="1" column-span="2">
        <fuzukue:focus id="binding-text" figure="mechanism-a" highlight="binding">
          <fuzukue:markdown id="binding-paragraph">
薬 A と受容体 R の結合は、確認前の仮説として扱う。
          </fuzukue:markdown>
        </fuzukue:focus>
      </fuzukue:cell>
    </fuzukue:grid>
  </fuzukue:cell>
  <fuzukue:cell id="figure-cell" area="figure">
    <fuzukue:sticky id="sticky-mechanism" target="mechanism-a"
      within="overview">
      <fuzukue:mechanism id="mechanism-a" title="架空の機序">
        <fuzukue:compartment id="membrane" label="膜"/>
        <fuzukue:node id="drug-a" kind="drug" label="薬 A"/>
        <fuzukue:node id="receptor-r" kind="receptor" label="受容体 R"
          compartment="membrane" x="180" y="80"/>
        <fuzukue:edge id="binding" from="drug-a" to="receptor-r"
          kind="bind" evidence="unverified"
          source-key="example-paper" source-file="paper.pdf" source-page="3"/>
      </fuzukue:mechanism>
    </fuzukue:sticky>
  </fuzukue:cell>
</fuzukue:grid>

```

行と列は 1 始まり。名前付き領域は長方形とし、同名のセルは置かない。固定図は `within` の範囲内で文書側のスクロールに追従し、範囲の終わりでは通常の流れに戻る。図に重なって本文を隠さない。複数の `focus` が可視なら画面上端に最も近いものを選び、範囲外では強調を解除する。図は元の位置にも内容を持ち、同じ ID のコピーは作らない。

狭い画面ではセルを**ソース順**に一列に並べ、幅・領域・スパンは表示上のみ解除する。読み上げやキーボード移動もソース順であり、視覚配置を変えても順序は変わらない。固定図は本文を圧迫する幅では通常の図として流し、再び十分な幅になれば固定に戻る。自由な絶対配置やブロック間の接続線は将来案とし、初期構文には入れない。図内部の座標は図の編集情報であり、文書全体の自由配置ではない。

### タブ、実状態、数理グラフ

```markdown
<fuzukue:tabs xmlns:fuzukue="urn:fuzukue:doc:v1" id="views">
  <fuzukue:tab id="tab-notes" title="メモ">
    <fuzukue:markdown id="notes">記録を読む。</fuzukue:markdown>
  </fuzukue:tab>
  <fuzukue:tab id="tab-status" title="進捗">
    <fuzukue:progress id="review-progress" source="todo:reading"/>
  </fuzukue:tab>
</fuzukue:tabs>

<fuzukue:plot xmlns:fuzukue="urn:fuzukue:doc:v1" id="curve"
  expression="a * x" x-min="0" x-max="10">
  <fuzukue:slider id="slope" name="a" min="0" max="2" step="0.1" value="1"/>
</fuzukue:plot>
```

`source="todo:reading"` は提案上の状態参照であり、実際の TODO / job 識別子への対応は未決定。値を文書に手入力せず、読み取った完了数と総数、取得時刻を表示する。取得不能・対象なしは不明または対象なしと表示し、0% と偽装しない。プロットの式は選定する既存の数式ライブラリの式言語に限定し、通常のプログラムとして実行しない。スライダーの値は表示中の一時状態、`value` は初期値とする。

### 作用機序と根拠

`kind` は辺が `activate` / `inhibit` / `bind` / `convert`、ノードが `drug` / `receptor` / `protein` / `process` など。区画は膜や核などを表し、ノードの `compartment` で参照する。自動配置を初期値とし、手動移動したノードだけ `x`・`y` を保存する。再配置でも手動位置を保持する。

辺ごとに資料キー、ファイル、ページまたは行範囲を持てる。資料庫の `read_reference` と同じキー・ファイル・ページ／行の考え方を使い、カードは既存の `deck#id` を参照する。上の `source-*` は文書用の提案で、既存 API のフィールド名ではない。出典を開けない場合は参照を残して理由を表示する。`evidence` は `supported`、`unverified`、`unsupported` の案で、未検証・根拠なしは破線とラベルで区別する。AI が生成した辺は人が確認するまで `unverified` とし、AI の自己判定だけで `supported` にしない。色だけに依存しない。

### 部分置換と Git

AI やエディタは ID と編集前の対象内容を指定して要素全体を置換する。現行内容が編集前と異なる、ID が欠落・重複する、参照が壊れる場合は自動上書きを止め、差分を示して選択を求める。文章だけなら `intro`、図だけなら `mechanism-a` を置換し、外側の `cell` の配置は残す。置換に既存の子 ID を含む場合は対応する ID を保持し、削除する参照先は明示する。

1 要素を複数行で保存し、属性の順序と書式を安定させる。レイアウト変更は通常 `grid` / `cell` の属性、内容変更は子要素の行に現れる。Git は行単位で差分・マージするため、別セルは自動マージしやすいが、同一行や同じ図への同時編集では競合する。自動マージ成功後も ID の重複、領域の重なり、参照切れを検査し、意味上の競合を表示する。専用マージ方式の実装は前提としない。

## 画面案

左右は入れ替え可能。資料と文書はそれぞれスクロールする。

```text
┌ 資料: example-paper p.3 ────┬ 文書: 架空の作用機序 ──────────────┐
│ 論文のページ / 行             │ [編集] [プレビュー]                 │
│                              │ ┌ 説明 ──────────┬ 固定図 ───────┐ │
│ 根拠箇所を表示・強調          │ │ 薬 A と R の話  │ A -- R         │ │
│                              │ ├ 詳細 ──────────┤ [未検証]       │ │
│                              │ │ 続きの文章      │ [図を編集]     │ │
│                              │ └────────────────┴────────────────┘ │
└──────────────────────────────┴────────────────────────────────────┘
```

文書を読むと右側の図が範囲内で固定され、段落の `focus` に応じて該当する辺を強調する。辺の選択で出典と検証状態を表示し、出典を開くと資料側が該当ページまたは行に移動する。表示中の資料を失わずに戻れるようにする。強調箇所が取得できなければページまたは行まで開き、その旨を示す。

```text
┌ 図を編集: mechanism-a ────────────┬ 選択: binding ───────────────┐
│ [自動配置] [位置を戻す]            │ 種類: bind                   │
│    薬 A  - - -  受容体 R          │ 状態: 未検証                 │
│                 [膜]               │ 資料: example-paper p.3 [開く]│
│ ノードをドラッグして位置を調整     │ [保存] [キャンセル]           │
└────────────────────────────────────┴──────────────────────────────┘
```

保存時は図の ID と辺の ID を維持し、変更箇所だけ文書に反映する。自動配置と手動位置の再計算方法、未保存変更中に外部編集が入った場合は部分置換の競合として扱う。

## 描画先の選択

**推奨は最初に fuzukue-client の GPUI 上で小さく試すこと。** 既存の資料画面との連携やネイティブ編集を確かめやすい。複雑なグリッド、固定表示、図の編集に必要な工数は未検証なので、既存ライブラリを評価し、必要な機能が不足する場合は HTML / web の表示・編集を比較する。Web は CSS Grid、sticky、SVG などを利用しやすい一方、資料画面との接続や組み込み方式は別途検証が必要。特定ライブラリや WebView の採用は決めない。

コードで確認した範囲: [会話用 XML](../xml-components.md) は Markdown 内の `fuzukue:card` などを使い、解釈不能時に元テキストを表示する。`crates/fuzukue-view/src/xml_components.rs` は UI ツリーを持ち、`crates/fuzukue/src/chat_components.rs` は GPUI の Markdown 拡張で描画する。[資料庫](../library.md) は資料キー・ファイル・ページ／行と `deck#id` を扱う。`vendor/sudare/README.fuzukue.md` ではデスクトップが `sudare-math` に依存すると説明する。数式表示の参考にはなるが、対話的プロットへの対応は確認していない。[v2 の体験案](target-experience.md) はクライアントの形を未決定とし、kyogo についても具体的な配置を未決定としている。kyogo に本機能があるとは仮定しない。既存資料中の旧名称は歴史的記述であり、本案ではサーバーを fuzukue-server、クライアントを fuzukue-client と呼ぶ。

## 最初の試作と受け入れ条件

架空の作用機序図と固定表示を中心に、2 列のグリッドに文章と図を置く。名前付き領域、間隔、狭い画面でのソース順の縦並びを含める。汎用の多段スパン・入れ子、タブ、進捗、数理グラフ、自由配置は後続とする。試作では既存ライブラリの機能を優先して使う。

- 文書を保存・再読込して、ID、2 列配置、図のノード・辺・根拠・手動位置が残る。
- 文書をスクロールすると固定図の辺が段落に連動し、範囲外では解除される。狭い幅では文章と図がソース順で読める。
- 辺を選んで架空の資料の指定ページを開ける。資料が見つからない場合も参照と理由が見える。
- 未検証の辺を根拠付きの辺と見分けられ、図の手動移動後に保存できる。
- 文章または図だけを ID で置換して外側の配置を維持し、同時変更・重複 ID・参照切れを見逃さない。
- 未知の要素や不正入力でも原文を失わず、周囲の文章を読める。

## 確認したいこと

1. 初期画面では資料と文書のどちらを左に置きたいか。入れ替えは可能とする。
2. 最初に参照する資料は PDF のページ指定で足りるか。テキストの行指定も試作に必要か。
3. グリッドの試作は文章と固定図の 2 列で十分か。最初から複数段や入れ子も必要か。
