# labo-skills の書籍系スキル分割案

> 履歴注記（2026-12-16 / TODO 204）。旧サーバー、旧クライアントとそのビルド手順に関する記述は当時の記録です。

## 対象と確度

本書は設計草案であり、移行や互換性の実装ではない。調査対象は labo-skills の取得コミット `00acf1156f65adeb11019f4313372acf7ad1586c` と fuzukue の local main `4a407622`。前者は独立した読み取り専用の調査対象として取得し、スクリプトを実行していない。研究プロジェクトの内容は調査していない。以下の「確認」は記載されたファイルの静的調査、「提案」は設計上の判断、「未確認」は動作や同等性の証明がないことを示す。ツールを実行して両実装の結果を比較したものではない。

目的は、手順・判断・受入条件を実行環境から分離し、Python と fuzukue のどちらか一つを明示的に選んで使うことである。既存データが両者でそのまま読めるとは仮定しない。

## 現状の棚卸しと切断面

分類の「共通」は言語に依存しない意味と判断、「Python」は現行 labo 実装に結びつく構文・実行・保存形式、「fuzukue」は対応先に固有の機能である。一つの節に複数の分類がある場合、文単位で分ける。

| 対象と節・操作 | 分類と移す内容 |
|---|---|
| `skills/book-harness/SKILL.md` 冒頭・The rules | 共通：対象範囲、事実の分割と再利用判断、依存、文章、鮮度、独立レビュー、資料の扱い。Python：カード種別・識別子制約・参照記法・経路と保存先・生成物の形式。これらの表現は操作の意味と分離する。 |
| 同 Start or resume | 共通：依頼と資料範囲の回復、状態の把握、未完単位の選択。Python：既定のルート、状態・検査コマンド、C2 や特定の保存配置。 |
| 同 Work | 共通：出典と前提の固定、執筆、自己点検、固定版の独立レビュー、修正・再確認、全体の完了判断。Python：テンプレート、プール操作、ビュー、共有・ラウンド、コマンドとその入出力。 |
| `references/writing-rules.md`, `reusable-cards.md` | 共通：読者、説明、証明、例、応用の判断。カードのフィールド・書式例は Python 側。 |
| `references/reading-loop.md`, `intake-review.md`, `review-receipt.md`, `rounds.md` | 共通：採用範囲、固定版、所見と再確認、完了基準、役割境界。Python：ハッシュ、受領記録、パケット、作業単位の取得・解放と実行手順。受領記録の保証はバックエンドごとに検証する。 |
| `references/pool-and-route.md`, `pool-operations.md`, `templates.md`, `examples.md`, `check-codes.md` | 共通：同じ命題かの判断、順序・前提・変更影響の意味。Python：14 テンプレート、メタデータ、参照構文、検査コード、操作と例。 |
| `references/building.md`, `views.md`, `sharing.md`, `migration.md` | 共通：読者向け出力、移行元との照合、公開範囲と受入判断。Python：生成物、共有形式、移行・検証手順。fuzukue：デッキ取込・ビルドの条件。 |
| `assets/rounds/coordinator-instructions.md`, `assets/trial/` | 進行上の役割と受入判断は共通候補。具体的な起動・配置・試験データと `scripts/trial_check.py` は Python。試験用抜粋は成果物に転記しない。 |
| `scripts/import_tex.py`, `scripts/verify_import.py` | Python：既存原稿の取込・照合。共通には原本との対応を確認する責務だけを置く。 |
| `skills/reading-book/SKILL.md` と `references/book-workflow.md` | 共通：版・資料・採用範囲・演習と本文の対応、全訳等の依頼条件。台帳、ディレクトリ、TeX とカードへの具体的な割当は各バックエンド。従来の台帳方式をカード方式と同一視しない。 |
| `reading-book-math-review/SKILL.md` | 共通：固定対象の数学・依存の確認、所見と再確認範囲、編集権限の境界。保存先・報告形式はバックエンド。数学の正しさは機械検査の成功から推論しない。 |
| `reading-book-output-review/SKILL.md` | 共通：索引・表示・ナビゲーションの対象選択、機械検査と目視、修正の返却。PDF や索引の具体検査・保存形式はバックエンド。 |
| 関連する `course-authoring`, `course-planning`, `mathematical-exposition`, `knowledge-dependencies`, `writing-harness` | 読者設計、説明、成果物間の再利用、著者主体の判断を参照する隣接スキル。今回の全面分割対象ではない。共有部分へ参照するときも、その参照先が実行形式を持ち込まないよう整理する。 |

