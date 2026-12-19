# 受付 MCP の操作別の対応と本人に残す判断

引数、適用条件、権限、実行検査の範囲は [操作対応表](mcp-matrix.md) を参照。画面への入口と決定を分けて記載する。非同期の処理では受領後の成否を画面で確かめる。

## 旧一覧の未対応 62 件

| 操作 | ui_action | 到達点・条件 |
|---|---|---|
| メインメニューの項目確定 | `menu_choose` | 開いたメニューの安全な項目を操作名で実行 |
| 追加ポップアップの表示 | `menu_add` | ＋の追加ポップアップを表示 |
| 横断検索結果を開く | `search_open` | 横断検索の結果を番号で開く |
| サイドバー幅の変更 | `sidebar_width` | サイドバー幅をピクセルで保存（180～480） |
| 右ペイン幅の変更 | `pane_width` | 右ペイン幅をピクセルで保存（220～620） |
| 任意フォルダを直接開く | `files_path` | 選択中の環境の絶対フォルダに移動 |
| パンくずに移動 | `files_crumb` | パンくずの番号に移動（1 はルート） |
| 一覧の環境に入る | `files_environment` | 一覧に表示された環境名を選択 |
| 表示列の切替 | `files_column` | size・modified の表示切替 |
| 一覧の列幅を保存 | `files_width` | size・modified の幅を保存（64～400 px） |
| プレビューを反対側へ送る | `files_other_pane` | 反対側にプレビューを開く（読解中は位置を保って移動） |
| 保存競合時の比較 | `editor_compare` | 保存競合時の比較を表示 |
| 子ファイルを含む保存 | `editor_save_all` | 変更した TeX 子ファイルを含めて保存 |
| 環境の絶対パスへの保存 | `editor_save_environment` | 書込可能な環境の絶対パスの原稿を保存 |
| 大文字小文字を無視した検索 | `editor_find_ignore_case` | 大文字小文字を区別せず検索 |
| 一括置換 | `editor_replace_all` | ソース内で検索語を完全一致で一括置換 |
| Markdown ブロックを直接編集 | `markdown_edit` | Markdown の指定ブロックを編集状態にする |
| TeX 組版上で本文を編集 | `tex_edit` | 組版本文の指定ブロックを編集状態にする |
| TeX 組版上で数式を編集 | `tex_math` | 組版の指定数式を展開して編集 |
| TeX 子ファイルへ切替 | `tex_child` | 読込済み子ファイルへ移動 |
| PDF からソースへ逆検索 | `tex_inverse` | PDF の横・縦座標（1～10000）からソースを検索 |
| 引用候補の選択 | `citation_select` | 引用検索で指定番号の候補を選択、挿入は本人 |
| 引用文献一覧 | `citation_bibliography` | 引用文献一覧を絞り込み指定ページを表示 |
| 編集提案を比較 | `document_compare` | 未決の編集提案の差分を表示 |
| 文書の会話を再接続 | `document_reconnect` | 既存の文書会話を選択 |
| 文書に別の会話を作成 | `document_new_chat` | 文書に新しい会話を作成 |
| PDF の文字範囲確定 | `pdf_text` | PDF の文字範囲を選択（横・縦 1～10000） |
| PDF の矩形確定 | `pdf_rect` | PDF の矩形を選択（左上・右下 1～10000） |
| PDF の目次項目へ移動 | `pdf_outline_goto` | 目次の項目番号からページへ移動 |
| 解説の文字列を選択 | `reading_select` | 解説段落内で文字範囲を選択 |
| マーカーを新規作成 | `annotation_create` | 選択にマーカーを追加（yellow・green・blue・pink） |
| マーカーの色変更 | `annotation_color` | マーカー番号と色名で変更、注釈は保持 |
| 補足資料の検出 | `supplements_scan` | PDF から補足候補を検出 |
| 補足資料なしと記録 | `supplements_absent` | 補足資料なしと記録 |
| 補足資料を開く | `supplements_open` | 資料番号とページで開く |
| 補足資料から元の位置に戻る | `supplements_return` | 元の論文のしおりに戻る |
| 資料にリンクを追加 | `supplements_link` | 選択位置と資料番号・ページをラベルで関連付け |
| 資料の表示切替 | `supplements_toggle` | 図の解説対象を番号で切替 |
| 引用からスライドを取込 | `slides_quote` | 引用・解説候補の番号で追加 |
| 空白スライドを追加 | `slides_blank` | 空白スライドを追加 |
| PDF ページをスライド化 | `slides_page` | page は現在ページ、area は選択領域を追加 |
| Beamer を取込 | `slides_beamer` | 表示中の Beamer フレームを追加 |
| スライド編集の取消 | `slides_undo` | デッキの直前の編集を取り消す |
| スライドに文字を追加 | `slides_text` | 文字要素の下書きを開始、確定は本人 |
| スライド要素を編集 | `slides_change` | 選択要素を編集（図形は塗り切替、文字確定は本人） |
| 図形を追加 | `slides_box` | 枠を追加 |
| スライド要素の位置・サイズ変更 | `slides_adjust` | left・right・up・down・wider・narrower・taller・shorter と移動量 |
| 研究の問いを新規作成 | `research_create` | 送信元の問いと論点を作成 |
| 研究の問いの編集 | `research_edit` | 現行の問いを番号で編集 |
| 問いのアーカイブ | `research_archive` | 現行の問いを番号でアーカイブ |
| 休憩室で引用 | `research_quote` | 休憩室の空の引用欄に入力 |
| 研究カードを固定 | `research_pin` | 指定タブを研究の机に固定 |
| 研究カードを移動 | `research_move` | カード番号と移動先グループ番号を指定 |
| 研究グループ名の変更 | `research_group_name` | グループ名を番号で変更 |
| メモの本文入力 | `memo_append` | 保存済みメモの末尾に追記、自動保存 |
| 会話のアーカイブ | `chat_archive` | 送信元以外の下書きのない会話をアーカイブ |
| チャットの下書き作成 | `chat_draft` | 会話の下書きに追記、送信は本人 |
| 後続依頼を変更 | `chat_followup` | 後続依頼の変更案を入力、反映は本人 |
| 結果本文の表示 | `work_result` | 結果 ID で本文を表示 |
| GitHub の課題を一覧 | `github_issues` | 紐付け済み課題一覧を開く、変更・送信は本人 |
| フォントの選択 | `font_select` | ui・editing の書体（default で標準）とサイズを指定 |
| 使用量・上限の照会 | `usage_refresh` | 使用量・上限を再取得して表示を更新 |

