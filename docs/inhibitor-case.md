# 阻害剤 1 製品の比較と報告書 01

## 一つの比較を読むための入力

最初に [主論文と図を読む合成例 lecture.json](../tests/fixtures/inhibitor-case/inhibitors/lecture.json) を開いてください。下の手順で `demo` を `lecture` に置き換えると、主論文の選定から口頭説明、報告書まで確認できます。製品ページのパス、掲載箇所、文献番号、数値はすべて説明用の架空の値です。外部照会は行いません。空の `init` から始める場合も、この例の `sources[2]` と `report` が記入見本です。

1. 製品の表示名は `product.label` に残します。品番やウェル名を含むときは薬剤名を `product.compound` に別記します。省略時はラベル全体を使います。`current.drug`、実験の `conditions.drug`、比較の `drug` を同じ表記にそろえます。標的名だけの一致や部分一致は採用しません。
2. 一次論文は `kind: primary`。製品ページで実際に掲載を確かめたら、その論文の `tocris` に `product`（薬剤名）、`page`（Tocris 製品ページの HTTPS URL）、`locator`（欄内の項目番号など）、`verified: true` を記録します。`role` は Background References なら `background`、Citations なら `citation`。掲載確認と論文中の使用確認は別です。
3. 一つの比較につき一つの `experiments[]` を作り、`comparison` に `drug`、`treated`（処置群名）、`control`（対照群名）、`minute`（誘導開始基準の採取時刻）を指定します。対照は `conditions.control`、時刻は `sampling_minutes` の中の一点と一致させ、`addition_minute` も記入します。`use_evidence` はこの薬剤を実際に使った Methods と結果を確認した直接根拠の ID です。各根拠に `experiment` と同じ `comparison` を記録します。図を使わない測定は `location.methods` と `location.results` を記録します。
4. 図では `location.figure` と `location.panel` に加えて `evidence[].panel` に読解を記録します。`search` に探した範囲・手順を書き、各項目は `{"status":"observed","value":{"text":"自分の言葉での説明","locator":"図イ A 説明 第2文"}}` とします。確認して記載なしは `unreported`、未確認は `not_checked`（省略時）、該当なしは `not_applicable`。この三つでは値を入れません。少なくとも `legend`、`groups`、`observation` が確認できるまで、その図は報告の根拠に使いません。
5. 遺伝子ごとの mRNA 予想には転写・mRNA の根拠と `report.mrna` に同じ `gene` を記録します。DEG の行で遺伝子を特定できる mRNA 根拠は行の `gene` で照合できます。任意の差次的発現（DEG）は直接測定した mRNA の根拠に `deg_search` と `deg` を置きます。`observed` の `value` は行の配列で、各行に `gene`、同一の `comparison`、`metric`（`log2_fold_change` または `fold_change`）、数値の `effect`、`direction`（`increase` または `decrease`）、`statistics`、`locator`（表・行・列など）が必要です。対照を基準にした処置群の値です。DEG がなくても mRNA 量の直接測定は記録できます。

### 選定と予想の読み分け

`plan` の `selection.primary` は採用した資料 ID・実験 ID・比較・薬剤使用の根拠 ID・掲載箇所です。選べなければ `null` になります。`selection.reason` と `selection.candidates` に採用・保留の理由が残ります。05 には候補ごとの比較と主論文の講義への案内、02〜04 には「主論文の講義」と「参考資料」の見出しがあります。06 で各接続を、07 で添加時期、測定、今回に当てはめられる範囲を確認できます。

選定の順序は、同じ薬剤を使った確認済みの一次研究に限って、Tocris 掲載確認、条件の一致度、同じ比較の DEG の有無、直接測定の種類数、各項目を確認できた図の数です。同順位なら入力順です。掲載の優先対象は `https://www.tocris.com/products/…` または `https://tocris.com/products/…` で、掲載欄と薬剤名が対応する場合です。掲載が不明でも候補に残ります。掲載・処置・測定は入力者が原資料で確かめた記録を使います。自由記述の内容や数値を原資料と自動照合する機能はありません。

同じ薬剤を使っていても、たとえば誘導前の添加時刻が違えば、主論文の実測を読めても今回の予想は保留です。`readiness` は、製品表示の確認、比較条件の一致、各段階の直接測定と適用評価、予想の記入を別途チェックします。根拠 ID が一つでも主比較から外れればその接続は保留になります。別論文の補足表、同一論文の別群・別時点、タンパク質量だけで転写や mRNA の穴は埋められません。

旧 v1 の比較指定がない実験は、同じ薬剤の使用を条件と直接測定の Methods・結果から確かめられ、対照・採取時点が一意で候補が競合しない場合に限って読み込みます。旧例の互換のため、条件が全面一致し、採取内容を記録して数値時刻を `not_applicable` とした場合は、対照も双方 `not_applicable` の記録を許容します。個別照合できない点は `legacy_comparison` として表示します。新しい記録では必ず群と採取時刻を指定してください。

