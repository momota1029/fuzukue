# 文献を同じ手順で集める

たとえば毎週、講義用の資料を集めるとします。円弧に関する主張を探し、根拠をたどり、その主張を使った解法と原稿も一緒に読みたい。Literature の `workflow` では、この順序を名前付きの手順として保存できます。次回は同じ手順を更新後の索引に適用し、前回との差分を確認できます。

|残すもの|場所|用途|
|---|---|---|
|集め方|`Library/workflows/geometry.toml`|対象、順序、分岐、上限を後から編集する|
|選別結果|`Library/workflow-decisions/geometry/`|同じ工程で候補と対象の版が一致する場合に、保存済みの判断を再利用する|
|集めた結果|`Library/collections/geometry/<確認値>.md`|そのときの候補を読み返す。再実行しても以前の版は残る|
|作業状況|依頼した会話の TODO|担当や中断、完了の証跡を管理する|

## 会話で依頼する

> 図形の復習用に `geometry` という手順を作って。A で「円弧」を含む主張を集め、B でその根拠、C でその主張を使う Method を探して。C の解法を使う原稿も含め、最後に重複を除いて一覧にして。まず件数を見たい。

> B はそのままで、C に関係する原稿だけ人が選ぶ工程を足して。別の文献庫も検索するなら、同じ ID でもどちらの文献庫か分かるようにして。

> 前回保存した版と比べて、追加・除外・変更と、まだ判断が必要な箇所を教えて。確認後にひとまとめにして手元に保存して。

「集め方を固定」と「モデルを固定」は別の指定です。手順のうち、候補の吟味が必要なところだけに `review` を置けます。機械的な抽出や集合の比較にモデルの呼び出しはありません。

## 文献タブから始める

1. 「ファイル」からローカル環境の `Library.fuzukue-literature.json` を開き、文献タブの「収集手順」を選びます。
2. 「読書リスト」「根拠をたどる」「再査読」のひな形から選び、`geometry` のような名前で「作成」を押します。名前は英字で始め、英数字、ハイフン、下線を使います。既存の手順を使う場合は一覧から選びます。
3. 「手順を編集」で対象や順序を変更したら、ファイルを保存します。ほかの文献庫を含める場合は追加欄に `other=Second` を入力します。複数の指定はカンマで区切ります。
4. 「プレビュー」で件数と候補を確認します。選別が必要なら、次節以降の手順で判断を反映してから再度プレビューします。
5. 「確認して保存」で一覧を Markdown として残します。後から「履歴」で読み直せます。

主文献庫の候補は「根拠をたどる」から参照先や利用先を開けます。再点検する項目を TODO に追加するときは、選んだ項目と追加先の会話を確認してまとめて確定します。「履歴」の「この版と比較」で、前回からの増減や変更を表示できます。選別待ちの工程では、残す項目を選ぶか、すべて見送ってから再開します。

## 手順ファイルの例

下の例では、同じ親ディレクトリに文献庫 `Library`、方法の資料 `Method`、原稿 `Writing` があるとします。既に[文献索引](literature-index.md)に必要な資料が入っていれば、再生成は不要です。元の資料を編集した場合は索引を更新します。その際は既存の名前空間や参照先も引き継ぎます。

```sh
fuzukue-server research-harness literature --root Library export \
  --method method=Method --writing writing=Writing
fuzukue-server research-harness literature --root Library workflow init geometry --template trace
```

`init` は既存ファイルを上書きしません。ひな形は `reading`、`trace`、`review` の3種類です。`Library/workflows/geometry.toml` を次のように編集します。

```toml
version = 1
limit = 50
max_reviews = 3

[[steps]]
id = "A"
op = "select"
kind = "claim"
query = "円弧"

[[steps]]
id = "B"
op = "follow"
from = "A"
direction = "outgoing"
kind = "record"

[[steps]]
id = "C"
op = "follow"
from = "A"
direction = "incoming"
kind = "method"

[[steps]]
id = "drafts"
op = "follow"
from = "C"
direction = "incoming"
kind = "writing"
when = "C"

[[steps]]
id = "reading"
op = "union"
inputs = ["A", "B", "C", "drafts"]
```

