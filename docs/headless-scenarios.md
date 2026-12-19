# ヘッドレス撮影のシナリオ一覧

[撮影手順と JSON の書き方](headless.md) · [検証の選択](../scripts/shot-scenario.py) · [GPUI の操作と検査](../crates/fuzukue/src/client/shot.rs)

## Dev に移した 59 件

移行前の `c8d97070d` では、`tests/shots` の 121 件すべてを旧クライアントの `src/shot.rs` が再生していました。うち 102 件に WebSocket 用の `connect` ステップがあり、残る 19 件は明示的に接続する手順を含みませんでした。Dev の撮影は `--fuzukue-client` などの引数と環境変数を使う別の経路でした。

表の各行は、現在のクライアントで確認できる範囲を示します。旧画面のボタン、座標、通信イベントや画像名がそのまま残るとは限りません。例えば、旧版の論文カードへの移動は現在の TeX 原稿と資料ペインで、スレッドの操作は会話タブで確認します。各 JSON には保存する画像名があります。

| シナリオ | 検証 | 現行画面での確認内容 |
|---|---|---|
| [activity-crowded](../tests/shots/activity-crowded.json) | followups | 同時進行の作業、承認待ちと追加の指示 |
| [agent-models](../tests/shots/agent-models.json) | client | 全体と会話の役割別モデル選択 |
| [agents](../tests/shots/agents.json) | client | 進行中の作業と作業役の詳細、結果 |
| [approval-command](../tests/shots/approval-command.json) | client | 作業役の実行承認と拒否後の表示 |
| [chat-history-paging](../tests/shots/chat-history-paging.json) | client | 上キーで履歴をスクロールし、古いページを取得した後の位置を検査 |
| [chat-live](../tests/shots/chat-live.json) | client | 返信開始、ストリーミング、作業役の経過と完了 |
| [chat-replay-load](../tests/shots/chat-replay-load.json) | tabs | サーバーから会話を復元してタブを再読込 |
| [chat-scroll-growth](../tests/shots/chat-scroll-growth.json) | history | 5,000 行の会話で末尾追従と履歴閲覧中の位置を検査 |
| [chat](../tests/shots/chat.json) | chat | 下書きを残したまま承認を拒否。明暗両方の表示を確認 |
| [chatlinks-missing](../tests/shots/chatlinks-missing.json) | links | リンク先がない場合と未対応のリンクの通知 |
| [chatlinks](../tests/shots/chatlinks.json) | links | 送信と返信のリンク、折り返し、履歴から開いた文書と画像 |
| [clipboard-attachment](../tests/shots/clipboard-attachment.json) | attachments | クリップボードの画像を送信し再接続して確認 |
| [codex-partner](../tests/shots/codex-partner.json) | attachments | 会話のモデルを変更して次のターンの実行結果を確認 |
| [composer-context](../tests/shots/composer-context.json) | context | 使用率と手動圧縮メニュー、狭い画面での進捗 |
| [composer-markdown](../tests/shots/composer-markdown.json) | markdown | 入力欄の Markdown 装飾、カーソル位置、コードと日本語 |
| [composer](../tests/shots/composer.json) | chat、client | 入力欄の空の状態、複数行の下書きと承認中の表示 |
| [distribution](../tests/shots/distribution.json) | client-update | クライアントへの配信通知、保留とエラー |
| [editor](../tests/shots/editor.json) | editor | Rust ソースを直接開き、Markdown のソースを編集して保存 |
| [file-affordances](../tests/shots/file-affordances.json) | tree | サーバーのファイル一覧でファイル操作メニューを表示 |
| [file-browser-tree](../tests/shots/file-browser-tree.json) | tree | サーバーのツリーで入れ子のフォルダーを展開し、幅を変更 |
| [folder-actions](../tests/shots/folder-actions.json) | folder-actions | フォルダーを開き、重複名を修正してファイルを新規作成 |
| [github-report](../tests/shots/github-report.json) | client | アカウントメニューと報告の編集画面。送信は行わない |
| [i18n-en](../tests/shots/i18n-en.json) | client | 英語でメニュー、設定、会話と承認を表示 |
| [issue-intake](../tests/shots/issue-intake.json) | client | Issue の受信設定、受信箱、転送前の確認 |
| [issue-threads](../tests/shots/issue-threads.json) | client | 会話に紐づいた Issue の詳細と返信欄 |
| [manuscript-math-selection](../tests/shots/manuscript-math-selection.json) | editor | TeX 原稿で数式のドラッグ選択、コピーと編集を検査 |
| [manuscript-comments](../tests/shots/manuscript-comments.json) | manuscript-comments | TeX の引用、下書きと一括送信、ラウンジへの保存、未保存の引用への同意、AI への 1 件送信と余白の結果、原稿への復帰 |
| [materials-folder-tree](../tests/shots/materials-folder-tree.json) | tree、editor | フォルダー内を移動して資料の PDF と文書を開く |
| [math-select](../tests/shots/math-select.json) | editor | 数式の範囲選択と TeX のコピー |
| [memos](../tests/shots/memos.json) | client、tabs | メモの自動保存と切断後の復元 |
| [menu-tex](../tests/shots/menu-tex.json) | folder-actions | ファイルメニューから階層をたどって TeX を開く |
| [notifications](../tests/shots/notifications.json) | client | 通知音の設定とテスト |
| [open-document](../tests/shots/open-document.json) | tabs | 会話から生成文書を開き、本文を表示する |
| [open-file](../tests/shots/open-file.json) | folder-actions | ファイルメニューと Ctrl+O から階層をたどって文書を開く |
| [open-paper](../tests/shots/open-paper.json) | editor | ファイル一覧から論文原稿を開き、PDF を並べる |
| [paper](../tests/shots/paper.json) | editor | TeX の複数ファイルを読み、節番号、数式と PDF を確認 |
| [question-card](../tests/shots/question-card.json) | client | 質問の回答待ち、回答後の結果と取り消しを検査 |
| [reply-flowchart](../tests/shots/reply-flowchart.json) | diagrams | 返信のストリーミング中と完了後のフローチャート |
| [right-pane-resize](../tests/shots/right-pane-resize.json) | client | 右ペインの幅変更を検査し、広い画面と狭い画面で進捗を表示 |
| [roles](../tests/shots/roles.json) | client | 役割別モデルと作業役への委譲、最終報告 |
| [save-conflict](../tests/shots/save-conflict.json) | editor | 原稿と子ファイルの外部変更、差分と下書きコピーを確認 |
| [selection-region](../tests/shots/selection-region.json) | markdown | チャットの複数の発言をドラッグ選択してコピー |
| [self-update](../tests/shots/self-update.json) | update | Dev の更新通知、保留、ビルド、失敗、切り戻しを模擬 |
| [sidebar-materials-layout](../tests/shots/sidebar-materials-layout.json) | tabs | 文書とメモのタブの選択、ピン留め、英語と日本語の行表示 |
| [sidebar-row-interactions](../tests/shots/sidebar-row-interactions.json) | tabs | 選択とホバー、タッチメニュー、ピン留めと解除 |
| [sidebar](../tests/shots/sidebar.json) | sidebar | ラウンジとの往復、作業タブの件数と復元、長い名前の混在表示、ピン留め、明暗表示とマウス・タッチでの幅変更 |
| [sudare-editor](../tests/shots/sudare-editor.json) | editor | 数式を TeX に切り替えて編集し、組版と保存を確認 |
| [sudare-japanese-editor](../tests/shots/sudare-japanese-editor.json) | japanese | 数式に日本語を含む分数を挿入し、取り消し、やり直し、組版を確認 |
| [sudare-markdown-step4](../tests/shots/sudare-markdown-step4.json) | markdown | Markdown の装飾記号とカーソル、リンクを含む入力を確認 |
| [sudare-structural-edit](../tests/shots/sudare-structural-edit.json) | matrix | 数式を選択し、行列への置換、組版と保存を検査 |
| [thread-info](../tests/shots/thread-info.json) | context | 会話の使用率、圧縮中、失敗、再計測待ち |
| [thread-menu](../tests/shots/thread-menu.json) | tabs | 会話タブのメニュー、改名とピン留め |
| [thread-navigation](../tests/shots/thread-navigation.json) | client | 上下キーによる会話履歴の移動と入力フォーカス |
| [thread-switch](../tests/shots/thread-switch.json) | client | 会話の切り替えと履歴表示 |
| [title-bar](../tests/shots/title-bar.json) | client | タイトルバー、追加メニューとサイドバー切り替え |
| [usage](../tests/shots/usage.json) | client | タイトルバーの利用枠と詳細を英語と日本語で表示 |
| [workspace-file-opening](../tests/shots/workspace-file-opening.json) | files | メイン、右ペインの一覧とファイルプレビュー |
| [workspace-media-capture](../tests/shots/workspace-media-capture.json) | links、editor | チャットからの画像プレビュー、文書、画像と PDF タブ |
| [workspace-sidebar](../tests/shots/workspace-sidebar.json) | sidebar | サイドバーの幅、タブ行のホバー、折りたたみ |
| [xml-components](../tests/shots/xml-components.json) | diagrams | チャットで対応する XML の図を受信中と描画後に確認 |