### 図の項目

| 確かめること | `panel` 内のフィールド |
| --- | --- |
| 問い、目的、群 | `question`、`purpose`、`groups` |
| 軸、値、単位、記号、色、尺度 | `x_axis`、`y_axis`、`values`、`units`、`symbols`、`color_key`、`scale_reference` |
| 正規化、標本数、統計、判定基準 | `normalization`、`sample_size`、`statistics`、`cutoffs` |
| 本文、図説明、補足資料 | `methods`、`results`、`legend`、`supplement_figure`、`supplement_table`、`supplement_row` |
| 観察、著者の解釈、限界、口頭説明 | `observation`、`interpretation`、`limitations`、`oral` |

観察と解釈は自分の言葉で別々に書きます。引用・訳は下記の `blocks` に限ります。`oral` は講義メモと同じ収録制限を受けます。未確認の根拠の図解・DEG・講義メモは出力されません。

## 比較を保留する例

[合成例の全入力 JSON](../tests/fixtures/inhibitor-case/inhibitors/demo.json) に、増殖中に薬剤を添加した今回の実験と、同じ細胞モデルで培地だけを切り替えた架空の一次研究を収録しています。試料・ラン ID、文献、製品はすべて架空です。例ではキナーゼ活性とタンパク質を測定した箇所を追えます。今回の曝露と mRNA の方向は保留になります。

## 合成例から始める

macOS または Linux で、リポジトリのルートから例を空のローカルディレクトリにコピーします。シンボリックリンクを含まない絶対パスを使います。

```sh
mkdir -p ./inhibitor-pilot/inhibitors
cp tests/fixtures/inhibitor-case/inhibitors/demo.json ./inhibitor-pilot/inhibitors/demo.json
fuzukue-cards --root ./inhibitor-pilot literature inhibitor plan demo
```

計画の `sha256`、`readiness`、`missing_evidence`、`files` を確認し、計画に表示された 64 桁の値を使って保存します。

```sh
fuzukue-cards --root ./inhibitor-pilot literature inhibitor save demo --confirm SHA256
```

同梱 CLI では `fuzukue-server research-harness literature --root ./inhibitor-pilot inhibitor plan demo` と `fuzukue-server research-harness literature --root ./inhibitor-pilot inhibitor save demo --confirm SHA256` を使います。

出力先の `collections/demo/SHA256/` に 8 個の番号付きディレクトリと `demo.study.md` ができます。要約を読むには `07_報告書の論点整理/README.md`、条件を照合するには `05_実験条件の比較/README.md` を開きます。教材は Files から開くと、第 0〜7 講と出典別の根拠の節を読めます。講義中の資料 ID・根拠 ID は対応する節の見出しと照合できます。

新規入力には `fuzukue-cards --root DIR literature inhibitor init NAME` を使い、`DIR/inhibitors/NAME.json` を編集します。既存の文献ライブラリも同じ指定で使えます。`harness.toml` は任意です。 `NAME` は先頭が英数字の ASCII 識別子で、英数字・ハイフン・下線を 80 文字まで使えます。

## 入力 v1

入力は UTF-8 の JSON です。フィールド名・参照 ID は大文字と小文字を区別します。上の合成例をコピーして、グループごとに内容を置き換えられます。省略可能な配列は空配列、任意の文字列は省略または `null` を使えます。未知のフィールド、重複 ID、参照先の欠落は検証エラーになります。

| グループ | フィールド |
| --- | --- |
| ケース | `version` は `1`。 `title` は必須。 `sample_id` と `run_id` は任意のローカル識別子。 `product` と `current` は必須。 `sources`、`report`、`glossary` は任意 |
| 製品 `product` | `label`、`manufacturer`、`target` が未確認なら空文字列。 `claims` の各要素に自分の言葉で `statement`、製造元資料の `label_evidence`、関係する研究の `related_evidence` を記録 |
| 調査資料 `sources[]` | `id`、`role`、`kind`、`title`、`provenance`、`rights` が必須。 `authors`、`year`、`pmid`、`doi`、`url`、`rights_note`、`experiments`、`evidence` は任意 |
| 実験 `experiments[]` | 資料内で一意の `id`、`title`、`fit`、任意の `conditions`。 `fit` が `matched`、`partial`、`mismatched` のとき `fit_reason` が必須。未評価なら `not_checked` |
| 根拠 `evidence[]` | ケース全体で一意の `id`、`location`、`measure`、`strength`、`verified` が必須。 `experiment` は同じ資料の実験 ID。確認済みなら自分の言葉で `summary` を記録。 `lecture_notes` と `blocks` は任意 |
| 根拠箇所 `location` | `figure`、`panel`、`methods`、`results`、`other`。最低 1 箇所が必須で、`panel` には `figure` が必要。報告の根拠には図番号または Methods の特定箇所を含める |
| 用語 `glossary[]` | `term`、`definition`、任意の `aliases`。見出し語と異表記はケース内で重複不可 |