最後の工程が保存対象です。各工程には一意の ID を付け、前に定義した結果だけを使います。B と C は同じ A から分岐し、最後に合流します。`when` は指定した結果がある場合、`unless` は空の場合だけ、その工程を実行します。手順は最大32工程、ファイルは64 KiBまでです。

|操作|動作|
|---|---|
|`select`|索引上の候補を種類、語句、査読状態などで選ぶ。`query` は ID・題名・索引の検索欄を対象とし、空白で区切った語を全て含むものを抽出。対象を限定する例は `scope = "main"` と `ids = ["lit:arc"]`|
|`follow`|明示された参照を1段たどる。`outgoing` は根拠、`incoming` はその利用先。`status = "current"` を加えると指紋一致の参照に絞る|
|`filter`|`from` の結果を絞り込む|
|`union`、`intersect`、`difference`|入力をまとめる、共通項を取る、先頭から後続の項目を除く|
|`review`|候補を提示し、採否が決まるまで依存する工程を保留する|

索引の内容が出発点です。たとえば、Method カードの `evidence` に `lit:arc`、原稿の `evidence` に `method:measure` があれば、主張から解法、原稿へ逆にたどれます。C が0件なら、まず資料の登録と参照の向きを確認します。題名が似ているだけの資料を自動で根拠に加えることはありません。

## 横断して比較する

別の文献庫 `Second` の索引も用意して、同じ親ディレクトリから次のように実行します。追加できる文献庫は3つまでです。主文献庫だけなら `--also` を省きます。

```sh
fuzukue-server research-harness literature --root Library workflow list
fuzukue-server research-harness literature --root Library workflow plan geometry --also other=Second
```

`main/lit:arc` と `other/lit:arc` は別の項目です。文献庫をまたいで抽出・合流するときも出所は残ります。リンクは各索引に登録された範囲でたどります。索引や題名の一致だけで別の文献庫に飛び移ることはありません。

`plan` は保存せずに工程別の件数と候補を返します。`via` は各候補にたどり着いた経路の一例です。同じ候補に複数の枝から到達しても一覧には一度だけ載ります。未解決の参照は `unresolved` に集計されます。

速度や消費が気になる場合は `plan` や `save` に `--stats` を付けます。処理時間、索引数、索引中の項目数、Markdown のバイト数、コマンド自身によるモデル呼び出し数が分かります。会話や作業役の消費量は別に計測します。

最終候補と各選別工程に渡せる件数の上限 `limit` は1〜200件、既定で50件です。`over_limit` が真なら条件を絞るか上限を見直します。表示された先頭だけがそのまま保存されることはありません。参照をたどる `follow` の前には、入力を1,024件以下に絞ります。

実行時だけ条件を変える場合は検索欄に語句を入力します。コマンドでは `--query "円弧"` を plan、decide、save に同じように付けます。複数語はすべてに一致する候補に絞ります。各 select に適用し、そこからたどる参考資料には語句の一致を求めません。

## 候補を選んで再開する

画面の「AI への選別相談」を開くと、待機中の全工程について、条件・候補のキー・題名をまとめた送信内容を確認できます。送信を確定すると、Fuzukue の新しい会話で提案を受け取れます。送信内容に本文や元の検索式は含めません。題名や条件自体に個人情報が含まれる場合は送信を控えてください。返答を読んで手元で候補を選びます。提案を自動で査読結果に反映することはありません。

原稿だけを選びたい場合は `reading` の直前に次の工程を入れ、最後の `inputs` の `"drafts"` を `"choose"` に替えます。

```toml
[[steps]]
id = "choose"
op = "review"
from = "drafts"
task = "講義で紹介する解法の説明を含む原稿だけを残す"
model = "auto"
when = "drafts"
```

`plan` の `pending` で対象、候補キー、照合値 `basis` を確認します。以下の変数には各段階で確認した値を使います。例の `main/writing:lesson` も実際の候補に合わせます。

```sh
fuzukue-server research-harness literature --root Library workflow decide geometry choose \
  --also other=Second --basis "$BASIS" --keep main/writing:lesson
fuzukue-server research-harness literature --root Library workflow plan geometry --also other=Second
```

