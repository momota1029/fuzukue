# Linux で fuzukue-client の画面を確認する

`scripts/shot.sh` は Linux の仮想 X11 ディスプレイ（Xvfb）で実際の GPUI クライアントを操作します。WSL でも Windows のデスクトップにウィンドウは出ません。撮影には Linux 版の `fuzukue-client` と `fuzukue-server` を使います。両者はループバック TCP 上で 1 行 1 件の JSON を交換します。

## 実行方法

リポジトリのルートで実行します。[シナリオ一覧](headless-scenarios.md)に各画面の検証内容と旧版からの移行範囲をまとめました。

```sh
scripts/shot.sh --check-deps
scripts/shot.sh tests/shots/chat.json
scripts/shot.sh tests/shots/file-browser-tree.json
scripts/shot.sh tests/shots/files-reading.json
scripts/shot.sh tests/shots/tex-pdf.json
scripts/shot.sh tests/shots/open-document.json
scripts/shot.sh tests/shots/citations.json
scripts/shot.sh tests/shots/sidebar.json
scripts/shot.sh tests/shots/self-update.json
FUZUKUE_HARNESS_LANG=ja scripts/shot.sh tests/shots/chat.json /tmp/chat-ja
scripts/shot.sh --all /tmp/lab-shots
```

出力先の既定値は `${TMPDIR:-/tmp}/lab-shots/<シナリオ名>/` です。`--all` では指定したディレクトリの下にシナリオごとのディレクトリを作ります。共通する検証は言語ごとに一度だけ実行します。成功した PNG のパスを標準出力へ、ビルドや検証のログを標準エラーへ出力します。途中で失敗しても、完了した検証の画像は残ります。UI 変更の報告には PNG のパスを添えてください。

`scripts/shot.sh --scenario tests/shots/chat.json` と従来の `scripts/shot.sh examples/lab tests/shots/chat.json` も使用できます。従来の第 1 引数は元のプロジェクトへの出力を防ぐためだけに参照します。画面の内容は各検証が用意した架空のファイルと会話から決まります。旧版の `--git`、`--workshop`、`--workspace`、`--url` と WebSocket 用のステップは廃止しました。

撮影ごとに専用のホーム、設定、状態、文書ディレクトリと動的なポートを使います。通常はサーバーに一時 JSON のパスを渡してフィクスチャを起動します。画像添付ではテスト用の応答役を備えた通常のサービス、フォルダー操作では一時的な Toryo も起動します。実際のプロバイダー、GitHub、常用の Dev 環境は使いません。ビルドには `scripts/worker-cargo.sh` を使い、`FUZUKUE_WORKER_TARGET_DIR` または `CARGO_TARGET_DIR` で保存先を指定できます。容量の小さい一時ファイルシステムは避けてください。

## 受付 MCP からの画面操作

一時的な Toryo、模擬の受付、サーバーと実クライアントで [画面操作](mcp-actions.md) を検証します。通常のフォルダー操作の検証とは別に、次の環境変数をこのコマンドだけに設定します。

```sh
FUZUKUE_SHOT_MCP=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-folder-actions /tmp/desk-ui
FUZUKUE_SHOT_MCP=1 FUZUKUE_SHOT_MCP_AUDIT=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-folder-actions /tmp/desk-ui/audit
```

`mcp-open-file.png` でソース、画像、PDF、.yu の各タブが一つずつ開き、.yu の「星の色」が選択されてタブが固定された状態を確認します。受付役が実際の MCP エンドポイントを呼び出し、再試行、ペインの状態、一覧の選択と並べ替え、タブ復元後の旧ハンドル拒否、範囲外、送信元の保護も検査します。

[Yumark の設定](yumark.md) で `FUZUKUE_YUMARK_CANVAS` を指定した場合はページの描画・ページ指定・倍率切替も検査します。未指定時は組版環境がない場合の診断も受け付けます。`mcp-tex-output.png` では子ファイルを含む TeX 原稿と描画済みの出力 PDF、`mcp-draft.png` では未送信の追記、`mcp-plan.png` では上書きを拒否した目標欄を確認します。

どちらの撮影でも `ui-actions.log` に操作名と応答区分だけを残します。2 番目のコマンドは別の一時環境で次の検査を行い、`audit/` に画像とログを保存します。受付と画面側が各場面で待ち合わせ、次の操作に進む前に状態を検査します。

- 横断検索の移動先、アーカイブした会話の ID、履歴の件数と末尾、模擬 GitHub 課題の表示（`mcp-issues.png`）、目次から移動した PDF のページ（`mcp-outline.png`）を確認します。
- 引用候補（`mcp-citation.png`）、引用文献（`mcp-bibliography.png`）、模擬 SyncTeX 応答による PDF とソースの移動（`mcp-forward.png`、`mcp-inverse.png`）、会話の再接続、保存競合の差分（`mcp-conflict.png`）、編集提案の比較を検査します。編集を採用したり引用を挿入したりしません。
- 補足資料の関連付け、解説対象の保存、ローカル資料の表示（`mcp-supplement.png`）、しおりへの復帰を検査します。外部資料の取得や OS のファイル選択は確定しません。
- 模擬の仕事、結果（`mcp-result.png`）、後続依頼の変更案（`mcp-followup.png`）、問いのプレビュー（`mcp-research_preview.png`）、保存済みの計画を使います。実行準備（`mcp-plan_prepare.png`）と引用を含む原稿（`mcp-plan_cite.png`）は送信前に検査します。ページ検索の続行には模擬の抽出結果を使います。

