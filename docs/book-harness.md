# LaTeX の本をカードで編集する

## 構成・抜粋・講義ノートのための CLI

`fuzukue-cards --root WORKSPACE book --help` で引数を確認できる。デッキと出力先は
ワークスペース相対で指定する。次の処理は Rust で実行し、Python・Pandoc・TeX を起動しない。
Mac Dev に同梱の CLI では `fuzukue-server research-harness book --root WORKSPACE` の後に
`structure` などの操作を指定する。

| コマンド | 出力 |
| --- | --- |
| `book structure BOOK` | JSON の `sections` に講義と共通の節キー・題名・カード順、`layout` に `structure.yaml` の内容。従来の小節マーカー、取り込み済みの見出し、証明の配置も `layout` に残る。 |
| `book excerpt BOOK --section KEY` / `book excerpt BOOK --card ID` | 選択したカードの JSON 抜粋。節指定時は `sections` に出たキーを使う。 |
| `book course-structure LECTURE` | 講義デッキの `course.toml` から、`written`・`done` の節を記録順で並べた `structure.yaml` の下書き。各カードの存在と `from` を照合する。 |
| `book sync BOOK` | `reading_sync_check` と同じ JSON 報告。ずれや未追跡範囲などがある場合、または照合したハッシュがない場合は終了ステータス 1。 |

抜粋には `statement.tex` と `proof.tex`、または Markdown の Statement と Proof を使う。
見出し付きの部位も TeX 添付もないカードでは Markdown 本文を使う。各部位の `path` は
ワークスペース相対、`first_line` と `last_line` は 1 始まりで両端を含む。
Markdown の見出し付き部位は共通カードパーサーで前後の空白を除く。`sha256` は出力した
`text` の UTF-8 バイト列のハッシュ。PDF ページなどカードに記録された出典は `citation`
に残る。

`manuscript_ranges` の位置は、ワークスペース相対の `source_base` を基点とする。
`matched` は記録済みの原稿範囲のハッシュが一致した状態を示す。`untracked` はハッシュの
記録がない状態、`changed` は不一致を示す。無効な位置や欠落もその理由を返す。
カード本文の抜粋と原稿の照合結果は別の記録であり、取り込み後にカードだけを編集しても
原稿のハッシュは変わらない。抜粋を使う前に必要な範囲を確認する。

構成・抜粋・講義構成は標準出力に返す。`--out FILE` で保存する場合は、既存ディレクトリ内の
未使用のパスを指定する。原稿・カード・講義台帳や既存出力を上書きしない。
講義の節選択・執筆・査読は [講義ノートの手順](lecture-notes.md) に従う。
CLI の互換検査には `cargo test --locked --offline -p fuzukue-cards --test book_harness -- --nocapture`
を使う。テストはリポジトリのサンプルと合成データを用い、空の PATH で CLI を実行する。

### 読解目標から授業を組む

次の例は `templates/book` を `BOOK` として使う。旧形式では各コマンドの `BOOK` 直後に
`--route SLUG` を入れる。点検と計画はローカルの作業用で、査読台帳や原本を更新しない。

~~~sh
fuzukue-cards --root WORKSPACE book preflight BOOK --out before.json
fuzukue-cards --root WORKSPACE book plan-lesson BOOK --goal ch1-thm-example
fuzukue-cards --root WORKSPACE book plan-lesson BOOK --goal ch1-thm-example --include ch1-def-example
~~~

`preflight` は空の本文、配置されていないカードや参照、旧 A2 の証明欠落、A3 の証明先の欠落、
前提の循環を点検し、問題があれば `findings` と終了ステータス 1 を返す。原稿のずれは `sync` で別に点検する。

`--goal ID` と `--include ID` は複数回指定できる。目標からたどれない追加カードや別名での重複は拒否する。
`order` は全候補の読解順で、`requires`・`refines`・`implements` の先を先に、独立した証明は主張の後に置く。
同順位なら読本での初出順を使う。本文の `[[ID]]`、`[by: ID]`、`\Cref{card:ID}`、旧形式の
`references`・`forward` などは参照としてたどる。相互参照だけでは循環と判定しない。
`core` は目標と明示した追加カード、関連する結果・証明・演習、証明や演習に必要な例を残した短い案。
`boundary` には省いた前提ごとに、どこから何の理由で参照したかが残る。