複数のキーはカンマで区切り、全て見送る場合は `--keep` とキーの代わりに `--none` を指定します。選択はこの手順用に記録され、文献の正式な査読結果は変わりません。手順や対象が変わったときは古い照合値を使わず、候補を見直します。`max_reviews` は手順に置ける選別工程の上限で、0〜8件、既定で3件です。料金やトークン数を指定する設定ではありません。

## まとめて保存する

保留と件数超過を解消したら、最終候補の内容と保存先を確認します。最後の `plan` で得た `confirmation` を用いて一度だけ保存します。同じ結果の再保存ではファイルが増えません。

```sh
fuzukue-server research-harness literature --root Library workflow save geometry \
  --also other=Second --confirm "$CONFIRMATION"
fuzukue-server research-harness literature --root Library workflow history geometry
```

次回は `history` で比較元の `confirmation` を選び、選別を終えてから `plan geometry --also other=Second --since "$PREVIOUS"` で追加・除外・変更・不変件数を確認します。比較対象は一覧に載る題名や経路、査読状態などです。原文の変更内容は資料側で確認します。保存時にも同じ `--since` と文献庫の指定を付け、確認値には今回のものを使います。

## Fuzukue で分担する場合

会話の応対役が[スレッドの TODO](thread-todo.md) と作業役を管理します。`workflow` コマンド自体は外部検索、モデルの起動、TODO の作成を行いません。

- 応対役は既存の担当と待ち状態を確認します。収集全体を親の TODO にした場合は、枝ごとの選別で親を完了にしません。編集と保存の担当は一人にします。
- それぞれ独立して完了できる TODO は、`dispatch.thread_queue_free` の範囲で `delegate_batch` にまとめられます。各依頼に完了まで受け持つ `closes` が必要です。親の一部分だけを頼むときは `delegate` の `refs` を使います。
- 作業役には判断に必要な範囲だけ渡します。手順のモデル名は担当選びの希望です。固定した役割の設定を守り、自動の場合は工程ごとに内容と利用枠を見直します。
- 方針変更は会話から伝えられます。特定の TODO を止めるには `/stop #31` のように対象の番号を単独で送ります。応対役は停止や変更が届いたかを確認し、再開時には現在の手順で計画し直します。
- 応対役は各枝の結果と保留理由をまとめて示します。許可された最終結果だけを保存し、履歴と照合した後に保存先を親の TODO に記録します。作業ごとの実行権限や承認は引き続き適用されます。

## 阻害剤の候補を文献庫から探す

`inhibitor-find` は文献庫内の原資料カード、実験記録、主張カード、検索台帳の個別ヒットから読み始める候補を集めます。文献庫を明示して実行します。

```sh
fuzukue-server research-harness literature --root Library inhibitor-find \
  --drug "$DRUG" --alias "$ALIAS" --target "$TARGET" --gene "$GENE" \
  --background PMID:123 --citation DOI:10.0000/example --limit 20
```

単体版では `fuzukue-cards --root Library literature inhibitor-find` に同じ引数を続けます。化合物名と標的は必須で、別名と遺伝子は繰り返し指定できます。大文字・小文字、空白やハイフンの表記差を吸収し、英数字の語境界を見ます。日本語の分化用語は本文中から探します。 `pool/items.yaml` にある化合物名・別名と、明示された項目への参照も使います。

上の書誌IDは架空の例です。対象の Tocris 製品ページの製品番号・URL・掲載箇所を確認し、その製品の Background References は `--background ID`、Citations は `--citation ID` で指定します。どちらも任意で、1回に1件、合計128回まで繰り返せます。重複指定は掲載欄ごとにまとめます。製品ページの取得や掲載の自動判定は行いません。

- `PMID:123` は先頭が0でない1〜20桁の半角数字です。`DOI:10.0000/example` は `10.` と4〜9桁の数字、`/`、半角英数字を含む接尾辞（記号は `-._;()/:`）で、DOI 本体は512バイトまでです。接頭辞と DOI の大文字・小文字を区別しません。記号を含む値はシェルで引用します。
- 照合対象は各項目の `pmid`・`pubmed`・`doi`、台帳の個別ヒットIDです。項目に識別子がなければ出典が一つに定まる場合だけその書誌を使います。文献庫側では DOI 本体や `https://doi.org/` 付きの値も扱います。正規化後の完全一致だけを使い、題名・本文の言及や検索式から掲載を推定しません。

