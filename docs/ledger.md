# 取得の台帳

資料庫の「台帳」で、必要な資料と取得状況を確認する。状態は「未着手」「取得済み」「利用者に頼む」「諦めた」の四つで、状態を選ぶと一覧を絞り込める。「取得記録」の件数を押すと、候補ごとの結果、取得済みファイルの保存先、SHA-256、取得日、出典、分かっているライセンスが開く。

## 候補を作る

「候補を提案」で、貼り付けたテキスト、ワークスペース相対のカードパス（例 `papers/example/cards/intro.md`）、既存の資料キーのいずれかを指定する。資料キーを指定すると、`ref.toml` の BibTeX、同じ資料フォルダにある `.bib` ファイル、PDF から抽出した参考文献節を調べる。PDF の抽出にはサーバー側の `pdftotext` が要る。

DOI、arXiv、PMC、GEO、Zenodo、GitHub、HTTP(S) URL を規則で拾う。BibTeX の同じ書誌項目にある識別子は一行の候補にまとめる。読み取り専用の Claude セッションには、抽出した行の題と種類だけを尋ねる。Claude を使えない場合は識別子と取得先の種類を表示する。識別子も URL もない引用は候補に入らない。

候補を確認したら「受け入れる」か「すべて受け入れる」で台帳に入れる。識別子に一致する実ファイルがすでに `references/` にある場合は取得済みとし、保存済みのパスとハッシュを登録する。確認待ちの提案は起動中のサーバーが保持する。

## 取得する

「取りに行く」は登録順に候補を試し、取得できたところで止まる。自動取得先は arXiv の PDF、PMC Cloud Service で OA と確認できた本文、Zenodo の公開ファイル、GitHub のコミット SHA で固定したアーカイブと raw ファイル、GEO の公開ファイルに限る。Zenodo のレコードに複数のファイルがある場合は、ファイルを指定した URL を使う。各リクエストは参考資料の HTTP クライアント、User-Agent、取得先別の間隔を共用する。同じ置き場所への自動取得は台帳の直近の試行から 15 分間休止する。

DOI の解決先や出版社のページは、台帳から自動リクエストを送らない。取得できなかった行は「利用者に頼む」に移る。「ブラウザーで開く」で候補を選ぶと、クライアント側の既定ブラウザーが開く。