次は `ch1-def-example` を授業中に補う場合の `decisions.json` の例。

~~~json
{
  "outcome": "定義を使って定理の仮定を検査できる",
  "level": "standalone",
  "bridges": {
    "ch1-def-example": {
      "mode": "teach",
      "text": "冒頭で定義を述べ、例を一つ示す",
      "check": "別の例が条件を満たすか説明する"
    }
  }
}
~~~

各境界に `teach`（その場で教える）、`given`（既定の入力として与える）、`assume`（既知とする）
のいずれかと確認方法を書く。一つでも `assume` があれば `level` は `assumed`、それ以外は `standalone`。
境界がなければ `bridges` は空オブジェクトにする。次の二つ目の操作は、読本の内容・配置、計画や判断が
保存時と変わっていたら失敗する。成功しても状態は `plan-only` のままで、数学的な妥当性は人が確かめる。

~~~sh
fuzukue-cards --root WORKSPACE book plan-lesson BOOK --goal ch1-thm-example --decisions decisions.json --out lesson.json
fuzukue-cards --root WORKSPACE book plan-lesson BOOK --goal ch1-thm-example --decisions decisions.json --verify lesson.json
~~~

### 節ごとに読み、改訂箇所だけを比べる

~~~sh
fuzukue-cards --root WORKSPACE book split-reader BOOK --out reading-copy
fuzukue-cards --root WORKSPACE book compare-readers BOOK --prior before.json
~~~

`split-reader` は新規ディレクトリに節ごとの抜粋 `section-0001.json` などを作り、最後に
`manifest.json` へ各ファイルの SHA-256 を記録する。途中で失敗した場合は未完成の出力を使わない。
`compare-readers` は、以前の `preflight` 結果か分割時の `manifest.json` の読本ハッシュを検算し、
現在の配置と読み取り対象の内容を比較する。`added`、`removed`、`changed`、`moved` から再読する
カードを絞る。分割した各ファイルの再検証や旧 HTML の JavaScript の移設は行わない。

### カード内の二値真理値表

~~~sh
fuzukue-cards --root WORKSPACE book check-truth-tables BOOK --card ID --count 2 --aliases aliases.json --witness 2=F
~~~

本文と証明に現れる順で TeX の `array` を数える。入力列は 1〜10 個の英字 1 字、最初の
`|` より右は論理式、各行の値は `T` または `F`。否定・連言・選言・含意・同値を扱い、
入れ子の二項演算には括弧が必要。全割り当ての重複・欠落と出力を検査する。
`--witness 2=F` のように明示した表だけは 1 行で、最後の列が指定値になることを検査する。
別名は `{"2":{"A":"¬p"}}` のように表番号ごとに指定する。別名も 1 行の表もなければ
両オプションを省く。旧版の外部参照束・査読証跡や Fitch 式証明の検査は対象外。

### 旧形式を読み取る

既存の本に共有カードとルートがある場合、変換せずに以下の順で読む。

~~~sh
fuzukue-cards --root WORKSPACE book structure BOOK --route SLUG
fuzukue-cards --root WORKSPACE book excerpt BOOK --route SLUG --section KEY
fuzukue-cards --root WORKSPACE book excerpt BOOK --route SLUG --card ID
~~~

`route/SLUG/route.yaml` の `sections[].items` を使い、抜粋対象の ID を
`pool/` と `route/SLUG/cards/` から引く。ルート名には英数字・ハイフン・下線を使う。
通常の構成でも旧形式でも、`{card: ID, proof: later}` の `later` は表示方法であり、
`{proof_of: ID}` や `{proof: ID}` は証明の位置を示す。各節のカード一覧は初出順で、
同じ ID は一度だけ出る。正確な配置は `layout` で確認する。

ルートの Markdown では `## 本文` と `## 証明` も抜粋できる。本文がない旧 A1〜A6・B1〜B5 は、
仮定・結論・方針・段階など日英の読者向け見出しを抜粋する。査読欄と証明の手筋は部位に含めない。`sources` と
`proves` はカードに記録された値をそのまま返す。独立した証明カードはその ID で読む。
出典台帳の内容はハッシュ照合済みとは限らない。