`role` は `product`（製品情報）、`background`、`citation`、`basic` のいずれかです。`kind` は `manufacturer`、`primary`、`secondary` のいずれかです。製造元資料は `product` に置きます。製造元の表示は対応するラベルの根拠 ID で参照し、Background、Citations、関連基礎研究の根拠 ID を `related_evidence` に個別に入れます。PMID は数字の文字列、DOI は URL を省いた値を記録します。URL は認証情報のない HTTP(S) のものを使います。URL の取得や照会は行いません。

`measure` は `label`、`target_activity`、`pathway`、`protein`、`transcription`、`mrna`、`differentiation` のいずれかです。 `strength` は資料内での直接の観察なら `direct`、間接の根拠なら `indirect` です。タンパク質と転写・mRNA は別の根拠として記録します。同じ論文の別条件や別パネルは `experiments` と `evidence` に必要な数だけ追加できます。

### 条件と時系列

各条件は `{"status":"observed","value":"増殖中"}` の形式です。確認して記録した内容は `observed`、該当箇所を確認して記載がなければ `unreported`、まだ未確認なら `not_checked`、適用されない項目は `not_applicable` を使い、後ろの 3 状態では `value` を省きます。省略された項目は `not_checked` になります。

| 観点 | フィールド |
| --- | --- |
| モデル | `species`、`tissue`、`cell`、`cell_model`（株名、または初代細胞であること） |
| 薬剤 | `drug`、`supplier`、`solvent`、`stock`、`final_concentration` |
| 培養 | `medium`、`serum`、`density`、`control` |
| 添加・刺激 | `addition_stage`、`addition_timing`（「増殖中に添加し、その後に分化を誘導」など）、`addition_minute`、`duration_minutes`、`stimulus`、`stimulus_minute` |
| 曝露と採取 | `wash_removal`、`removal_minute`、`replating`、`replating_minute`、`sampling`、`sampling_minutes`、`continued_exposure` |

時刻は分化誘導開始を 0 とした整数分を使い、採取時刻は昇順で重複のない配列にします。曝露時間 `duration_minutes` は長さを表す非負の整数です。定性的な添加記録は時刻が未確認でも表示されます。刺激と添加の両方に時刻がある場合は刺激に対する添加の前後を計算します。曝露終了、洗浄、除去、播き直し、継続曝露、ストック濃度、最終濃度は個別に入力します。比較は表記に基づくので、同値として照合したい場合は根拠を確認し、単位と表記をそろえます。

### 原文・訳・注

`rights` は `permitted`、`restricted`、`unverified` のいずれかです。原文と訳の収録には確認済みの根拠、`permitted`、および権利根拠を示す `rights_note` が必要です。確認済みの資料の `summary` には自分の言葉で抽出した事実を書きます。引用や訳文を入れるのは `blocks[]` の `original` と `translation` です。最小のまとまった論証ごとに段落の並びをそろえ、各ブロックに任意の `translation_notes` を付けます。講義メモは `lecture_notes` に置きます。制限付き・権利未確認の原文や訳・注は出力から除外されます。根拠自体が未確認の場合は本文と要約も除外されます。出典、箇所、権利状態、確認状況は残ります。

### 報告書 01

`report.links[]` の `step` は `target_activity`、`pathway`、`transcription`、`mrna`、`differentiation` です。各接続に `strength`（`direct`、`indirect`、`inference`、`unknown`）、入力者の言葉による `reasoning`、根拠 ID の配列 `evidence` を記録します。`unknown` のとき理由と参照は任意です。

資料内での直接測定と、今回への直接の根拠は別々に表示されます。直接の適用には対応する測定を行った一次研究と一致する比較条件が必要です。部分的な一致や間接の資料は、確認した範囲と理由を記録できます。培地切替のような介入差や別モデルでの測定は比較に残り、今回の薬剤の根拠としての適用は保留されます。

`report.mrna` と `report.phenotype` は任意で、各々に `outcome`、`direction`、`rationale` を記録します。方向は `increase`、`decrease`、`no_clear_change`、`uncertain` です。比較可能な同じ薬剤の一次研究と、対象までつながる確認済みの根拠がそろったとき、入力した方向と理由を条件付きで載せます。未入力または根拠が不足する方向は保留し、確認が要る測定・条件を末尾にまとめます。

## 保存と検証

`plan` は読み取り専用です。確認用 SHA256 は入力 JSON のバイト列と、各出力ファイルのパス・サイズ・内容のハッシュに結びつきます。`save` は現在の入力で計画を作り直し、値が一致した場合にローカルで一括保存します。ケースや出力先のシンボリックリンクは拒否し、既存の保存先は再利用せず、別の内容を保存する場合は新しい計画を確認します。原稿入力は 256 KiB、教材は 64 KiB が上限です。1 行の項目は 4,096 UTF-8 バイト、文献実験はケースあたり 128 件までです。上限を超えたケースは保存前にエラーになります。