### 旧一覧のうち正常系の受領記録がなかった 20 操作

[隔離撮影](headless.md#受付-mcp-からの画面操作) での検査対象を示す。実接続で操作を依頼し、次の状態で検査する。本人の判断で止まる操作では、その先の動作は検査しない。

| 操作 | 照合する状態 |
|---|---|
| `search_open`、`pdf_outline_goto` | 検索結果の文書タブが選択される。目次の項目から PDF の 2 ページ目に移る |
| `editor_compare`、`document_compare` | 競合を再現した原稿の差分、模擬の編集提案を比較した本文 |
| `document_new_chat`、`document_reconnect` | 同じ文書の親会話が新規会話に変わり、指定した既存会話に再度変わる |
| `tex_inverse`、`citation_select`、`citation_bibliography` | 模擬 SyncTeX 応答の該当行、2 番目の引用候補、文献キーに対応する根拠の行 |
| `supplements_open`、`supplements_return`、`supplements_link`、`supplements_toggle` | 手元の資料の描画、別ページからのしおり復帰、保存された図のラベル・リンク・解説対象 |
| `chat_archive`、`chat_followup`、`work_result`、`github_issues` | 一時 DB に記録されたアーカイブ対象の会話 ID、変更前の依頼と未反映の入力、模擬結果の本文と紐付け済み課題 |
| `editor_save_all`、`editor_save_environment`、`editor_replace_all` | 対象ファイルを示す承認待ち。保存・置換の成功には数えない |

ほかに `editor_replace`、`editor_save`、`editor_undo`、`editor_redo` も承認待ちまで。確認後の変更、実サービスとの通信、OS の選択結果は検査しない。履歴と資料検索の続行は末尾での拒否も検査する。

## 追加の操作と制限

- `tab_move` の位置は固定区分ごとに 1 から数える。順序はその窓で再取得後も維持する。終了時の保存や別の窓への反映は行わない。
- `files_preview` は一覧内のファイルと同じ場所の解説を開く。プレビューが変わるとハンドルが変わる。読解中は `reading_text` と `reading_rect` で範囲を選ぶ。選択や注釈は MCP 応答に含めない。
- `yumark_toggle`、`yumark_page`、`yumark_zoom` は [組版環境](yumark.md) を使う。TeX の出力は一覧では `files_output_pdf`、編集中は `tex_output_pdf`。候補の重複や欠落は画面で扱う。
- 研究の机で `research_group_create`、`research_step` も使用可能。`plan_open` はグループごとの計画を開き、新規なら目標入力、既存なら概要から始める。同じ投稿が開いたページの操作だけを続けられる。入力中は通常操作に対する blocked が真でも、対応する計画操作を受け付ける。
- 目標・工程・役割・資料・依存関係・仕事・教科書・引用・取込・実行準備の各操作は [対応表](mcp-matrix.md) の plan 系と [索引](mcp-surfaces.md) の Page、Action、Check を参照。`plan_field` は空欄に限る。削除・検収・依頼・実行の確認はそれぞれの画面で本人が行う。実行の中断、再試行、承認、採用、書き出しに代わる操作はない。
- 手動のままの独立操作には、原稿のコメントや図の編集、読者向け比較、出典シート、外部ブラウザーや OS の操作がある。近接するボタンを同じ入口として索引に載せた場合も、個別の効果は対応表の範囲に限る。

## 本人の判断・手動操作

| 操作 | 入口 | 本人が操作する部分・条件 |
|---|---|---|
| 未保存タブを閉じる判断 | tab_close | 保存・破棄・キャンセルの選択 |
| 送信元タブを閉じる | ui_state | 投稿の接続を維持するため拒否 |
| 読解タブを閉じる | tab_close | 入力や処理が残る場合は拒否。保存・破棄は本人 |
| ファイルの新規作成確定 | file_create_dialog | 名前入力と作成 |
| 文書移動・名前変更の確定 | tab_rename | 移動先指定、競合時の判断 |
| 参照フォルダ登録 | folder_add_dialog | 範囲と対象の決定 |
| 旧文書の移行 | file_picker | 移行先の確認 |
| 保存競合時の上書き | editor_compare | 保存版と下書きの取捨選択 |
| 復旧用コピーを保存 | editor_compare | コピー先の決定 |
| クリップボードから貼付 | editor_replace | OS のクリップボードへのアクセス |
| 引用キー挿入 | citation_select | 本文変更の確定 |
| 文書への依頼投稿 | editor_source | 依頼文と送信先の確定 |
| 編集提案の採否 | document_compare | 本文への反映・棄却 |
| 注釈の保存 | annotation_edit / annotation_draft | 内容の確定 |
| マーカーの削除 | annotation_jump | 保存済みデータの破棄 |
| 補足資料の URL 登録 | supplements_add_dialog | URL 入力・登録 |
| 補足資料の取得 | supplements_review | 権利を確認して取得 |
| 補足資料の取込 | supplements_import | ローカルファイルの選択 |
| 補足資料を削除 | supplements_list | 保存物の破棄 |
| 資料の関連付け解除 | supplements_links | リンクの削除 |
| スライド編集の確定 | slides_text / slides_change | 下書きの反映 |
| スライド編集を破棄 | slides_edit | 下書きの取消 |
| スライドに貼付 | slides_edit | クリップボード利用 |
| 要素を削除 | slides_select | 保存物の変更 |
| スライドを削除 | slides_goto | デッキから除去 |
| スライドを書き出す | slides_review | 背景取扱いと出力先の決定 |
| 問いを投稿 | research_preview | 投稿内容の確定 |
| 研究ノートを割り当てる | research_note | 送信先会話の選択 |
| 研究ノートを破棄 | research_note | ローカルデータ削除 |
| 休憩室から送信 | research_quote | 内容と宛先を確定 |
| 研究グループの解散 | research_dissolve_review | 確認後に配置を変更 |
| メモ名の変更確定 | tab_rename | 先頭行の置換 |
| 会話の名前変更確定 | tab_rename | 新しい名前を保存 |
| チャットの送信 | chat_draft | 送信先と内容の確定 |
| 再生成 | tab_focus | 直前の応答を作り直す |
| 応答の停止 | tab_focus | 現在の投稿を中断 |
| 添付ファイルの決定 | chat_attachment_dialog | パスと転送範囲の決定 |
| 添付物の削除 | inbox_open | 保存したファイルの削除 |
| 受付の承認・拒否 | 既存の承認カード | 承認要求に回答 |
| 作業役の承認・拒否 | 既存の承認カード | ネイティブ承認に回答 |
| GitHub の認証状態確認 | github_report_dialog | 選択アカウントの確認 |
| GitHub の報告作成 | github_report_dialog | 送信内容の確定 |
| GitHub の課題を紐付け | github_issues | 参照先を登録 |
| GitHub の紐付け解除 | github_issues | 関連付けの削除 |
| GitHub の課題に返信 | github_issues | 返信の送信 |
| GitHub 受付設定 | 既存の連携画面 | 対象とアカウントの設定 |
| GitHub の課題を転送 | github_issues | 外部内容の取込 |
| GitHub のコメント転送 | inbox_open | 外部内容の取込 |
| GitHub でリポジトリを開く | history_open | 外部ブラウザの起動 |
| 接続先の追加確定 | connection_dialog | 接続情報の入力と保存 |
| 接続先の切替 | menu_connection | 保存済み接続を選択 |
| クライアント鍵の送信 | menu_connection | 登録先を確認 |
| 環境の追加 | settings_open | 環境とアクセス範囲の設定 |
| 既定権限の変更 | settings_open | 権限設定 |
| 会話別の権限変更 | チャット設定 | 権限設定 |
| 役割別モデルの変更 | settings_open | モデルと推論設定の保存 |
| 会話別モデルの変更 | チャット設定 | モデルと推論設定の保存 |
| 並行作業数を変更 | settings_open | 実行枠の変更 |
| コンテキスト圧縮 | チャット設定 | 履歴の再構成 |
| バックエンド再接続 | チャット設定 | 接続方式の選択 |
| 更新データを取得 | update_review | 更新の開始 |
| 更新を適用して再起動 | update_review | 未保存内容を確認し再起動 |
| 開発版の配布切替 | menu_developer | 配布対象を決定 |