`includes` にルート名のリストがあるときは、各ルートを指定順に一度ずつ取り込み元より先に読む。
`route_order` で訪問順を、`sections` で全体の節キーを確認する。`layout` は選んだルートの元の配置を保つ。
カードの `aliases` リストにある別名は正規 ID に解決する。循環、ルートの欠落、別名の重複はエラーになる。
ルート固有カードは旧版の `route/SLUG/card/` と `cards/` の両方を読む。節に `key` がないときは
`id` を使う。抜粋にはカードファイル全体の SHA-256 を `revision` に、記録された
`owner_route`（担当ルート）と `owner`（A3 の代表証明）を別々に返す。

### 旧形式の保存と照合

`book save BOOK --route SLUG --out COPY.yaml` は選んだ `route.yaml` をコメントや改行を含めて
未使用の出力先へコピーする。取り込み先を展開して元のルートに書き戻す処理は行わない。

次の操作は旧インポーターが作った `legacy: true` のプールカードを**直接更新**する。
対象の正規 ID と変更内容について利用者の承認を得る。毎回 `excerpt` で最新の
`cards[].revision` を取得し、部位の `sha256` と取り違えないようにする。

```sh
fuzukue-cards --root WORKSPACE book excerpt BOOK --route old --card lemma
fuzukue-cards --root WORKSPACE book set-owner BOOK --route old --card lemma --revision SHA256 --owner new
# 変更後に抜粋を取り直してから、新しい revision を使う
fuzukue-cards --root WORKSPACE book save BOOK --route new --card lemma --revision NEW_SHA256 --from draft.txt
fuzukue-cards --root WORKSPACE book sync BOOK --route new
```

`set-owner` は対象カードを掲載する既存ルートを指定する。変更するのは `owner_route` だけで、
A3 の `owner`、証明の所属、借用記録は変えない。`--from` は本文だけの UTF-8 ファイルを
ワークスペース相対で指定する。`## 本文` または英語の Body 節を一つだけ持つカードで、
前付けとレビュー等の別節を保持する。本文中に HTML コメントがある場合や、同時編集、
曖昧なメタデータ、リンクされた書き込み先を検出した場合は保存を中止する。

`sync --route` は選んだ節のカードについて、旧版の `anchors` と原稿範囲のハッシュを
読み取り専用で照合する。旧インポート本文の指紋は種類、variant、空白を正規化した本文から計算する。
新しい指紋は `fingerprints` に出る。未対応形式の参照先を `unverified` とし、
不一致・欠落や照合対象がゼロの場合は終了コード 1 を返す。レビューとアンカーの更新は行わない。

## 取り込んで開く

原本の主ファイルを指定する。出力先には、親ディレクトリが存在する新しいパスを使う。

~~~sh
cargo run -p fuzukue-cards -- import-latex ~/manuscript/main.tex ~/my-book
~~~

取り込んだファイルを開発版のファイル一覧から開けます。

`structure.yaml` に部・章・節の順序、`preamble.tex` にマクロとパッケージ設定が入る。
カードには `statement.tex`、証明があるときは `proof.tex`、元ファイルと行範囲を記した
`card.md` がある。元の LaTeX ラベルは組版にも使う。GUI の「論文編集」で章順に開き、
「PDF を作る」「PDF を開く」で全体を確認する。

## AI に頼むとき

1. `graph_overview` の `depth: 1` で章を探す。章の `key` を `chapter` に渡して
   `depth: 2` でカードと一行要約を得る。続きがあれば `next_offset` を `offset` に渡す。
2. `card_read` で部位を指定する。例えば `{"card":"thm-sample","part":"proof","lines":"2-5"}`。
   行番号は部位内の 1 始まりで両端を含む。参照元・参照先は `graph_neighbors` でも探せる。
3. `card_edit` に `card`、`part`、`old`、`new` と同じ部位の `card_read` が返した `base_hash` を渡す。競合した場合は読み直して変更を統合する。完全一致が一箇所のときだけ
   置き換え、短い差分と、変更したカードおよび隣接カードの文体・参照の検査結果を返す。

## PDF を確かめる