- PMC は OA フラグとライセンスコードを Cloud Service のメタデータから読む。PDF が公開されていない場合は公開テキストを使う。 [PMC Cloud Service](https://pmc.ncbi.nlm.nih.gov/tools/pmcaws/) [NCBI のデータ形式](https://pmc-oa-opendata.s3.amazonaws.com/README.txt)
- GEO のアクセッション検索と SOFT の配置は NCBI の案内に従う。 [GEO のプログラムによるアクセス](https://www.ncbi.nlm.nih.gov/geo/info/geo_paccess.html)
- Zenodo は公開レコード API を参照する。GitHub のアーカイブは完全なコミット SHA を指定する。 [Zenodo API](https://developers.zenodo.org/) [GitHub のアーカイブ](https://docs.github.com/en/repositories/working-with-files/using-files/downloading-source-code-archives)

## 利用者のダウンロードを結び付ける

サーバーは既定で、サーバーを実行しているユーザーの `~/Downloads` を監視する。変更するには、そのワークスペースのサーバー状態ディレクトリに `ledger-settings.toml` を置き、絶対パスで指定する。既定ワークスペースの場合、サーバー起動ログの `state:` が状態ディレクトリを示す。追加ワークスペースはその下の `workspaces/<id>/` に設定を置く。

```toml
downloads_dir = "/home/alice/Downloads"
```

サーバーとクライアントが別のマシンなら、ブラウザーで保存したファイルをサーバー側の監視先へコピーする。設定の切り替え時とサーバーの起動時に、監視先にあるファイルを起点とする。その後に現れ、サイズと更新時刻が連続した巡回で一致したファイルを対象にする。

ファイル名または PDF の先頭ページにある DOI・題を「利用者に頼む」の行と照合する。一意に一致すれば自動で結び付ける。複数の行に一致する場合や一致しない場合は、台帳のダウンロード候補から行を選ぶ。結び付けると `references/<key>/` にコピーし、ファイルの SHA-256 を記録する。元のファイルはダウンロード先に残る。確認待ちのダウンロード候補は起動中のサーバーが保持する。

## 保存と MCP

`references/ledger.toml` に確認済みの行をキー順で置く。候補は試す順に、取得記録は発生順に残る。新規取得では `references/<key>/ref.toml` を用意し、抽出可能な資料は既存のコーパス更新を経て資料庫の検索に出る。既存資料の照合では取得日にファイルの更新日を使う。

- `list_ledger {}` は確認済みの行を一覧する。
- `propose_ledger {input: {source: "text", text: "…"}}` は確認待ちの行を提案する。カードなら `{source: "card", path: "…"}`、資料なら `{source: "reference", key: "…"}` を渡す。
- `fetch_ledger {key}` は確認済みの一行について取得を試す。
- `read_ledger_attempts {key}` は一行の試行記録を返す。

作業役は未取得の資料を未取得と書き、その内容を推測で補わない。台帳の画面はクライアントとサーバーの双方がプロトコル 26 以上に対応すると開ける。

## 文献の選別結果を照合する

資料の版、選別条件、出典、利用条件が判断時と同じかを確かめる。照合時に台帳、取得済みファイル、選別記録を書き換えない。
取得元や利用条件のサイトに問い合わせる処理はない。比較できるのは台帳に記録した内容と手元の資料だけ。

### ［対話］から確認する

［プロジェクト］でフォルダを選び、通常の対話で `/literature` と入力する。
登録先を名前で選ぶ場合は `/literature 原稿/study` のように指定する。
対象のプロジェクト直下の `references/selection.toml` を読み、要確認の項目について文献庫 ID、項目 ID、理由、記録済みの利用先を表示する。
プロジェクト外や非公開領域、登録した資料庫、シンボリックリンクはたどらない。
このコマンドの処理にはモデルを使わない。返信は対話履歴に残り、以後の質問の文脈に入る場合がある。ID と利用先には共有できる名前を書く。

表示は最大 40 件、利用先は各 6 件まで。長い返信は途中で件数を区切る。全件の確認や判断の記録には次の CLI を使う。

### CLI で確認する

リポジトリのルートから[選別記録の例](../examples/lab/references/selection.toml)を試せる。

```sh
fuzukue-cards --root examples/lab literature check references/selection.toml
```

### 選別記録を作る

1. TOML の先頭に `schema = 1` と書く。`[libraries]` で文献庫 ID にワークスペース（`--root`）からの相対パスを割り当てる。
   `lab = "."` なら `examples/lab/references/ledger.toml` を読む。一度決めた ID を別の文献庫に割り当て直さない。
2. `[[items]]` に文献庫 ID（`library`）、台帳のキー（`item`）、空でない選別条件（`criteria`）を書く。
   文献庫が違えば同じキーも別の項目になる。`consumers = ["method:one", "writing:two"]` のように利用先のラベルを付けられる。ここに書いていない利用先は自動で探さない。
3. `check` の標準出力にある JSON の `items` で、各項目の現在の版を確認する。
   `evidence_sha256` は台帳の `acquired.file` が指すファイルの生バイト、`criteria_sha256` は選別条件の文字列を UTF-8 にしたバイト列の SHA-256。
   ファイルは各プロジェクトの `references/` 以下に置き、台帳にはプロジェクトからの相対パスを書く。台帳とファイルが一致しない場合、`evidence_sha256` は `null` になる。
   `source_sha256` は取得記録の `source`、`terms_sha256` は `license` と `terms_url` の組を照合する。利用条件の追加や削除も変更に含める。
4. 資料と条件を読んで判断したら、確認した項目の `review_id` を次の例の値と入れ替える。採用は `include`、除外は `exclude` を選ぶ。

```sh
review_id=7d277c1bb093eb3d0b6dca3844e6cb84901b0491e76f80bdcb80a0cb3183e8d1
fuzukue-cards --root examples/lab literature decision references/selection.toml lab concentration-notes include "$review_id"
```

`decision` はその場で再照合し、確認時と同じ版の場合だけ `[[decisions]]` 1 件分の TOML を標準出力に返す。
未取得や台帳と実ファイルの不一致で `review_id` が `null` のときは判断を作れない。
出力を読んで選別記録に追加する。同じ文献庫と項目の組がある場合はその判断だけを置き換える。過去の版は Git などで管理する。

以前の 2 項目のハッシュだけを持つ記録は読み込める。出典と利用条件の比較元が残っていないため、一度確認し直して判断を更新する。
新しい欄を追加した選別記録は旧 CLI では開けない。

### 要確認の理由を読む

`check` は判断を再利用できるときだけ `decision` に採否を返す。`null` の項目は `reasons` を確認する。
要確認の項目とその利用先だけを読むには `check references/selection.toml --review-only` とする。

| 理由 | 確認すること |
| --- | --- |
| `no_decision` | まだ判断の記録がない。 |
| `missing_basis` | 判断時の SHA-256 がそろっていない。 |
| `evidence_unavailable` | 文献庫や台帳が手元にない、未取得などの理由で資料をたどれない。他の文献庫の照合は続ける。 |
| `ledger_mismatch` | 実ファイルの SHA-256 が台帳の記録と異なる。 |
| `evidence_changed` | 資料の版が判断時と異なる。 |
| `criteria_changed` | 選別条件が判断時と異なる。 |
| `source_changed` | 台帳に記録した出典が判断時と異なる。 |
| `terms_changed` | ライセンスまたは利用条件の URL が判断時と異なる。 |

### 教材用に出典を取り出す

```sh
fuzukue-cards --root examples/lab literature cite references/selection.toml lab concentration-notes
```

`cite` は文献庫 ID と項目 ID で指定した 1 件を再照合する。採用の判断を再利用できる場合だけ、出典（`source`）と、台帳にあれば利用条件（`license`、`terms_url`）を JSON で返す。
出典と利用条件のリンクには、認証情報・クエリ・フラグメントを含まない HTTP(S) URL を使う。
公開するリンクと利用条件を確認し、原文や図を教材に転載できるかは個別に判断する。