## 新しく JSON から実行できる検証

[citations](../tests/shots/citations.json) では、Dev エディターの引用検索、挿入、診断、文献、引用箇所への移動を検査します。「要確認」で別の出典からの反証、教材の抜粋、保存済みの実行記録を表示し、反証の版が変わると手法カードへの移動を止めることも確かめます。

[user-markdown](../tests/shots/user-markdown.json) では、送信直後と狭い画面での履歴復元後に、利用者の発言の Markdown 表示と、原文・コードのコピーを検査します。

## 旧版専用のため削除した 62 件

ファイル名から `.json` を省略しています。これらの画面の一部で使われた共通操作は、上の表にある会話、ファイル、原稿などの検証にも含まれます。

| 旧版にだけある検証対象 | シナリオ |
|---|---|
| 配色プリセット、専用の表の色見本 | `appearance-presets`、`chat-presets`、`table-colors`、`theme-presets-expanded` |
| 一括承認ドック、期限別の固定表示、要対応の専用リスト | `approval-dock`、`approval-dock-pinned`、`sidebar-needs-response` |
| ブランチ差分の確認、ステージングとコミット、Lean の命題の差分 | `branch-review`、`git`、`lean-statement-review` |
| カード単体の編集・ビルド・履歴、カードからソースへの移動 | `card-edit`、`card-markdown`、`card-tex-edit`、`change-history`、`sudare-paper-tex-route` |
| デッキ、探索ツリー、台帳、資料庫、記号辞書、翻訳の追跡 | `deck-overview`、`exploration`、`ledger`、`library`、`symbols`、`translation-drift` |
| カードへのコメント、サイドスレッド、数式から引用付き下書きの作成 | `comment-side-thread`、`math-quote`、`paper-comment` |
| 自動査読、指摘台帳、返答書の UI | `consistency-review`、`review-agents`、`review-findings`、`review-reports` |
| まとめてビルドした結果と PDF 上のカード編集ポップアップ | `paper-batch-failure`、`pdf-popup` |
| ソースカードへの切り替えと測定、Lean の文書表示、LSP、テスト実行パネル | `source-cards`、`source-cards-large`、`literate-lean`、`lsp`、`tests` |
| 旧チャット内での数式部分選択とカード用 Markdown エディターの数式フォールバック | `sudare-chat`、`sudare-editor-fallback` |
| フォルダーへのチャットリンク、フォルダーのドロップと一時的なアクセス権 | `chatlinks-folder`、`folder-drop`、`folder-grants` |
| デスクトップの撮影ボタン、ツール結果画像の拡大、汎用 XML 入力部品と見本帳 | `client-screenshot`、`tool-image`、`reply-interactions`、`ui-kit` |
| 入力欄での箇条書き自動継続、永続送信箱、再生成ボタン、スラッシュメニュー | `composer-assist`、`durable-prompt`、`rewrite`、`slash-commands` |
| 引き継ぎ、計画、会話の目標ツールチップ、スキル設定、段階別の統計 | `handoff`、`planner`、`tooltip`、`skills`、`tiers` |
| 使用量の推定値、予測不能と取得エラーの詳細 | `usage-approximate`、`usage-status` |
| 拡張機能、サーバー停止の強制確認、ゴミ箱、研究 Issue の作業場 | `extensions`、`safe-close`、`trash`、`workshop` |
| 旧ワークスペース切り替え、Inbox 間の依頼、自動振り分け提案 | `workspaces`、`workspace-requests`、`routing` |

## 集計の範囲

- `approval-matrix.json` は承認テストの入力データで、撮影用の手順を含みません。`tests/shots/fixtures/` に移しました。
- 旧クライアント専用のテストと入力データはクライアントの廃止に伴い削除しました。
- [過去の SudaRe 調査](sudare-routes-evidence/report.md)に付属する 6 件は当時のリビジョンの記録です。また、旧ソースエディターの表示時間を測る `scripts/benchmark-sudare-editor.sh` は実行時に旧版専用のステップを生成していたため、撮影経路とともに廃止しました。