取り込み時に原本とデッキを latexmk でビルドする。`my-book.import-report.md` がデッキの隣にできる。
原本とデッキの PDF 抽出本文、AUX のラベル番号・ページ・参照情報、未解決参照の警告を比較する。
`pdftotext` がない場合は、抽出本文の比較を省略して参照の比較結果を残す。
ビルドを後回しにするには CLI に `--no-verify`、MCP に `verify: false` を渡す。

~~~sh
cargo run -p fuzukue-cards -- build-latex ~/my-book
~~~

このコマンドと GUI のビルドは `~/my-book/build/paper.pdf` を生成する。
取り込みは静的な LaTeX コマンドを対象とする。マクロで作るファイル名や章見出し、
`\includeonly`、個別の latexmk 設定を使う原本は、取り込み報告と PDF を見て調整する。
画像や BibTeX の外部パス、独自クラス・パッケージの依存素材も同じ手順で確認する。

Mac では [Mac セットアップ](mac.md) に沿って、MacTeX の `latexmk` と原本のエンジンを
PATH に入れる。例と同じ upLaTeX なら `uplatex` と `dvipdfmx`、LuaLaTeX なら
`lualatex` を使う。必要なら主ファイル先頭の `% !TeX program = uplatex` などで指定する。
手元の Mac で GUI を起動し、原稿の日本語フォント、図、定理番号、章をまたぐ参照を原本と照合する。
抽出本文も比較する場合は Poppler を入れる。

### 原稿とカードのずれを確かめる

MCP の `reading_sync_check` に `{"deck":"books/my-book"}` を渡す。現在のデッキを
検査するときは `{}` で呼べる。原稿の変更や削除を `stale_cards` に、対応するカードが
見つからない定理を `uncovered_theorems` に返す。検査は原稿、カード、ハッシュを更新しない。

取り込み時に `deck.toml` へデッキ相対の `manuscript_main` を、各カードへ
`source_sha256` を記録する。ハッシュは `source`、`additional_sources`、`proof_sources`
の行範囲ごとに保存する。行番号は 1 始まりで両端を含み、行末を含む原稿のバイト列を
ハッシュ化する。各パスは原稿の主ファイルの親ディレクトリを基点に解決する。
`manuscript_main` がない場合、行範囲のパスはデッキ相対となる。古いカードの
ハッシュが記録されていない範囲は `untracked_cards` に出る。照合対象のハッシュが
一件もない場合は `ok: false` を返す。

翻訳フォルダに `source-sha256.txt` があれば、`sha256sum` 形式のファイル全体のハッシュも
照合し、差分を `stale_files` に返す。ここでのファイルパスはワークスペース相対。

### ワークスペースの原稿を一括で確かめる

MCP で `build_papers` を `{}` で呼ぶと、論文・本・スライド・書類のデッキを
ハーネスも含めて順にビルドする。失敗したデッキがあっても、最後まで実行する。
既存の PDF ビルドと同じキューで動き、完了時にデッキ、状態、エンジン、未定義参照数、
未定義引用数、overfull・underfull の合計、最初のエラーを Markdown の表で返す。
件数は各 TeX ターゲットの最終ログから数える。

Markdown の先頭には「失敗 1 / 全 3（成功 1・警告あり 1）」のような集計を置く。
失敗したデッキがあれば、その直後に先頭 5 件までのデッキ名と最初のエラーを載せる。
`structuredContent` の先頭にも `summary` があり、`total`、`success`、`warnings`、
`failed` と、先頭 5 件までの `failed_papers`（`name`、`first_error`）を返す。
この一覧ではデッキ名を 80 文字、エラーを 160 文字までに省略する。
`structuredContent.rows` と表には全デッキの診断を載せる。

バッチが完了して結果を返せた場合は、全デッキが失敗しても `isError: false` になる。
引数の不備、バッチ処理自体の失敗、指定先への結果の保存失敗は `isError: true` で返す。

`{"output":"papers/BUILD-CHECK.md"}` を渡すと、集計と表を含む同じ Markdown をワークスペース内の指定先にも保存する。
ビルドはワークスペースの一時コピーで行い、PDF や中間ファイルは完了時に削除する。
デッキ間の相対パスとワークスペース内のシンボリックリンクはコピー先でも使える。
設定で原稿や出力を指定する場合もワークスペース内の相対パスを使う。

## labo-skills の book-harness との対応