確認：Python 実装の入口は `scripts/labo.py` と `src/labo_tools/book_cli.py`。書籍系モジュールは `book.py`, `book_borrows.py`, `book_cli.py`, `book_equations.py`, `book_html.py`, `book_ops.py`, `book_pool.py`, `book_reader.py`, `book_receipt.py`, `book_review.py`, `book_rounds.py`, `book_sharing.py`。関連スクリプトには `scripts/book_materials.py` もある。実装試験は `tests/test_book.py` 等。共通手順への抽出はコードの移植を意味しない。

## 配置案とバックエンド選択

提案：

- labo-skills: `skills/book-workflow/SKILL.md` と `references/` に言葉による手順・保証・受入条件を置く。
- labo-skills: `skills/book-python/SKILL.md` と `references/` に既存 Python の形式、コマンド、診断、制限を置く。既存 `book-harness` は移行中の互換入口とし、最終的な名称は別途決める。
- fuzukue: `skills/book-fuzukue/SKILL.md` に共通手順から既存 Rust ツールへの対応と不足を置く。配置と配布機構は未確認であり、実装 PR で決める。

共通スキル本文・その共通参照には、ファイル形式名、ファイル名、ディレクトリ名、コマンド名、ツール名を置かない。操作は「何を確認し、成功が何を意味するか」で記述する。バックエンド側だけが具体的な名前と形式を記す。実行前にホストの明示的な入口が共通スキルと自ホストのバックエンド一つを組にして指定する。両方指定、未指定、利用不能、途中でホストが変わった場合は停止して選択を解決し、暗黙の自動判定・フォールバック・二重実行をしない。未対応操作は「未実施／未対応」と理由を残し、完了・成功に数えない。手作業を代替にするなら、誰が何を確認したかを記録し、機械による保証と区別する。

## 操作対応と保証

以下は確認済みのコード・公開ツールの対応を示す。部分対応は同等実装を意味しない。「利用不可」はこの調査で同じ保証を与える既存の操作を確認できなかった意味であり、手動作業まで禁止する意味ではない。Python 列の `labo` は取得元の起動器を通す表記である。

| 操作・受入上の保証 | Python | fuzukue と差 |
|---|---|---|
| 作業の状態・対象範囲を回復し、未完を選ぶ | `labo book status --route R`、`check --route R` | `list_decks` はデッキの状態等を列挙。経路の完了・採用範囲・レビュー網羅性を同じ基準で集約する操作は利用不可。 |
| 既存の事実を探し、同じ仮定か読んで再利用を判断 | `labo book search WORDS`、`show ID` | `search_library` と `card_read` は検索・本文確認に部分対応。同値性の判定、作成前の意思決定ロックは利用不可。人間または担当者の判断が必要。 |
| カードを作り順序に配置する | `labo book new ...`、`place ROUTE ID` | fuzukue のデッキ編集は可能だが同じ共有プール・経路編集操作は未確認。Python はカードのメタデータと経路を持ち、fuzukue の取り込み本は構造データと各カードの本文を読む（`latex_book.rs:1151-1185`）。形式は互換と仮定しない。 |
| 形・参照・順序・鮮度の異常を診断 | `labo book check --route R` | `check_cards` はデッキのリンク・参照先等の診断。Python `book.py:604-655` は ID、種類、配置、必須項目、固定版に対するレビュー鮮度等も検査する。fuzukue の検査成功だけではこれら全項目や経路閉包を保証しない。 |
| 前提をたどり変更の影響先を求める | `labo book closure ID`、`impact ID` | `card_context` は指定カードから依存順の読書対象を返す。逆方向の全経路影響、候補依存や固定版の鮮度への同等保証は利用不可。 |
| 固定版を渡し、独立レビューとその適用範囲を記録する | `labo book review-input ...`、`record-review ...`、`review-receipt ...` | 所見の閲覧・記録に関係する機能はあるが、この本のパケットとフィンガープリントを結び、変更後に失効させる同等の受領操作は未確認。代わりに成功と記録しない。 |
| 原稿の出典範囲との変化を検出 | 採用範囲・固定版の確認、`anchor`、`check` | `reading_sync_check` は記録済み SHA-256 と原稿の行範囲・ファイルを比較し、カードのない定理を報告する（`mcp.rs:734-737`、`reading_sync.rs`）。これは Python の依存先フィンガープリントや独立レビュー有効性の代替ではない。 |
| 出典の文言重複を検出 | `labo book leak-check --route R --source-text DIR` | 同じテキスト重複検査は利用不可。目視点検は検出漏れがあり得ると記録する。 |
| 経路の構造・依存を一覧し、読者向け出力を生成 | `labo book graph`、`outline`、`render`、`read`、`html` | `fuzukue-cards` の graph、取込済み本デッキのビルドは部分対応。後者は構造と本文から TeX を生成し PDF を作る（`latex_book.rs:1151-1203`）。同じ経路、表示レベル、HTML、索引や数学の正しさを保証しない。 |
| 既存原稿を取り込み原本との差を照合 | `skills/book-harness/scripts/import_tex.py` と `verify_import.py` | `import_latex_book` は複数ファイルの LaTeX を新しい本デッキへ取り込み、承認を要する。Rust 実装は入力境界と新しい出力先を検査する（`latex_book.rs:976-1005`）。両検証の完全な一致は未確認。 |
| プールの統合・改名・廃止、共有と再利用の検証 | `labo book merge`、`rename`、`retire`、`pool-export`、`pool-verify` | 同じ横断的参照更新と共有形式の検証は利用不可。 |
| 作業単位の取得・解放 | `labo book next ... --claim HOLDER`、`release UNIT` | 同じ競合制御・再開契約は利用不可。別の委任・進捗機能があっても同等と見なさない。 |