|経路|候補の条件|
|---|---|
|同一化合物と筋分化|化合物、筋、分化の手がかりが同じ項目にある|
|同一化合物の他の実験系|化合物の手がかりがあり、筋分化を示す語の組み合わせが見つからなかった。実験系が未確認の候補も含む|
|同じ分子標的と分化|指定した標的と分化の手がかりが同じ項目にある|
|標的と分化関連遺伝子|指定した標的と、指定した遺伝子の手がかりが同じ項目にある|

JSON の `routes` はこの順で、経路ごとの `total`、`returned`、`truncated`、`candidates` と、0件の場合の `next_search_hint` を返します。上限は各経路1〜200件、既定20件です。同じ紙面にある実験も記録IDが異なれば残します。候補には一致語 `matched`、種別とID、利用できる範囲で文献情報 `citation`、図表や節の位置 `locations` が付きます。主張の参照先は `record_ids` と `source_ids` からたどれます。

掲載IDを指定すると、各経路で `tocris_matches` に一致IDと掲載欄（`background`・`citations`）を表示し、上限を適用する前に一致候補を優先します。次に未掲載・掲載不明の候補を残し、台帳の除外・判定競合・判定不明は掲載にかかわらず最後に置きます。指定がないときの並びは従来どおりです。

- `bibliographic_leads` は4経路の条件を満たさない書誌一致だけを別枠に収めます。薬剤名が題名にない論文や台帳に識別子だけある場合も対象で、同じ `--limit` を独立に適用します。
- `tocris_references` は指定IDごとに掲載欄、上限適用前の経路内（`keyword_candidates`）と経路外（`bibliographic_only`）の項目数を示します。複数経路に出る同じ項目は1件です。これらのうち除外（`excluded`）、競合（`conflicting`）、判定不明（`unknown`）、上限のためどこにも表示されなかった件数（`capped`）を併記します。除外と上限は重なり得ます。`tocris_missing` は経路内外を通じて一致がないIDだけです。
- `leads` は各項目自身の題名・要旨・本文・測定記録・図表位置などに発現（`expression`）、発現変動遺伝子（`deg`）、補足資料（`supplement`）を探す手がかりがあるとき、その項目名を示します。出典の別実験や検索式からは引き継ぎません。語の出現だけで測定の有無や結果を判断できません。

台帳の候補は個々のタイトルなどを検索し、検索式の語を引き継ぎません。同一台帳内の同じヒットIDは一度だけ数え、異なる台帳の採否はそれぞれの `search_id` と `screening` で示します。全行は確認用の候補です。コマンドはオフラインで動き、台帳、根拠、査読結果を更新しません。化合物名や標的の一致だけでは使用、処置、供給元、効果は確認できません。

主論文は薬剤を実際に使用し、問い01を同じ比較で追える原著1報です。当該製品の掲載論文を優先し、適切なものがなければ理由を記して別の原著を選びます。メーカーの説明・実使用・間接根拠を分け、本文、図注、Methods、補足図表を読み、細胞・薬剤・用量・時点・比較群・試料をそろえます。別実験で不足を補いません。

各パネルの目的、比較、読み方、実測、解釈を口頭で説明できる形にします。数値・単位・色・記号・軸・正規化・統計を出典箇所と結び、同じ比較の DEG 表があれば表と行、群の向き、変化量・判定基準を示します。問い01では、先行実験の対象・投与物・時点と影響（PMID・図番号）、今回との共通点と違い、薬剤の経路上の作用点と、増殖期処理で何を介してどの mRNA の増減を予想したかを自分の言葉で述べます。実測と予測を分け、確認して記述がない場合は「記載なし」、確認できない場合は「未確認」とします。許諾範囲内で段落群ごとに原文と限定を保った訳を対応させ、訳注・解説を分けます。

第0講〜第7講は出力段階です。`01_製品情報` に製品情報を置き、第2講 Background と第3講 Citations も生成します。`07_報告書の論点整理` では、提示された報告書の問い01だけを扱います。未提示の問い02・03は補いません。`inhibitor init NAME`、`inhibitor plan NAME`、`inhibitor save NAME --confirm SHA256` の入力と保存形式は [阻害剤の調査記録](inhibitor-case.md) を参照してください。