承認を要する編集操作を含む実行方法は [テスト手順](testing.md#受付の-mcp) を参照してください。各承認画面は `<操作名>/mcp-<操作名>.png` に保存します。本人への確認で止め、承認・拒否のどちらも送らず、その一時環境を終了します。OS 通知の到着と OS 標準の選択画面の内容はこの検査の対象外です。

既定プロジェクトのない環境、旧プレビューのハンドル、解説と注釈、スライド、補足資料、研究の問いも一時データで検査します。ダイアログ中の拒否検査は投稿ごとの上限を守るために分割します。ログの ok は受領、blocked は拒否検査、rejected は範囲外や読込中などの不受理を示します。実行時に使用した引数や本文は操作ログに書きません。

## ひと息の会話と送信確認

通常の会話では下記の `--development-chat` で、作業中の小さな発見、カップからの引用、完了通知、同じ会話での次の依頼を再現します。`chat-break-{light,dark,narrow-light,narrow-dark}.png` は引用を含む下書き、`chat-result*.png` は報告後、`chat-resumed*.png` は依頼後の画面です。

`bash scripts/test-take-a-break.sh <出力先>` はラウンジ、会話、翻訳の回帰テストに続けて日本語と英語で撮影します。撮影だけなら `FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --take-a-break <出力先>/ja` と、言語と出力先を en にしたコマンドを使います。

架空の Yulang で検証途中の報告を開き、抜粋を編集し、受付直前の切断と受付直後の応答消失を再現します。mm-CLT には気づきだけを送ります。会話を切り替えて下書きと続きの送信を確認します。返信は撮影用の固定文です。各言語で `break-{yulang,insight}-{light,dark,narrow-light,narrow-dark}.png` の進捗、抜粋、返信、送信先を見比べます。

## 個別の検証を直接実行する

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --development-chat <出力先>` は通常の開発チャットだけを使います。英語版は `en` を指定し、別の出力先を使います。架空の名前解決の例で、修正前に失敗し修正後に成功するテストを実行してから、窓口と作業役の応答を再現します。出力した `resolver-before.log`、`resolver.log`、`resolve.rs` と、各幅の `chat-ready`、`chat-discussion`、`chat-result`、`chat-continued` を照合できます。意図の判断と委任の選択は台本です。[検査の範囲](thread-todos-acceptance.md)も参照してください。

### ラウンジとデスクトップの往復

共有ビルドで `bash scripts/test-desk-surfaces.sh after <出力先>` を実行します。日英の画面を撮影し、続けてタブ・会話履歴・設定・ファイル一覧・翻訳のテストと、原稿や PDF を開く `--workspace-navigation` を実行します。データは撮影用の会話、文書、設定に限定します。接続先は使い捨てのループバックサーバーです。

画面だけを比較するときは、変更前のソースに撮影用の `crates/fuzukue/src/client/shot.rs` と `shot/desktop.rs` だけを重ね、次のコマンドの `after` を 2 か所とも `before` に変更します。変更後はそのまま実行します。

```sh
for lang in ja en; do
    FUZUKUE_HARNESS_LANG=$lang FUZUKUE_SHOT_FILES=1 FUZUKUE_SHOT_DESKTOP=after \
        bash scripts/shot.sh --fuzukue-client "target/desktop/after/$lang"
done
```

各言語の `workspace-{menu,chat,scope,settings,search,empty,error,roots,listing}[-narrow]-{light,dark}.png` で、1280 px と 420 px の表示を見比べます。［＋］と会話設定はタップ、検索は Ctrl+K、ファイル選択は矢印と Enter を使います。エラー画面は検索の取得失敗をメモリ上で再現したものです。変更後は［更新］、Esc、［戻る］で入力先と未送信の文章を照合します。ラウンジを経由したファイル一覧への復帰では、同じタブの選択・並べ替え・スクロール位置を照合します。

変更後の `workspace-folder-{empty,error}[-narrow]-{light,dark}.png` は、空のフォルダーと存在しないパスを使います。［戻る］で元の一覧に戻れることも検査します。`workspace-chats.png` で同名の会話を区別し、↑／↓ と Enter で元の会話を開きます。`workspace-reading.png` は読み位置の検査開始時です。撮影用にメモリ上で会話履歴を作り、設定を閉じた後と、先頭に20件多い履歴で同じタブを選び直した後で、画面上端のメッセージと行内の位置を照合します。実際のタブ移動と原稿・PDF の検査には別途 `--workspace-navigation` を使います。

### ワークスペースのフォルダーと接続先

`bash scripts/test-workspace-entry.sh <出力先>` はフォルダー選択、接続先、タブ、翻訳、参考資料の保存の回帰テストと日英の撮影を行います。撮影だけなら次の 2 本を使います。英語では両方の `ja` を `en` に変えます。比較前と比較後で出力先を分けてください。

```sh
FUZUKUE_HARNESS_LANG=ja FUZUKUE_SHOT_WORKSPACE_ENTRY=1 bash scripts/shot.sh --fuzukue-client-folder-actions target/entry-shots/ja
FUZUKUE_HARNESS_LANG=ja FUZUKUE_SHOT_CONNECTION_PICKER=1 bash scripts/shot.sh --fuzukue-client target/entry-shots/ja
```

一時的な Toryo に 2 件のプロジェクトを登録し、別々の `Notes` と書きかけのチャットを行き来します。［＋］、ファイルメニュー、参考資料、キーボード、タップから追加し、中止、誤ったパス、重複、保存結果、タブの再利用、フォーカスの復帰を確認します。接続先の入力エラーと中止で設定が変わらず、同じアドレスの再保存で名前だけが変わることを確認します。切り替えには一時プロファイルとループバック中継だけを使い、下書きの注意表示、接続失敗、元のサーバーへの復帰を検査します。

各言語の `workspace-{plus,add,target,error,duplicate,saved,folders,open,switch,server,connections,desk}[-narrow]-{light,dark}.png` は 1280 px と 420 px（`-narrow`）です。表示中の作業、環境名、保存するパス、ボタンが重ならないことを見比べます。

### タブとラウンジの切り替え

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh tests/shots/sidebar.json <出力先>` で、長い名前の会話・メモ・文書・フォルダーを並べます。`sidebar-mixed.png` と `sidebar-mixed-narrow.png` でアイコン、名前、未送信の印、操作ボタンを、`sidebar-lounge.png` と `sidebar-lounge-narrow.png` で画面上部の選択とタブ数を比較します。幅は 1280 px と 420 px です。狭い画面では Ctrl+B で縦タブを重ねて表示し、Esc、外側のタップ、タブやラウンジの選択で閉じることを確認します。タブが 0 件のとき、ラウンジから下書きに戻るとき、最後のタブを閉じて復元するときの動作も検査します。

`bash scripts/test-workspace-navigation.sh <出力先>` でタブ、ラウンジ、ファイル一覧、翻訳の回帰テストと英日両方の撮影を実行します。撮影だけなら `FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --workspace-navigation <出力先>` を使います。英語版は `en` を指定します。別々の出力先を使ってください。

撮影後、同じ一時ディレクトリの架空の Yulang プロジェクトで `cargo test --offline` を実行します。名前解決のテスト 1 本で深さ 0〜17 の 18 通りを確かめます。画面上の作業報告には固定データを使い、テストはそれとは別に実行します。

架空の Yulang と mm-CLT で確認作業を二つ進めながら、仕様書・ソース・テスト、TeX と PDF、同名の章原稿を切り替えます。`nav-before`、`nav-persistent`、`nav-hidden`、`nav-switcher`、`nav-home`、再起動後の `nav-cold` は 1280 px と 420 px（`-narrow`）で撮影します。`nav-persistent` では 1080 px、980 px、870 px で検索ボタンとウィンドウの移動領域も確認します。`nav-left.png` と `nav-right.png` は同時に開いた二つのウィンドウです。

同じ `--workspace-navigation` で、依存関係のある教科書の 2 節を書きます。第 2 節を編集中に Ctrl+Tab で未保存の章へ移り、2 件の報告を受けてから入力に戻ります。`nav-writing`、`nav-evidence-{0,1}`、`nav-source-{0,1}` で下書き、根拠、保存版の選択範囲を照合します。章を保存してクライアントを終了し、同じ一時サーバーとプロファイルで新しいプロセスを起動します。`nav-revise` で差し戻し理由、`nav-corrected` で修正文と 2 件の引用、`nav-finished` で 2 節の合格を確認します。各画面に通常幅と `-narrow` があります。寸法は `navigation.tsv`、操作数と復帰を検査した件数は `routes.tsv`、完了時のフォーカスとダイアログの検査結果は `interruptions.tsv` に出力します。[比較条件と結果](workspace-navigation.md)も参照してください。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --research-desk-home <出力先>` は、会話のないラウンジで、撮影用に作った Yulang のリポジトリ、mm-CLT の資料、書籍の原稿を使います。4 回の起動で、Rust と TeX の未保存の編集、ピンの順序と解除、参照先の消失、メモとスライドへの復帰を検査します。Rust、Markdown の仕様書、Lean の証明、別フォルダーにある同名のテスト記録と研究ノートを行き来し、各ファイルの行位置、ノートの閲覧位置、TeX のカーソル、PDF のページとスクロール位置を照合します。Rust を開いている間に PDF を 2 回差し替え、履歴が変わらず、再度開いた PDF に旧版の位置が適用されないことも検査します。書籍では、別々のフォルダーにある同名の章を編集し、参考 PDF を開いても未保存の原稿が残ること、両方を保存して閉じた後、再起動して各章の 5 行目と 9 行目、PDF の 2 ページ目に戻れることを検査します。`desk-empty`、`desk-home`、`desk-projects`、`desk-book` のライト・ダーク各 2 枚（1280 px、420 px）と `desk-rebuilt-pdf.png`、`desk-missing.png` を確認してください。英語版は `FUZUKUE_HARNESS_LANG=en` で撮影します。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --research-desk-groups <出力先>` は、架空の資料だけを使い、空のラウンジで Yulang と mm-CLT を作ります。ファイル一覧からの配置、2 会話の進捗と成果、グループ切り替え、タッチとキーボードでの移動を検査します。新着前後の `desk-active` と `desk-updated`、再起動前後の `desk-day` と `desk-return` を比較します。各組にライトとダークがあり、1280 px は両方、420 px は `-narrow` が Yulang、`-narrow-research` が mm-CLT です。ソース、Lean、仕様書、テスト、原稿、別のノート、PDF の再開位置と、問い、成果、グループ解散後のメモを検査します。英語版は `FUZUKUE_HARNESS_LANG=en` を指定します。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --research-desk-book <出力先>` は、他のシナリオとは別の空のラウンジで、架空の本の目次案、同名の章原稿 2 件、共通の参考 PDF と観測記録、未送信の問いを一つのグループに並べます。全ファイルを閉じて再起動し、グループの順序、第 2 章の 9 行目、PDF の 2 ページ目（130%）、第 1 章の 5 行目、目次案と記録の位置、問いの本文を照合します。会話は作りません。`book-day` と `book-return` のライト・ダーク（1280 px と 420 px）、および `-outline`、`-first`、`-second`、`-reference`、`-readings` の各画像を比較します。英語版は `FUZUKUE_HARNESS_LANG=en` を指定します。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --research-desk-plan <出力先>` は同じ架空の本で、会話なしでの計画作成、テキストと PDF の版、工程の編集と依存、レビュー待ちでの再起動と合格後の再開を検査します。英語版は `FUZUKUE_HARNESS_LANG=en` を指定します。`plan-day.png` と `plan-return.png`（1280 px）、`plan-day-narrow.png` と `plan-return-narrow.png`（420 px）を比較します。`plan-edit.png` と `plan-review.png` は工程と判定の入力欄です。

同じシナリオの終盤で［教科書］を開き、計画を重い作業、執筆を一括作業に設定します。朝夕の測定記録から第 3 行を引用し、仮説を加えて保存します。依頼のプレビューで担当、読者、版、引用記号と編集した下書きを照合し、送信せずにレビューに回します。`textbook-brief.png`、`textbook-draft.png`、`textbook-review.png`（1280 px）と各 `-narrow.png`（420 px）で、前提の不足、仮説、引用先を確認します。言語別に出力先を分けます。

再開の検査後にだけ、専用サーバーの架空の会話で計画案を依頼します。`plan-request.png` と `plan-send.png` で宛先と本文を確認します。送信前は投稿 0 件、応答消失から復帰した後は 1 件です。固定の返信を編集し、`plan-reply.png` で取り込み前の案を確認します。実際の AI には接続しません。続けて［会話の TODO から］で既存の項目を選び、題名と仕様を引き継いだ工程を追加します。元の TODO と投稿数が変わらないことも検査します。選択画面は `plan-todo.png`（1280 px）と `plan-todo-narrow.png`（420 px）、編集画面は `plan-todo-edit.png` と `plan-todo-edit-narrow.png` です。最後に架空の観測記録を変更し、`plan-changed.png` で承認と合格が取り消されたことを確認します。

同じ検証で Poppler の `pdftotext` を使います。同名の 2 件を検索し、画像だけのページと 18 ページ目の文字を区別する画面が `textbook-pdf-sources.png` です。架空の PDF の 2 ページ目を手動で選んだ下書きが `textbook-pdf-draft.png`、レビューが `textbook-pdf-review.png` です。3 回目の起動後、引用から 2 ページ目に戻る画面を `textbook-pdf-page.png`、元の PDF の版を変えて再表示を拒否する画面を `textbook-pdf-changed.png` に保存します。各画像の `-narrow.png` も確認します。

同じ `--research-desk-plan` で、承認後の［工程を依頼］からメモへの採用まで検証します。`plan-dispatch.png`、`plan-dispatch-narrow.png` で会話、作業先、引用行と実際の依頼文を比較します。最初の受付応答を失っても2件だけが並行して進み、3件目は一時停止後に中止されます。`plan-progress.png`、`plan-workers.png`、`plan-result.png`、`plan-result-narrow.png`、`plan-adopted.png` で進捗、照合した成果、差分、採用を確認します。架空の会話と資料、実際の受付トランザクション、固定の作業報告を使い、外部 AI には接続しません。

`plan-progress.png` と `plan-idle.png` は、進捗が変わらないときの自動照合の前後です。照合中にも操作できること、計画の版と［工程を中止］［送信を再開］の位置が変わらないことを検査します。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --research-desk-proof <出力先>` で証明中の式 (10) から、`--research-desk-explore` で原稿のない調査からラウンジを検証します。送信確認、切断と復帰、別の仕事の完了、参照先、翌朝の再起動、執筆の再開、版の変更を比較できます。[ラウンジの試用手順](research-desk.md#phase-6) に英日両方の撮影方法と検証範囲をまとめました。

`bash scripts/test-manuscript-handoff.sh <出力先>` は関連するテストに続いて、原稿コメントと上の 2 経路を日本語と英語で撮影します。各言語の `editor/comment-unsaved-light.png` は未保存の引用を許可する前、`editor/comment-consent-narrow-dark.png` は許可した後、`editor/comment-send-light.png` は保存版からの送信確認です。`proof/proof-preview-light.png`、`proof/proof-offline-light.png`、`proof/proof-return-light.png` で、原稿からの送信、受け付け直後の切断、翌朝の同じ式と結果を比較できます。各段階に通常幅と 420 px、ライトとダークがあります。

リッチ文書の試作は `bash scripts/shot.sh --rich-document <出力先>` で確認できます。専用 Xvfb で `fuzukue-client` を起動し、コピーした架空の文書を使って資料への移動、固定図、左右入替、狭幅表示、ノード位置の保存を検証します。

`bash scripts/shot.sh --fuzukue-client <出力先>` は、取り込みが止まったジョブカードと再試行ボタンを `fuzukue-client-integration-stopped.png` に撮影します。利用枠については、Claude が警告色になるタイトルバーを `fuzukue-client-rate-limits.png` に、タップして開く詳細を `fuzukue-client-rate-limit-details.png` に保存します。

`FUZUKUE_SHOT_CONNECTION_PICKER=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、「接続先を選ぶ」を開いた画面と「戻る」で同じ会話に戻った画面を `fuzukue-client-connection-picker.png` と `fuzukue-client-connection-back.png` に保存します。初回起動では「戻る」が表示されないこと、Esc や接続確認中の「戻る」で現在の接続と下書きが保たれること、別の接続先に切り替わることをローカルのフィクスチャで検証します。

`FUZUKUE_SHOT_DIRECTORY_REVIEW=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、Mac の作業先の承認カードを `mac-directory-review.png` に保存します。架空のパスと作業先 ID を使い、承認・却下の両方が表示されるまで待ちます。実際の実行許可は変更しません。

`FUZUKUE_SHOT_FOLLOWUPS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、架空の会話で進行中の作業と承認待ちの作業を `desk-activity.png` に、ツール実行中の送信待ち一覧を `desk-followups.png` に保存します。先頭のメッセージを開いた編集欄は通常幅の `desk-followup-edit.png` と幅 420 px の `desk-followup-edit-narrow.png`、狭い画面での受付の承認待ちは `desk-approval.png` で確認できます。未対応の接続先での送信抑止、編集をやめた後の表示、応答終了時の表示の消去も検査します。プロバイダーには接続しません。

`FUZUKUE_SHOT_CONTEXT=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、架空の会話の使用率をタップし、手動圧縮のメニュー、処理中、失敗、圧縮後の使用率待ちを `context-menu.png`、`context-running.png`、`context-failed.png`、`context-awaiting.png` に保存します。選択前の送信抑止、履歴・TODO・下書きの保持、圧縮中と完了後の Dev の再起動保留理由も確認します。プロバイダーには接続しません。

通常のシナリオでは、チャットの入力欄と履歴、読み取り専用文書に上下キーの押下とリピートを送ります。1 回ごとにウィンドウの行高とスクロール量を照合し、入力欄のフォーカス、改行・折り返し、選択、IME の変換中、末尾の追従と過去の履歴を追加した後の表示位置を検査します。チャットで上に 3 行移動する前後を `arrows-chat-before.png` と `arrows-chat-after.png` に、文書で下に 2 行移動する前後を `arrows-document-before.png` と `arrows-document-after.png` に保存します。

`FUZUKUE_SHOT_DEV_UPDATE=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、ZnO 専用の更新通知、下書きがある状態での保留、切り戻しの表示を `dev-update-available.png`、`dev-update-deferred.png`、`dev-update-rollback.png` に保存します。通知を閉じた後の再接続で再表示しないことも確かめます。同じシナリオで、ZnO の HEAD 更新要求、ビルド、両端末の保留理由、メニューを閉じた通知、HNO3 切替後の ZnO の保留、失敗、HNO3 の表示を `dev-head-{request,build,wait,banner,promoted,error,host}.png` に保存します。ZnO の接続待ちと、HNO3 での中継再起動待ち、再起動上限、端末確認の再試行中にローカル版へ切り替えられる状態は `dev-head-relay-{offline,wait,error,local}.png` に保存します。テスト用メタデータを使用し、ダウンロード・交換は行いません。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh tests/shots/user-markdown.json` は、送信直後の発言を幅 1280 px で `user-markdown.png` に、履歴から復元した発言を幅 480 px で `user-markdown-narrow.png` に保存します。吹き出し内の見出し、和欧間の空き、強調、改行、リスト、リンク、引用、数式とコードを確認します。どちらの幅でも、全選択で Markdown 原文を、コードのコピーボタンで字下げや空白を含むコードだけを取り出せることを検査します。

`FUZUKUE_SHOT_CHAT_MARKDOWN=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、上記の画像に加え、利用者の発言から返信の太字の途中までドラッグした画面を `chat-markdown-selection.png` に保存します。Ctrl+C の結果に空行と強調記号が含まれることも検査します。

同じシナリオで、Markdown の貼り付け、取り消し、やり直しの後に入力原文を照合します。太字の表示は `chat-input-bold.png`、太字の内側にカーソルを置いた編集状態は `chat-input-bold-edit.png`、コードブロックは `chat-input-code.png`、日本語の見出し、箇条書き、リンクは `chat-input-japanese.png` に保存します。送信待ちの編集欄は `FUZUKUE_SHOT_FOLLOWUPS=1` の `desk-followup-edit.png` で確認できます。Windows 実機では日本語 IME の候補ウィンドウが強調記号を表示した後もカーソルに追従することを確認します。

和欧間の空きは、同じ下書きを幅 1280 px の `chat-input-spacing.png` と幅 420 px の `chat-input-spacing-narrow.png` で比較します。日本語と英数字、インライン数式の境界を確認し、コード内や入力済みの空白、折り返しの行頭に余分な空きがないことを確かめます。折り返しに応じた入力欄の高さと、全選択してコピーした原文も検査します。`scripts/shot.sh tests/shots/chat.json` では、送信された Markdown と承認を断った後の下書きを入力原文と照合します。

`FUZUKUE_SHOT_CHAT_LINKS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、利用者の発言と分割受信した返信を幅 1280 px で、復元した会話を幅 480 px で表示します。`chat-links.png` と `chat-links-narrow.png` で、Markdown リンクのラベル、URL の折り返し、日本語の句読点の前で下線が終わることを確認できます。

発言と返信の Markdown 画像は自動で読み込まず、代替テキストをリンクとして表示します。画像を囲むリンクがあるときはその宛先を開きます。架空の作業結果 `file:///…/target/job-sample/ja/comment-review.png`、絶対パスの `DELIVERY.md`、日本語と空白を含む PNG の `file:` URL、相対パスをクリックまたはタップし、右ペインを `chat-link-review.png`、`chat-link-delivery.png`、`chat-link-image.png`、`chat-link-relative.png` に保存します。存在しない画像と文書の案内は `chat-link-missing-image.png` と `chat-link-unavailable.png` で確認できます。

HTTP と HTTPS は隔離した PATH の `xdg-open` に渡った引数を検査します。実際のブラウザーは起動しません。コード内の URL、右クリック、ボタンを離すだけの操作、ドラッグ選択、タッチスクロールで開かないことを検査します。選択中の画面を `chat-link-selection.png` に撮影し、コピーした Markdown の宛先と選択後のタップも検査します。未対応のリンクとブラウザー起動失敗の案内は `chat-link-unsupported.png` と `chat-link-browser-error.png` で確認できます。Windows 実機では既定ブラウザーの起動、タッチの長押し、複数環境の選択、別端末からの認証接続で同じホストのファイルが表示されることを確認します。

`FUZUKUE_SHOT_FILES=1 bash scripts/shot.sh --fuzukue-client <出力先>` は、
「ファイル」メニューから右ペインだけを開いてサイドバーにタブが増えないことを確認します。
右ペインを閉じ、［＋］の「ファイル一覧を開く」からフィクスチャの「観測 Notes」
フォルダーにある UTF-8 テキストをプレビューします。メインペインを
`files-main.png` に、右ペインの一覧を `files-right-listing.png` に保存します。
右ペインで別のファイルを選択し、Enter で開いて両方のプレビューを `files-right.png` に保存します。
全体設定で UI フォントを 14 px、編集用フォントを 18 px に変更して `global-font-settings.png` に、メインペインを 20 px、右ペインを 12 px に設定した一覧とプレビューを `files-font-override.png` に保存します。

[原文と対訳の閲覧](files-reading.md) は、同じ検証内で架空の PDF と読解データを開きます。
用語の展開を `files-reading-glossary.png`、節からの移動を `files-reading-section.png`、
青いマーカーとメモの再表示を `files-reading-restored.png` に保存します。
テキストの原文から段落を選びメモを保存した画面が `files-reading-text.png`、狭い画面での上下表示が `files-reading-narrow.png` です。
`scripts/shot.sh tests/shots/files-reading.json` でこの 5 枚を選択できます。

`bash scripts/shot.sh --fuzukue-client <出力先>` は、GitHub のフィクスチャで編集可能な不具合報告を `fuzukue-client-github-report-preview.png` に、会話に紐づけた Issue と返信欄を `fuzukue-client-github-issue-thread.png` に撮影します。新着 Issue の受信設定、受信箱、転送前の確認画面は、それぞれ `fuzukue-client-github-intake.png`、`fuzukue-client-github-inbox.png`、`fuzukue-client-github-review.png` に保存します。

論文の閲覧レイアウトは `bash scripts/shot.sh --rich-document-reader <出力先>` で確認できます。架空の文書を使い、目次からの移動、折りたたみと参照位置の復元、狭幅の目次、ファイルが書き換わらないことを検証します。日本語の操作文言は `FUZUKUE_HARNESS_LANG=ja` で表示できます。

複数の閲覧文書の初期表示は `bash scripts/shot.sh --rich-document-reader-corpus <文書ディレクトリ> <出力先>` で確認できます。ディレクトリ直下の Markdown を通常のリーダーで開き、1440 × 900 と 420 × 900 の PNG を文書ごとに保存します。画像は文書からの相対パスで参照します。

文書と会話の縦タブは `bash scripts/shot.sh --fuzukue-client-tabs <出力先>` で確認できます。隔離した文書と会話を使い、以前のローカルタブの移行、`--document` での起動、Toryo と配下のフォルダーの選択、同じ文書 ID での再オープン、未保存時の確認、切断後のクローズ要求の再送、クライアント再起動時のタブ一覧の読み込み、Ctrl+Shift+T での復元を検証します。

`bash scripts/shot.sh --fuzukue-client-latency <出力先>` は、隔離した実サーバーで各 43,200 イベントの会話 2 件とメモを 9 回切り替え、`remote-chat.png` と `remote-memo.png` を保存します。クリックから選択、正しい末尾の表示、描画完了までの経過時間を `tab_switch` にミリ秒で出力します。`tab_transport` の `hello` は起動時を含む接続数です。Python 3 のループバック中継で新規接続に `FUZUKUE_SHOT_CONNECT_MS`（既定 240）、各往復に `FUZUKUE_SHOT_RTT_MS`（既定 80）の遅延を加えます。実際の TLS 認証や Tailscale 回線は使用しません。

`FUZUKUE_SHOT_TAB_STRESS=1` を付けると、計測後に連続クリック、購読開始前後の更新、別端末で閉じたタブの再オープンも検証します。接続数にはこの追加操作も含まれます。

`FUZUKUE_SHOT_IO_PROFILE=1` でメモの連続読み取りと 4 MiB の添付の送受信を追加できます。`FUZUKUE_TRACE_MS=1` で通信とデータベースの所要時間を記録し、`python3 scripts/latency-report.py --buckets <ログファイル>` で 1 ms ごとに集計します。測定条件と読み方は [通信と操作の遅延](communication-latency.md) を参照してください。

`FUZUKUE_SHOT_MODEL_PROFILE=1` では、片方の CLI だけに 600 ms の遅延を入れたフィクスチャを使います。チャット設定を開いたときの保存値、最初の候補、全候補の表示を `model_settings` に記録し、`model-settings-partial.png` と `model-settings-ready.png` を保存します。再度開いたときのキャッシュ利用も検証します。

文書のソース切り替えと右資料ペインは `bash scripts/shot.sh --fuzukue-client-editor <出力先>` で確認できます。Toryo 上の架空の文書、PDF、画像を使い、上部ツールバー、ソース表示、資料ペインの文書別設定、タブを閉じて開き直したときの復元を検証します。クライアント側にコピーのないパスを `--document` で開き、保存時の競合、復旧通知、資料の再読み込みも確認します。

原稿の編集では `FUZUKUE_HARNESS_LANG=ja` を付け、日本語の Markdown のプレビュー、ソース、ブロックを `markdown-review.png`、`markdown-source.png`、`markdown-block.png` で確認します。`markdown-resumed.png` は長い下書きで逆方向に選択し、プレビューから戻った直後の画面です。選択範囲・向き・スクロール位置・フォーカスを照合し、別タブから戻った後の置換と取り消しも検査します。

`bash scripts/shot.sh tests/shots/editor-wrap.json` は幅 420 px と 1280 px で、Markdown ソース（`markdown`）、TeX 原稿（`manuscript`）、TeX ソース（`tex`）を検査します。英数字・句読点・結合文字を含む改行のない日本語の段落で、上下キーが表示上の隣の行へ移ること、Shift を押したまま選択の起点を越えて往復できること、濁点やアクセントが分離しないことを確認します。TeX 原稿では冒頭と数式の間で同じ語の幅を照合します。

変換中の画面は `markdown-ime-420.png`、取り消して逆向きの選択に戻った画面は `markdown-wrap-420.png` です。ほかの形式や幅では接頭辞と末尾の数値が変わります。GPUI の入力ハンドラーに未確定文字の更新、空文字による取消、確定を送り、変換中の保存・表示切り替えの抑止、確定後の取り消しとやり直し、プレビューや別タブから戻ったときの選択とフォーカスを検査します。Windows 実機では日本語 IME の候補送り、折り返し位置での候補ウィンドウ、Enter での確定と Esc での取消を確認します。

幅 420 px のソースと資料の上下表示は `markdown-source-narrow.png`、`markdown-reference-narrow.png`、`paper-manuscript-narrow.png`、`paper-reference-narrow.png`、`paper-source-narrow.png` で確認します。TeX は子ファイルを編集中にタブを切り替え、選択位置とフォーカス、保存前後のツールバーと本文の位置を照合します。`paper-japanese.png` では主原稿のソースに日本語の段落を加え、読み込み先の同じ語にカーソルが戻ることを検査します。引用シナリオでは `citation-tools-narrow.png` のメニューから引用検索を開きます。Windows 実機では日本語 IME の候補位置、変換中のモード切り替えと保存の抑止を確認します。

[TeX 原稿の選択コメント](manuscript-comments.md) の検証には `FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh tests/shots/manuscript-comments.json` を使います。別行立ての数式から本文をまたいでインライン数式まで逆向きに選択し、コピーとコメントの引用に区切りを含む TeX が残ることを確認します。`comment-selection.png` は選択直後、`comment-draft.png` は入力中、`comment-review.png` と `comment-narrow.png` は通常幅と 420 px の下書き一覧、`comment-stale.png` は原稿を編集して位置が変わった状態です。`comment-missing.png` では会話から開いた原稿で引用箇所を置き換え、元の引用と送信先が残っていることを確認します。入力と送信先選択のキャンセル、引用への移動、付け直し、保存と再オープンも検査します。架空の会話が応答中で送信を拒否した場合に下書きが残り、再送で指定した会話だけに一通届くことを照合します。英語表示は `FUZUKUE_HARNESS_LANG=en` で確認できます。

`scripts/shot.sh tests/shots/save-conflict.json` は、原稿に外部の変更を加え、保存時の競合、差分、下書きのコピーと TeX の子ファイルの競合を検査します。

原稿に外部の変更を加えた後、保存時の競合を `document-save-conflict.png`、差分を `document-save-compare.png`、下書きのコピーの保存先を `document-save-copy.png` に撮影します。コピーが手元の編集内容と一致し、再読み込みで外部の変更が反映されることも検査します。TeX の子ファイルの競合と差分は `paper-editor-child-conflict.png` に保存します。

同じシナリオでファイル一覧から `paper-editor.tex` を開き、SudaRe が `\input` と `\include` の両方の数式を表示することを確認します。`paper-editor-numbering.png` では、節 1 と小節 1.1、ファイルをまたぐ前方参照、補題 1.1、式 (1) と (2)、未解決の参照 `??` を確認します。`align` の `\notag` を付けた行には番号が付きません。

右ペインに PDF を開いた原稿を `paper-editor-preview.png` に撮影します。別行立て数式の上でボタンを押した時点、ドラッグ中、ボタンを離した時点のすべてで組版を維持し、選択した数式を区切り記号ごとコピーできることを検査します（`paper-editor-selection.png`）。Shift による選択、長押し、ドラッグして始点に戻る操作、ファイルをまたぐ置換の拒否、本文の IME 入力、表題の編集と取り消しも確認します。

同じ原稿タブで数式をクリックし、その式だけを TeX で表示した画面を `paper-editor-inline-tex.png` に撮影します。式の一部を選択して書き換え、取り消しとやり直しを経て、本文に戻った画面が `paper-editor-retypeset.png` です。Ctrl+S で保存した後は `\input` 先の変更範囲と、主原稿および `\include` 先の内容・更新時刻が変わらないことを検査し、`paper-editor-saved.png` に撮影します。ツールバーから明示的に開いたソースには、主原稿のプリアンブルと読み込み命令がそのまま残ります。最後に、子ファイルの外部変更があるときに保存しても下書きと外部の内容が保たれ、編集を取り消すと外部変更が反映されることを確認します。

`scripts/shot.sh tests/shots/paper.json` では長い原稿をファイルタブから開き、`abstract` が `\maketitle` より前にある場合の表題、著者、要旨、節番号をダーク表示で撮影します。先頭が `paper-abstract-top.png`、右端のつまみをドラッグした後が `paper-abstract-dragged.png`、ライト表示で末尾に移動した状態が `paper-abstract-light.png` です。ホイールと Page Down での移動、フォーカスとカーソルの保持、要旨の編集と取り消し、表題の保存結果を検査します。ソースで `\maketitle` を要旨の前に移し、原稿に戻った状態が `paper-title-first.png` です。

同じシナリオで、本文にカーソルを置いた `paper-percent-light.png` と、コメント内に置いた `paper-percent-dark.png` を撮影します。行頭や本文の後の `%` から行末までが本文と異なる色で読めること、`\%`、`\verb` と `verbatim` 内の `%` にコメント色が付かないことを確認します。冒頭のコメントを選択してコピーし、`%` を含む原文と照合します。書き換え、取り消しとやり直しを経て保存し、ディスク上と再オープン後の原稿を期待するバイト列と照合します。幅 420 px の `paper-percent-narrow.png` では保存したコメントと長い行の折り返しを確認できます。

数式の置換に日本語を含む分数を使う場合は `scripts/shot.sh tests/shots/sudare-japanese-editor.json`、行列なら `scripts/shot.sh tests/shots/sudare-structural-edit.json` を実行します。置換直後の画面は `paper-editor-replacement.png` です。

`FUZUKUE_HARNESS_LANG=ja FUZUKUE_SHOT_TEX_INPUTS=1 bash scripts/shot.sh --fuzukue-client-editor` では、環境のファイル一覧で日本語の分割原稿をプレビューし（`paper-input-files.png`）、デスクにピン留めして原稿タブで開きます。`paper-input-preview.png` で、主原稿のフォルダーを優先し、そこにないファイルは読み込み元のフォルダーから探すことを確認します。読み込めない命令と循環参照には表示上だけ `% (!)` が付きます。その後の数式をクリックし、対象の式だけが TeX に戻ることを `paper-input-math.png` で確認します。式の編集、取り消し、やり直しを経て Ctrl+S で保存します。`paper-input-saved.png` では Ctrl+Home で加えた「朝の」と数式の変更を確認します。変更先が `章/測定.tex` だけであることをディスク上で照合します。

`--fuzukue-client-editor` シナリオの最後で [Beamer 編集](beamer.md) も検証します。使い捨ての slides.tex で段落の移動と交換、項目の移動、既存の自由配置と変換した段落のドラッグ、取り消しとやり直し、ページ順変更、保存と再オープンを行います。出力は `beamer-slides.png`、`beamer-move.png`、`beamer-swap.png`、`beamer-positioned.png`、`beamer-reopened.png` です。Windows 実機ではスワイプと長押しドラッグの区別、ペン操作、IME の確定位置も確認します。

`FUZUKUE_SHOT_CITATIONS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-editor <出力先>` は引用検索と挿入、診断、引用箇所への移動を検証します。複数キーのうちカーソル位置のキーから主原稿へ移動した後、検索結果の件数（`citation-counts.png`）をクリックしてファイル別の一覧（`citation-locations.png`）を開きます。「文献の主張と対応群」を開き、架空の文献と校合ストアから読み込んだ主張、版の候補、査読者不明の来歴と対応群を `citation-literature.png` に保存します。引用箇所へ戻り、読み込み先の章で該当キーを選択した画面を `citation-jump.png` に保存します。

同じシナリオの「要確認」では、版の表記の一致・不一致（`citation-review.png`）、依存する主張と版の情報不足（`citation-review-claim.png`）、反証に使った文献の引用先（`citation-review-related.png`）を確認します。反証の出典だけを別の版に変更すると、古い一覧から手法のカードへ移動できないことも検査します。

Toryo の Linux テストで出力先を省略した場合、エディタのシナリオは終了後も画像を確認できるよう、共有ビルド領域の `/build/target/editor-shots.XXXXXXXX/` に撮影します。同じ条件で `--fuzukue-client` のフィクスチャは `/build/target/client-shots.XXXXXXXX/` に保存します。実際のディレクトリ名は実行ごとに標準出力に表示されます。

「フォルダーを開く…」と「新しいファイル…」は、`FUZUKUE_HARNESS_LANG=ja scripts/shot.sh tests/shots/folder-actions.json` で確認できます。画像名は `dev-folder-*.png` です。メインメニュー（`menu`）からフォルダーをたどって「保存して開く」を選び（`open`）、［＋］メニュー（`add`）から「新しいファイル…」を開きます。作成先だけを並べた最初の列（`root`）、ホバーで子と孫の列を表示した状態（`new`）、作成先のパスと名前入力（`name`）、同名エラー（`error`）、名前を直して開いたファイル（`created`）を確認できます。

同じシナリオで、一覧を開く前のサイドバーを `dev-sidebar-empty.png`、編集中の文書から「Notes」タブに戻った状態を `dev-sidebar-folder.png`、チャットの下書きを残して一覧を閉じた状態を `dev-sidebar-closed.png` に保存します。一覧を閉じた後に未保存のソースを保存して内容を照合し、チャットの下書きも検査します。

同名の「Drafts」を別々に開き、会話から元の選択とプレビューに戻った画面を `folder-tabs.png`、幅 420 px でフォルダーの［…］から「新しいタブで開く」を選ぶ画面を `folder-tabs-narrow.png` に保存します。同じ幅でサイドバーを開いた状態は `folder-tabs-sidebar-narrow.png` です。［＋］からの繰り返し表示、中クリック、戻る・進む、並び順とスクロール位置、選択中と背面のタブを閉じて開き直す操作も検査します。

`scripts/shot.sh tests/shots/open-file.json` ではタイトルバーの「ファイル」から「ファイルを開く…」を選びます。登録済みのフォルダーとワークスペースの一覧を `dev-file-roots.png`、`Notes` → `Archive` とたどった状態を `dev-file-open.png`、さらに `Drafts` を展開した状態を `dev-file-deep.png`、`main.tex` を開いた画面を `dev-file-opened.png` に保存します。Ctrl+O から長い一覧の末尾に移動し、Esc で検索欄にフォーカスが戻ることと、検索画面からも同じメニューで文書を開けることを確認します。

どちらのシナリオでも列の位置、既存ファイルの内容、ソースの編集と保存、タップと Esc、矢印キーと Enter でのワークスペース直下への作成も検査します。`folder-actions.json` では画像の編集不可の案内を `dev-folder-uneditable.png` に保存します。英語では `FUZUKUE_HARNESS_LANG=en` と別の出力先を指定します。Windows 実機では IME の変換確定、タッチでの階層移動、認証済みの別端末から作成したファイルの保存と再読み込みを確認してください。

`folder-actions.json` の `dev-workspace-*.png` では［＋］メニューのホバー（`hover`）、幅 420 px でのメニューとタップ操作（`add`、`recent`、`touch`）、会話から開いた PDF と履歴（`paper`、`history`）、移動後の案内（`missing`）を確認できます。応答担当のフィクスチャから実際の MCP と Toryo を通して `open_paper` を呼びます。単なる言及、対象外のパス、重複した呼び出し、下書きの保護も検査します。履歴の永続性と順序は `--fuzukue-client-restart` で検査します。

ファイル名変更は `FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client-rename <出力先>` で確認できます。日本語は `FUZUKUE_HARNESS_LANG=ja` と別の出力先を指定します。同じフィクスチャに新しいクライアントプロセスを接続し直してタブの復元まで検証します。比較項目は [ファイル名変更の GUI 比較](editor-tabs-design.md#ファイル名変更の-gui-比較) を参照してください。

サーバー再起動をまたぐタブの動作は `bash scripts/shot.sh --fuzukue-client-restart <出力先>` で確認できます。ハーネスがフィクスチャサーバーと実サーバー（Toryo フィクスチャ付き）を起動・停止し、再起動後の会話の履歴と結果、メモ、文書の検索、Ctrl+Shift+T での復元、未保存時の確認を検証します。続いてウィンドウごとに接続を切り、下書きや保存中のタブが保護されること、最終利用を 8 日前にしたほかのタブが切断中の再起動で閉じること、切断中に初めて入力した下書きが元の ID で復旧すること、明示して閉じたタブが閉じたままになること、保存後に新しいクライアントプロセスで復元できることを確かめます。隔離した実サーバーのデータベースは `python3` で読み書きし、Toryo の Unix ソケットは `/tmp` に置きます。

## Yumark アプリを操作する

[アプリの設定](yumark.md#yulang-アプリを動かす)に従って Linux 用の
`yumark-app` をビルドし、`YULANG` に対応するチェックアウトの絶対パスを設定します。
次のコマンドは見本のコピーを開きます。

```sh
FUZUKUE_HARNESS_LANG=ja \
FUZUKUE_YUMARK_APP="$YULANG/target/debug/yumark-app" \
FUZUKUE_SHOT_YUMARK_APP="$YULANG/apps/yumark-app/examples/book.yu" \
scripts/shot.sh --fuzukue-client-editor /tmp/yumark-app
```

`yumark-app-book.png` と `yumark-app-book-chat.png` では、開発用のファイルを開く前に左下の［本］から起動し、
中央の原稿入力、右の章操作、チャットの展開を確認します。［＋］で別の本を開き、最初の本を閉じる操作を
取り消して、本文と章が残っていることも検査します。続いて開発用ファイルで次の検査を行います。

`yumark-app-initial.png` と `yumark-app-added.png` は起動時と章追加後、
`yumark-app-error.png` は型エラーの間も前の目次を表示した状態です。
`yumark-app-recovered.png` では未保存の変更から新しいボタンが生まれ、
既存の章と文字選択を保って次の章を追加します。`yumark-app-undo.png` で新しいボタンによる
取り消しを確認します。空の目次での取り消し失敗、アプリを開き直したときの状態の初期化、
下書きの維持、ディスク上の見本が変化しないことも検査します。

`yumark-app-chat.png` では入力中にポインターを外してもチャットが開いたままで、
中央と Inbox の位置が変わらないことを検査します。`yumark-app-workspaces.png` は
別の空の本を起動し、通常文書を経て元の作業領域に戻った画面です。目次、選択した Inbox と
チャットの下書きが独立していることを確認します。`yumark-app-compact.png` は狭い画面で
Inbox に切り替えた状態です。

`yumark-app-edited.png` は変換中の入力を送らず、確定後に目次と通知を更新した画面です。
`yumark-app-draft.png` はアプリに拒否された入力を下書きとして保持した状態です。

同じ見本で、ローカルのテスト用受付と実際の MCP 通信を使えます。外部の AI には接続しません。

```sh
FUZUKUE_SHOT_MCP=1 FUZUKUE_HARNESS_LANG=ja \
FUZUKUE_YUMARK_APP="$YULANG/target/debug/yumark-app" \
FUZUKUE_SHOT_YUMARK_APP="$YULANG/apps/yumark-app/examples/book.yu" \
scripts/shot.sh --fuzukue-client-folder-actions /tmp/yumark-app-mcp
```

`mcp-yumark-app-private.png` の画面は通常の会話から取得・変更できないことを確認します。
開発用のファイルで作業領域のチャットから依頼し、受付経由の章の追加、画面のボタンによる追加、受付経由の
取り消しを `mcp-yumark-app-chat.png`、`mcp-yumark-app-button.png`、`mcp-yumark-app-undo.png` で確認します。
再送、古い版、異なるセッション、IME 変換中の読み書きも検査します。

同梱版ではチャットの本文だけを送信します。選択していない Inbox の内容が応答に含まれないことを検査し、
受付から原稿を書いて「付録」を追加した結果を `mcp-yumark-app-posted.png` に残します。
`mcp-yumark-app-other.png` は二冊目の画面です。一冊目の投稿から二冊目を読み書きできず、一冊目に戻ると
新しい画面ハンドルで同じ原稿を読めること、会話が一冊ずつ分かれ、再送信先が元の会話になることも検査します。

## Yumark の原稿と組版結果を並べる

[Yumark の実行環境](yumark.md)を準備し、`YULANG` に Yulang のチェックアウトの絶対パスを指定します。原稿の標準ライブラリと同じ版の Linux 用エンジンが必要です。例えば `std::mark` と `std::yumark` の名前が異なる版では、エンジンの配布時点に合わせたサンプルを使います。次の検証は明示的に実行したときだけ、公開サンプルの直下にある通常の `.yu` ファイルを一時フォルダーにコピーして使います。

```sh
bash scripts/shot.sh --check-deps
FUZUKUE_HARNESS_LANG=ja \
FUZUKUE_SHOT_YUMARK_ARTICLE="$YULANG/examples/yumark_article" \
  bash scripts/shot.sh --fuzukue-client-editor
```

上のコマンドに `FUZUKUE_SHOT_YUMARK_EDIT=1 FUZUKUE_SHOT_YUMARK_DRAFT=1` を加えると、紙面編集、仮組版、TeX の書き出しも検査します。対応するエンジンが必要です。`yumark-formula.png` は式の展開、`yumark-instant.png` と `yumark-deferred.png` は未完成の同じ式を入力直後と再組版後に撮ったものです。`yumark-deferred-folio.png` ではページ番号の再計算を確認します。保存ダイアログの代わりに撮影先の `yumark-snapshot.tex` へ書き出します。実際のダイアログや IME の変換操作は実機で確認します。

単一ホストでの検査には上のコマンドに `FUZUKUE_SHOT_TORYO_WORKSPACE=1` を付けます。
[試作ホストの手順](experiments/toryo-workspace.md)も参照してください。
紙面編集とスライド編集を両方有効にすると、`yumark-edit-document.png` と `yumark-edit-slides.png` に
同じエディターで表示を切り替えた結果が残ります。単一ホストではさらにテスト用 PNG をファイルドロップし、
`yumark-picture.png` を保存します。元の PNG を削除した後、移動、取り消し、再取得を経て、
表示がピクセル単位で元に戻ることを確かめます。

スライドに対応するエンジンでは、さらに `FUZUKUE_SHOT_YUMARK_SLIDES="$YULANG/examples/yumark_slides/main.yu"` を指定すると、見本の最初の段落に一文を追加します。`yumark-slide.png`、`yumark-slide-instant.png`、`yumark-slide-final.png` の順に、入力前、入力直後、再組版後を比較できます。本文の行が増えても右側の曲線の位置が変わらないことを検査します。

続けて `place` 操作を検査します。`yumark-slide-drag.png` では曲線が左下へ移り、原稿は元のままです。`yumark-slide-drop.png` では `x=360, y=110` に変わります。取り消しとやり直しの各段階で原稿全文と紙面の画素を比較し、Esc の後にボタンを放しても確定しないことを検査します。`yumark-slide-expression.png` は `x=400+20` にした図をクリックし、外側の `\place` を展開した状態です。 式の編集と再組版の後、`yumark-slide-text.png` ではテキスト枠を仮組版の応答より先に放し、最後の位置 `x=380, y=110` を採用したことを確認します。`yumark-slide.tex` の座標と枠内の文字、本文編集と移動を別々に取り消せることも検査します。

最後に、同じ見本の 1 枚目の段落間へ `\pause()` を一つ挿入し、曲線を 2 段階目で表示します。`yumark-slide-list.png` では一覧に 2 枚の題名が並びます。`yumark-slide-step.png` は 1 枚目の 2 段階目、`yumark-slide-selected.png` は一覧から 2 枚目を選んだ状態です。前の段階や一覧で往復しても原稿と組版の世代が変わらず、3 ページの画像が再利用されることを検査します。

`yumark-slide-reserved.png` は曲線が現れる前に本文を編集した仮表示です。図の位置に空きがあり、本文が左側で折り返すことを確認します。図のクリック位置は表示後だけ有効です。1 枚目の 2 段階目で区切りを除くと 1 枚目の末尾に戻り、2 枚目を開いてから区切りを復元すると 2 枚目の表示を保つことも検査します。

`yumark-split.png` で左右の配置と見出し、`yumark-actual.png` で 100% 表示、`yumark-second.png` で次のページを確認します。`yumark-compact.png` は幅 980 px に縮めた状態です。題名を連続で書き換えた `yumark-draft.png`、`write_article` を未定義の名前に変えた `yumark-error.png`、修正後の `yumark-recovered.png` を比べます。エラー中は直前の画像を保持し、修正後は連続入力の最後の題名と同じ画素に戻ること、プレビューを閉じても下書きが残り、ファイルには書き込まれないことを検査します。

同じプレビューを開いたまま、一時フォルダーに追加した `chapter.yu` と `refs.bib` を読み込む短い原稿でも検証します。主原稿のタブを選び直す前に、組版結果の画素が変わったことを検査します。最後に章を削除しても直前の紙面が残り、ファイルを再作成すると自動で組版が再開されることも検査します。

| 画像 | 比較する箇所 |
| --- | --- |
| `yumark-companions.png` → `yumark-chapter.png` | 未保存の章見出し |
| `yumark-bibliography.png` | 章の下書きと未保存の文献名。別の端末からの保存を再現した後も両方が残る |
| `yumark-discard.png` → `yumark-external.png` | 文献の破棄後は最新の保存版。タブを閉じたまま再度書き換えると文献名だけが戻る |
| `yumark-sibling-error.png` → `yumark-sibling-recovered.png` | 章を保存して閉じ、ファイル上で壊したときの診断と直前の紙面。修正後は最初の紙面に戻る |

Windows 実機では日本語の IME 確定後の反映、WSL 側での保存、拡大時のスクロールも確認します。

## TeX 原稿の表示時間を比較する

Linux で明示的に実行する計測です。通常の撮影や `--all` では起動しません。リポジトリの外に専用の入力ディレクトリを用意し、`small`、`large`、`split` の各サブディレクトリに原稿のコピーを `audit.tex` として置きます。`split` では子ファイルも相対位置を保ってコピーします。各ケースでフォルダーの先頭付近にルートファイルが表示され、冒頭で左右移動と英字入力ができ、5 回分スクロールできる原稿を使います。`introduction.md` は撮影用に予約しています。出力先は入力ともリポジトリとも別の未作成のディレクトリにします。原稿名や本文が含まれる可能性のあるログや画像は非公開で管理してください。

```sh
bash scripts/shot.sh --check-deps
python3 -I -B scripts/profile-tex.py --cases "$CASES" --out "$OUT"
```

日本語 UI、ダークテーマ、1300 × 1020、固定フォントの Xvfb と Lavapipe で `scripts/shot.sh --fuzukue-client-editor` を使います。`FUZUKUE_SHOT_EDITOR_RELEASE=1` でクライアントとフィクスチャサーバーを release ビルドし、`FUZUKUE_SHOT_TEX_PROFILE` に操作ごとの回数を渡します。計測ごとに新しい作業コピーを開き、編集を取り消して保存せず閉じます。元のコピーのハッシュ、読み込んだ本文とソースマップ、タブ復帰時のエンティティ、スクロール・選択・下書きの変化、閉じたエディターの解放を検査します。

- 既定では順番をずらしながら各原稿を 20 回開きます。最初の 5 回にタブ復帰、変更なしの再描画、132 px のスクロール、左右キー、英字 1 文字の入力をそれぞれ 5 回ずつ実行します。試走には `--launches 1 --interactive 1 --rounds 2 --captures` を指定できます。撮影は計測区間の外ですが、本計測とは別に実行します。
- 開始点はファイル行やタブのクリック、各入力の送出直前、または明示的な `Window::draw` の直前です。終了点は編集可能な原稿の描画を含む最初のプラットフォーム描画呼び出しから戻った時点です。読み込み中のプレビューだけの描画、入力処理前の同期描画も所要時間に含めます。対象位置の検索、完了確認の待ち、記録の書き出しは除外します。ディスプレイへの実際の表示時刻は測りません。
- `summary.tsv` に中央値と nearest-rank p95、全文組版の合計・最大・中央値を出力します。各回の `profile.tsv` では `builds` は編集用の全文組版、`preview_builds` は読み込み中の全文組版です。表のセルは別の全文組版として数えません。`cache_bytes` は数式のキー文字列、描画命令と字形メッシュ等の概算で、マップの管理領域や文書の行は含みません。`memory.tsv` の RSS はプロセス全体の KiB 値で、閉じた後もアロケーターや描画系が確保済みのメモリを保持することがあります。
- 段落の差分組版を実行した回数は `incremental`、組み直した段落数は `rebuilt`、先頭・末尾から再利用した段落数は `retained_prefix` と `retained_suffix` です。各操作の値は `profile.tsv`、中央値は `summary.tsv` で比較します。全文組版のときも段落に分けられる場合は `rebuilt` に全段落数が入ります。変更なしの再描画ではこれらの値は 0 です。
- ここでの段落は、折り返しの計算が独立する表示単位です。本文の改行（CR、LF、CRLF）で区切り、空行も数えます。インデントや列幅を共有するリストや表は一緒に組み直します。構文解析と投影は原稿全体に行い、参照番号やマクロ展開結果を含む差分の先頭から末尾までを組み直します。行の高さの累積、数式の整列、ソース順の索引も毎回更新します。

## TeX と別のディレクトリにある PDF を開く

`bash scripts/shot.sh tests/shots/tex-pdf.json` は、架空の分割原稿 `paper/main.tex` と `paper/output/main.pdf` を使います。SyncTeX は生成しません。ファイル一覧のプレビューから PDF を開き、`tex-pdf-files.png`、`tex-pdf-output.png` と `tex-pdf-narrow.png` で原稿と資料ペインを確認します。候補が複数の場合と見つからない場合は `tex-pdf-ambiguous.png`、`tex-pdf-missing.png`、手動選択した資料が自動検出より優先されることは `tex-pdf-selected.png` で確認します。作業環境では、同名の PDF よりも `deck.toml` の出力先が優先されることを `tex-pdf-configured.png` で確認します。

## 編集中の TeX 数式を同じ原稿で比較する

`bash scripts/shot.sh --fuzukue-client-editor` では、架空の原稿の入れ子のリスト、左・中央・右揃えの表、キャプションの数式を `paper-structures.png` と幅 420 px の `paper-structures-narrow.png` に撮影します。項目とセルの式をクリックし、その式だけが TeX になる様子を `paper-item-edit.png` と `paper-cell-edit.png` で確認できます。それぞれの編集と取り消し、やり直しの後に Ctrl+S で保存し、ディスク上と再オープン後の原稿が期待するバイト列と一致することを検査します。両方の変更が組版に反映された画面は `paper-structures-reopened.png` です。

`paper-inline.png` と幅 420 px の `paper-inline-narrow.png` では、見出しの `\texorpdfstring` の第 1 引数、強調、引用のオプション、TikZ のラベル、文献項目の数式を確認します。見出しには PDF しおり用の第 2 引数を重ねません。引用キーと描画命令はソースのまま残し、図形の配置は再現しません。5 か所の式を順にクリックした画像が `paper-heading-edit.png`、`paper-emphasis-edit.png`、`paper-note-edit.png`、`paper-label-edit.png`、`paper-entry-edit.png` です。編集、取り消し、やり直しと保存前後のバイト列を検査し、再オープン後の組版を `paper-inline-reopened.png` に撮影します。

通常の `bash scripts/shot.sh --fuzukue-client-editor` は架空の原稿だけを使います。単一の日本語 TeX 原稿では 256 KiB を 1 バイト超える下書きの保存拒否（`oversized-draft.png`）、取り消し、上限ちょうどでの保存と再オープン（`reopened.png`）を検証します。`paper-editor-numbering.png` で、親ファイルの演算子宣言と書体・テンソルのマクロが子ファイルでも組版されることを確認できます。集計と範囲の対応だけを架空のデータで検査するには `python3 -I -B scripts/test-audit-editable-math.py` を実行します。

手元の原稿を使う比較は明示的に実行します。`scripts/audit-editable-math.py` は #223 形式の独立した数式一覧を再利用します。原稿、一覧、ログ、PNG は非公開のまま、リポジトリの外に置いてください。通常のテストや `--all` では実行しません。

1. `PAPERS` に原稿の共通親ディレクトリ、`BASELINE` に比較元のディレクトリ、`OUT` に未作成の出力ディレクトリを指定します。比較元と原稿の下には出力できません。
2. 以前に分割した原稿も標準ではそのまま開きます。保存も検証する原稿の ID を `--round-trip ID` で指定します。指定した一時コピーだけで、計測後に日本語の挿入、取り消し、やり直し、保存、タブを閉じて再オープンし、編集中とディスクのバイト列を比較します。各段階で数式の描画状態、展開後の式、対応するファイルと挿入分を補正したバイト範囲が元と一致することも検査します。
3. 次のコマンドで全件を検査します。`--paper ID` を繰り返すと対象を絞れます。`--targets` は省略可能です。指定する場合は撮影ごとに `ID 投影後のバイト位置` を 1 行に書きます。後続のラベルは無視します。

```sh
bash scripts/shot.sh --check-deps
python3 -I -B scripts/audit-editable-math.py \
  --papers "$PAPERS" --baseline "$BASELINE" --out "$OUT" \
  --round-trip "$ID_A" --round-trip "$ID_B" --targets "$BASELINE/targets"
```

比較元には次の 3 ファイルを置きます。原稿が変わった場合、位置や分母を使い回さず、対象版で一覧を作り直します。

- `inputs.sha256` は主原稿と読み込み先の SHA-256 と `PAPERS` からの相対パスを空白で区切ります。主原稿ごとに別のディレクトリを使い、そこから下の対象ファイルだけを列挙します。
- `loading.tsv` は `paper`（英数字、ハイフン、下線からなる ID）、`root`（主原稿の相対パス）、`independent_units`（単位数）を含めます。
- `inventory.tsv` は `paper`, `location`（相対パス:行:列）, `source_byte_start`, `source_byte_end`（UTF-8 の半開区間）, `kind`, `measured_route`（`direct` または `split copy`）, `status`（`typeset` または `raw`）, `cause` を含めます。区切り込みで 1 式を 1 単位とし、`align` と `align*` は行単位、内部の配列などは外の式に含めます。任意の `source` 列では改行を ⏎、タブを ⇥ で表し、CR を除きます。`first_blocker` 列があれば、組版できた式の描画入力にそのコマンドが残っていないことも確認します。

原本の SHA-256 を実行前後に照合します。各原稿を一時コピーし、個別のループバックサーバーで `scripts/shot.sh --fuzukue-client-editor` を実行します。補足として分割経路を再現する場合に限り、`--split ID=バイト位置`（改行直後を 0 始まりで指定）を使います。この場合は、まず元の大きさで編集可能か読み取り専用かを確かめ、末尾を `\input` で読み込むコピーを別タブに開きます。ファイルの上限は変更しません。読み込みが完了し、選択がなく、カーソルが式の外にあり、編集中の数式も IME 入力もない状態で、編集用 SudaRe のソースマップと描画済みレイアウトを照合します。対応が一意に決まらない式や、一覧にない数式断片があれば検査を中止します。

`comparison.tsv` には投影後の範囲と比較前後の状態が残ります。`painted` は式の断片あり、`renderer` は描画段階での失敗、`projection` は式の範囲がソースのまま、`enclosing text` は式を含む広い範囲がテキストのままの状態です。`baseline_route` と `current_route` で前回と今回の読み込み方法を区別し、経路の組み合わせごとに集計します。各 ID の下の `math.png`、`at-*.png`、再オープン後の `reopened.png`、分割前の `before-split.png` または `read-only.png` を開き、書体、添字、演算子の間隔、式番号、折り返しを目視します。断片数だけでは字形や位置の正しさは判定できません。

## Linux の準備

Debian / Ubuntu では、通常の Rust・C ビルド環境に加えて次のパッケージが必要です。

```sh
sudo apt install git xvfb xauth x11-utils imagemagick python3 libvulkan1 mesa-vulkan-drivers \
  pkg-config libfontconfig-dev libxcb1 libxkbcommon0 libxkbcommon-x11-0 \
  fonts-ipaexfont-gothic fonts-ipaexfont-mincho fonts-dejavu-core fonts-dejavu-mono
```

撮影前に、撮影と同じ環境で `bash scripts/shot.sh --check-deps` を実行できます。ビルドせずに、必要なコマンドと共有ライブラリ、ソケット、必須フォント 7 ファイルと Lavapipe の ICD の読み取り、専用 Xvfb への接続を確認します。Vulkan での描画は撮影時に確認します。

撮影には `127.0.0.1` の TCP リスナーと Xvfb 用の Unix ソケットが必要です。ソケットの作成が拒否された場合は `headless capture needs loopback sockets; this environment forbids them` と表示し、終了コード `77` で停止します。Toryo の Linux 版では `allow_local_connections` が有効な隔離環境で実行してください。登録済みテストのサンドボックスでは、IPAex、DejaVu、XKB データと Lavapipe の ICD を読み取り専用でマウントします。

## シナリオを書く

`python3 -I -B scripts/test-shot-scenarios.py` で、ビルドや描画を行わずに全 JSON の形式と画像の選択処理を検査できます。実際の検証で選択した画像が作られることは `scripts/shot.sh --all` で確認します。

`tests/shots/*.json` の各ファイルでは、検証の概要を `comment` に、保存する画像を `steps` に記述します。次の例はツリーを開いて折りたたみと再展開を検査し、幅を変えた後の 1 枚を `tree.png` として保存します。

```json
{
  "comment": "狭い画面でファイルツリーを開く",
  "steps": [
    {"action": "screenshot", "suite": "tree", "name": "tree", "source": "file-browser-tree-narrow", "locale": "ja"}
  ]
}
```

- `suite` は [実行できる検証の一覧](../scripts/shot-scenario.py) のキーです。JSON から実行コマンドや接続先を指定することはできません。
- `name` は出力ファイルの拡張子を除いた名前です。`source` には検証内で撮影する画像の名前を指定します。省略すると `name` を使います。どちらも半角英数字、ハイフン、アンダースコアだけを使えます。
- `locale` は `ja` または `en` です。省略時は `FUZUKUE_HARNESS_LANG`（既定 `en`）を使います。検証途中で言語を切り替えるものもあります。
- クリック、キー入力、イベント待ち、表示幅とテーマの変更、状態の検査は [クライアントの撮影コード](../crates/fuzukue/src/client/shot.rs) にあります。新しい画面を追加するには、対応する操作後に状態を検査し、`self.capture(cx, "名前.png")?` を追加して、その名前を JSON で選択します。
- 同じ検証から複数の画像を選択できます。検証が失敗した場合や、指定の画像が今回の実行で作成されなかった場合は失敗します。以前の画像を成功判定には使いません。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh tests/shots/agent-models.json` で、役割別の Fast 設定を確認できます。全体設定で選べない理由を `fast-unavailable.png` に、チャットでモデルを自動選択にしたときの 3 択を `fast-menu.png` に、「おまかせ」の保存後を `fast-auto.png` に撮影します。最後に継承へ戻します。

`chat.json` は会話への投稿、承認待ちの下書きのライト・ダーク表示、拒否後の下書きの保持を確認します。`file-browser-tree.json` は 1280 px と 640 px で入れ子のファイルを表示します。`sidebar.json` は会話タブのメニュー、ピン留め、ホバー、マウスとタッチによる幅変更を確認します。`self-update.json` は開発版の更新通知、保留、失敗、切り戻しを模擬します。HNO3 の開発版メニューで、戻り先の SHA がある状態を `dev-head-previous.png`、別のコミットがなく切り戻せない状態を `dev-head-no-previous.png` に保存します。実際の更新は行いません。

## Linux の差と Windows で確認する項目

- 描画は Mesa Lavapipe を使用します。既定パスにない場合は `FUZUKUE_SHOT_VK_DRIVER` で ICD の JSON を指定できます。
- フォント探索は IPAex Gothic / Mincho と DejaVu Sans / Serif / Sans Mono に固定します。検証に使った版は IPAex 004.01、DejaVu 2.37 です。Windows の游ゴシックや游明朝とは字形、フォールバック、改行位置が異なります。同じ Linux 環境で PNG を比較してください。
- JSON シナリオでは PNG の形式、寸法と色数を自動検査します。本文の右端、改行、数式の配置は PNG で確認してください。
- タッチ、IME 変換中の表示と候補ウィンドウ、Windows のフォントと DirectX 描画、OS のファイル選択は Windows 実機で確認してください。
- clang + mold で `library not found: xcb` などが出る場合は、実行用の共有ライブラリはあってもリンク用の `.so` 名が未インストールの場合があります。`shot.sh` は一時的なリンク名を補います。シェルから直接クライアントのテストをリンクする環境には `libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev` を入れてください。クライアントの `cargo check` には `RUST_FONTCONFIG_DLOPEN=1` を使います。
- 高 DPI とリサイズ後の PDF のクリック位置とハイライト、数式の選択、コピー、保存後の表示位置を確認してください。

## Mac 開発版の常駐設定

`FUZUKUE_SHOT_SETTINGS_ONLY=1 FUZUKUE_HARNESS_LANG=ja scripts/shot.sh --fuzukue-client <出力先>` で「全体設定」を開き、両方オフ（`resident-server-settings.png`）、常駐だけオン（`resident-server-settings-on.png`）、ログイン時の起動もオン（`resident-login-on.png`）、停止の確認（`resident-stop-confirm.png`）を撮影し、停止をキャンセルします。表示用の状態だけを切り替え、実際のプロファイルやログイン項目は変更しません。

`python3 -I -B scripts/test-dev-resident.py` と `python3 -I -B scripts/test-dev-mac.py` は一時ホームで監督プロセスの動作と plist の作成・削除を検証します。Finder からの再接続やログイン時の起動は [Mac 実機での確認](install-mac.md#mac-実機での常駐の確認)を参照してください。

## Windows の常駐設定

Windows の管理対象セルフアップデート版では、全体設定の「常駐する」で
Windows へのサインイン時にサーバーを起動できます。初期値はオフです。
オンにすると、現在のユーザーの対話セッションで動くログオンタスクを登録します。
管理者権限は不要です。既存のインストールでは、このオプションを含む
`start-self-update-windows.ps1` と Windows ブートストラップを使ってください。

常駐中にクライアントを閉じても、サーバーと受付、実行中のジョブは動き続けます。
通常のショートカットからもう一度開くと、そのセッションに接続します。
オフにすると次回ログオン時の起動を解除し、現在のクライアントを閉じた後に
サーバーは作業の完了を待って終了します。すでにクライアントが閉じている場合は、
オフを検知した時点で終了処理を始めます。

「再起動して更新」では、既存の署名付き更新手順でサーバーを停止して切り替え、
準備ができたサーバーにクライアントが接続します。更新中にショートカットから開くと、
起動要求は監督プロセスに届き、新しいサーバーの準備後にウィンドウが開きます。
ホームごとの OS ファイルロックは、異常終了時にも解放されるので、
残ったロックファイルや PID を手動で消す必要はありません。

`FUZUKUE_SHOT_SETTINGS_ONLY=1 scripts/shot.sh --fuzukue-client <出力先>` は
全体設定までのシナリオを実行し、常駐のオフとオンを
`resident-server-settings.png` と `resident-server-settings-on.png` に撮影します。
Windows 実機では、標準ユーザーでタスクの登録と解除、ログオン直後のサーバー起動、
ウィンドウを閉じた後のジョブ継続、サーバー PID を維持した再接続、
更新後の接続までを確認してください。

## ファイルのスライド編集と書き出し前の確認

`bash scripts/shot.sh tests/shots/files-reading.json` は、保存したマーカーの再表示後にスライドへの取り込みも検査します。選択画面（`files-slides-select.png`）、図形の移動と塗りの取り消し（`files-slides-edit.png`）、PDF 画像を除いた初期状態（`files-slides-review.png`）と含めた状態（`files-slides-background.png`）を確認してください。書き出しの確認を開き直すと再び画像が除かれます。狭いペインで訳文だけを取り込んだ状態は `files-slides-narrow.png` で確認できます。Windows 実機では保存先ダイアログとクリップボードの画像、PowerPoint でのテキスト・画像の編集、背景の固定とフォントの置き換えも確認してください。


## 補足資料の読解

`bash scripts/shot.sh tests/shots/supplements.json` は架空の論文の図 2B と補足表 S1 を使います。通信せずに候補を見つけ、取得直前でキャンセルし、手元から取り込んだ PDF を開きます。再起動後に位置・関連・解説対象と教科書の出典を照合します。日英の `supplements-{ja,en}.png` と `-narrow.png`、取得前の `supplement-confirm-{ja,en}.png` と表示中の `supplement-preview-{ja,en}.png` を確認します。出版元の応答はメモリ上で模擬し、外部サイトには接続しません。