確認根拠：Python のアクション一覧は `src/labo_tools/book_cli.py:23-26`、具体例は `skills/book-harness/SKILL.md:84-125`。fuzukue のツール契約は `crates/secretaire/src/mcp.rs:470,719-753`、本の構築は `crates/fuzukue-cards/src/latex_book.rs`、原稿との同期は `crates/fuzukue-cards/src/reading_sync.rs`。比較に挙げた保証以外の網羅性は未確認。

## 分割前後の短い例

分割前の混在例（原文の要旨）：

> 既存の事実を検索し、仮定を比べ、作成操作で再利用か新規かを指定する。作成操作は判断がなければロックの下で拒否する。

分割後の共通スキル案：

> 新しい事実を作る前に既存の候補を探し、仮定と結論を比べる。同じなら再利用し、違うなら相違を記録する。検索と判断の結果が残っていることを受入条件とする。

Python バックエンド案：

> `labo book search WORDS` と `labo book show ID` で候補を調べる。`labo book new ... --decision ... --reason ...` で判断を渡す。作成時のロックと必須判断は Python 実装の保証である。

fuzukue 対応案：

> `search_library` と `card_read` で候補を調べ、判断を作業記録に残す。作成前の同等のロックは利用不可と記録する。

## 小さな移行単位

1. 共通操作の語彙、受入条件、単一バックエンド選択規則だけを新設し、既存の入口は維持する。両環境に依存する名前が共通文にないことをレビューする。
2. Python 側に形式と操作を移し、既存入口から明示的に接続する。現行の検査・レビュー・出力が同じ結果になる回帰例を追加する。
3. fuzukue 対応表と未対応時の停止・記録を追加する。既存 Rust ツールの保証だけを記し、形式変換や互換性を宣言しない。
4. 読書・数学レビュー・出力レビューの共通判断を分け、各バックエンドの保存・受渡しへ接続する。独立レビューの範囲と未実施状態を例で検証する。
5. 必要性を合意した不足機能を一つずつ実装し、同一の小さな例で結果と保証の差を検証する。既存データの移行は読み取り専用照合から始め、切替は別の判断とする。

将来の選択肢として Tojihimo の unit ID を両側の作業単位や対応記録の橋渡しに使える可能性がある。ID の採番、永続性、粒度、対応関係は未確認であり、カードやレビューの同一性、形式互換、実装済み連携を意味しない。

## 未決事項

1. 共通スキルの正本と配布先をどこに置き、両ホストがどの版を指定するか。
2. fuzukue 側で最初に埋める不足は、レビューの固定版と失効、変更影響、出典重複のどれか。
3. 既存 `book-harness` の互換入口をいつ廃止し、既存データの移行と切替の責任者をどう決めるか。