labo-skills の `book-harness`（PR #18、マージ時点 `123eb23502ff597222cb3c31bd49e48e84e4c04c`）は、
本を共有カード（`pool/`）と並び順（`route/`）に分けて扱う。fuzukue の取り込みは別の形式を出力し、
labo-skills のツール（`import_tex.py`、`verify_import.py`、`labo book`）は呼ばない。
ここでは対応する部分と、ない部分を分けて書く。

### ファイルの対応

| fuzukue | labo-skills | 違い |
| --- | --- | --- |
| `structure.yaml` | `route/<slug>/route.yaml` | どちらも節ごとの順序を持つ。fuzukue は部・章・節の見出し TeX と、カード ID の並びを持つ。 |
| `cards/<id>/statement.tex` | `pool/<area>/<id>.md` の `## 本文` | fuzukue は元の TeX 断片をそのまま置く。labo-skills は front matter 付きの Markdown。 |
| `cards/<id>/proof.tex` | 証明カード（`proves:`） | fuzukue は証明を主張のカードに付ける。主張に付けられない証明だけ、`proof` 種別の独立カードになり、取り込み報告に警告が出る。 |
| `cards/<id>/card.md` | front matter（`id`、`kind`、`title`、`sources` など） | fuzukue は `id`、`kind`、`title`、`status`、元ファイルと行範囲を持つ。`aliases`、`requires`、`area`、`legacy`、`owner_route` はない。 |
| `preamble.tex`、`deck.toml` | なし | fuzukue はマクロとビルド設定をデッキに持つ。 |
| `<deck>.import-report.md` | `verify_import.py` の結果 | 内容は異なる（下記）。 |

fuzukue の `kind` は環境名から決める。`theorem`・`lemma`・`definition`・`proposition`・`corollary`・
`axiom`・`claim`・`remark`・`example`・`conjecture`・`exercise` と、その短縮名（`thm`、`lem` など）を
認識する。プリアンブルの `\newtheorem` と `\declaretheorem` で宣言した環境は、表示名が上の語（と日本語の
「定理」「補題」「定義」「系」「命題」）に当たれば同じ種別になり、当たらなければ `theorem` になる。
環境の外の本文は `expl`、主張に付けられない証明は `proof` になる。labo-skills の A1〜A6 の
分類とは対応しない。カードの ID は `\label` から作り、ない場合は章・節・種別・題名から作る。

### 対応していないこと

- 行範囲の指定（`--lines`）、ラベル表（`--map`）、担当ルートの指定（`--owner`）。入力は主ファイルの全体で、ラベルの有無は問わない。
- A1〜A6 への種別分類、`sol:` の証明の扱い、`aliases` と `requires` の移行、`pool/` と `route/` へのインポート。既存ルートの読み取り・点検・限定的な編集は上述の CLI を使う。
- ソース台帳（C2）、`labo book` の各コマンド、PDF の目次・しおり・HTML 見出しの検査。
- `verify_import.py` のような、項目ごとの本文比較と、取り込まれなかった行の割合の報告。fuzukue の検査は、PDF の抽出本文と AUX の比較、未解決参照の警告、`reading_sync_check` の行範囲ハッシュ照合である。
- 原本を `retired/` に移す操作。

### 移行の段階

labo-skills の移行手順を、fuzukue で行える操作に当てはめる。

1. ミラー: `import-latex` で新しいデッキを作る。原本は変えず、デッキを正本として使わない。
2. 検証: `<deck>.import-report.md` の警告と PDF の比較を読み、`reading_sync_check` を呼ぶ。
   `pdftotext` がなく比較が省略されたときは、検証済みと書かない。
3. 切り替え: 原本を編集する人がいなくなり、検査に問題がないときだけ、カードを編集する側に移る。
   再取り込みはマージではなく、新しい出力先が要る。古いデッキでの編集は引き継がれない。
4. 原本の保管: 原本のファイルを手作業で別の場所に移し、移した日と元の場所を記録する。

この手順を短くまとめた skill が `skills/book-harness/SKILL.md` にある。
[method-harness](../skills/method-harness/SKILL.md) は、本のデッキを出典として登録し、読解ページの参照箇所にカードの主張と証明を表示できる。カードや証明が変わると、読解側の参照に再確認が必要だと表示する。
