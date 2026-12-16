# Linux で fuzukue-client の画面を確認する

`scripts/shot.sh` は Linux の仮想 X11 ディスプレイ（Xvfb）で実際の GPUI クライアントを操作します。WSL でも Windows のデスクトップにウィンドウは出ません。撮影には Linux 版の `fuzukue-client` と `fuzukue-server` を使います。両者はループバック TCP 上で 1 行 1 件の JSON を交換します。

## 実行方法

リポジトリのルートで実行します。[シナリオ一覧](headless-scenarios.md)に各画面の検証内容と旧版からの移行範囲をまとめました。

```sh
scripts/shot.sh --check-deps
scripts/shot.sh tests/shots/chat.json
scripts/shot.sh tests/shots/file-browser-tree.json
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

## 個別の検証を直接実行する

`CARGO_NET_OFFLINE=true FUZUKUE_SHOT_LITERATURE=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/fuzukue-literature-shots` は、架空の図書館の索引を Files から開き、日本語検索、分類・査読状態の絞り込み、証拠比較、原本の閲覧と索引の再読み込みを検証します。`literature-compare.png`、`literature-original.png`、`literature-gaps.png` を保存します。主張から選んだ範囲で調査と独立査読の下書きを編集し、別々の会話に送る操作も検証します。置換案を貼り付けて差分を開き、却下と明示的な保存を試します。対応する画像は `literature-research-draft.png`、`literature-review-draft.png`、`literature-proposal-diff.png` です。[文献索引の仕様と運用](literature-index.md)も参照してください。

文献シナリオでは、全体マップから領域のマップへ移動し、ノードに関連する記録とタグによる絞り込みを確認します。ルートの節と主張の選択範囲を一時的な読書タブに追加します。画像は `literature-map.png` と `literature-reading.png` です。

合成原稿カードから方法カードへ進み、逆参照から原稿へ戻って、変更の影響を受けた候補を選びます。追加先の会話を選んだ状態で確認ボタンを表示します。画像は `literature-evidence-trace.png` と `literature-review-todos.png` です。

`FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-research /tmp/research-shots` は、一時ディレクトリ内の実サーバー、棟梁と `fuzukue-server research-harness`を使用します。確認対象は架空の資料と専用の会話です。外部 AI への送信はありません。

- 方法カードに親会話がなく、直前の会話タブも開いていない場合は実行を拒否します（`method-unbound.png`）。実行前に会話、コマンド、作業場所を表示します。準備後に会話を Plan に変えると実行を拒否します。確認モードに戻して再度準備し、明示的に承認した一回だけ実行します。リーダーの生成後に `code.html` の結果、保存した実行記録の同一性、実行回数を検査します。画像は `method-approval.png`、`method-plan-denied.png`、`method-saved-run.png`、`method-reader.png` です。
- 方法のカードから参照元の原稿を開き、原稿から元の方法に戻ります。タブのパスを照合してから、文献の根拠をたどって索引を開きます（`method-to-writing.png`、`writing-to-method.png`、`method-to-literature.png`）。
- 文献の根拠記録に不正な変更を加えても旧版を保つこと、修正して新版を生成すると旧版の選択からは TODO を登録できないことを検査します。再読込後に未査読の候補を選択解除し、選んだ要再査読の一件だけが会話の TODO に残ることをサーバーで確かめます。画像は `literature-review-preserved.png`、`literature-review-outdated.png`、`literature-review-selected.png`、`literature-review-created.png` です。

リッチ文書の試作は `bash scripts/shot.sh --rich-document <出力先>` で確認できます。専用 Xvfb で `fuzukue-client` を起動し、コピーした架空の文書を使って資料への移動、固定図、左右入替、狭幅表示、ノード位置の保存を検証します。

`bash scripts/shot.sh --fuzukue-client <出力先>` は、取り込みが止まったジョブカードと再試行ボタンを `fuzukue-client-integration-stopped.png` に撮影します。利用枠については、Claude が警告色になるタイトルバーを `fuzukue-client-rate-limits.png` に、タップして開く詳細を `fuzukue-client-rate-limit-details.png` に保存します。

`FUZUKUE_SHOT_CONNECTION_PICKER=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、「接続先を選ぶ」を開いた画面と「戻る」で同じ会話に戻った画面を `fuzukue-client-connection-picker.png` と `fuzukue-client-connection-back.png` に保存します。初回起動では「戻る」が表示されないこと、Esc や接続確認中の「戻る」で現在の接続と下書きが保たれること、別の接続先に切り替わることをローカルのフィクスチャで検証します。

`FUZUKUE_SHOT_DIRECTORY_REVIEW=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、Mac の作業先の承認カードを `mac-directory-review.png` に保存します。架空のパスと作業先 ID を使い、承認・却下の両方が表示されるまで待ちます。実際の実行許可は変更しません。

`FUZUKUE_SHOT_FOLLOWUPS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、架空の会話で進行中の作業と承認待ちの作業を `desk-activity.png` に、ツール実行中の送信待ち一覧を `desk-followups.png` に保存します。先頭のメッセージを開いた編集欄は `desk-followup-edit.png`、狭い画面での受付の承認待ちは `desk-approval.png` で確認できます。割り込み後も作業の一覧と停止対象が変わらず、通常幅と狭い画面で各行が重ならないことを検査します（`desk-steering.png`、`desk-steering-narrow.png`）。狭い画面で完了時の一覧の消去（`desk-complete-narrow.png`）と、次の作業の実行中、停止中、停止後の状態（`desk-running-narrow.png`、`desk-stopping-narrow.png`、`desk-stopped-narrow.png`）も確認します。承認と取り込み再試行の対象選択は `desk-batch-approval.png` と `desk-batch-integration.png` に保存します。プロバイダーには接続しません。

`FUZUKUE_SHOT_CONTEXT=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、架空の会話の使用率をタップし、手動圧縮のメニュー、処理中、失敗、圧縮後の使用率待ちを `context-menu.png`、`context-running.png`、`context-failed.png`、`context-awaiting.png` に保存します。選択前の送信抑止、履歴・TODO・下書きの保持、圧縮中と完了後の Dev の再起動保留理由も確認します。プロバイダーには接続しません。

`FUZUKUE_SHOT_CHAT_FOLLOWUP=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/fuzukue-chat` は、架空のユーザー発言と AI の返信の一部をドラッグして Ctrl+C でコピーします。ユーザー発言では日本語と前後の空白を含む原文、返信では選択した太字の Markdown 記法を照合し、`chat-user-selection.png` と `chat-reply-selection.png` に保存します。ユーザー発言の全文は右クリックメニューからコピーできます。返信中は入力欄のボタンが 1 つだけ表示されます。文字や添付があれば送信、空欄や空白だけなら停止に切り替わります。対応する接続先では、送信ボタンを右クリックし「返答のあとに送信」を選ぶと、編集や取り消しのできる送信待ち一覧に追加できます。添付のアップロード中や失敗時は送信が無効になります。空白だけの Ctrl+Enter、IME 変換中の Ctrl+Enter、送信の連打で返信が止まらず、重複も発生しないことを検査します。Ctrl+Enter とクリックで追記を 2 件送信し、入力を消してから現在の返信を停止します。送信待ちの順序と停止後に書いた下書きも照合します。入力中、空欄、配信後の画面は順に `chat-followups-queued.png`、`chat-followups-stop.png`、`chat-followups-delivered.png` です。受付の応答だけを模擬し、送信待ちには実際の会話ストアを使います。英語は `FUZUKUE_HARNESS_LANG=en` で確認します。実機では Mac の Cmd+C と Cmd+Enter、Windows の Ctrl+C と Ctrl+Enter、両方の IME 変換中の送信抑止も確認します。

通常のシナリオでは、チャットの入力欄と履歴、読み取り専用文書に上下キーの押下とリピートを送ります。1 回ごとにウィンドウの行高とスクロール量を照合し、入力欄のフォーカス、改行・折り返し、選択、IME の変換中、末尾の追従と過去の履歴を追加した後の表示位置を検査します。チャットで上に 3 行移動する前後を `arrows-chat-before.png` と `arrows-chat-after.png` に、文書で下に 2 行移動する前後を `arrows-document-before.png` と `arrows-document-after.png` に保存します。

`FUZUKUE_SHOT_DEV_UPDATE=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、ZnO 専用の更新通知、下書きがある状態での保留、切り戻しの表示を `dev-update-available.png`、`dev-update-deferred.png`、`dev-update-rollback.png` に保存します。通知を閉じた後の再接続で再表示しないことも確かめます。同じシナリオで、ZnO の HEAD 更新要求、ビルド、両端末の保留理由、メニューを閉じた通知、HNO3 切替後の ZnO の保留、失敗、HNO3 の表示を `dev-head-{request,build,wait,banner,promoted,error,host}.png` に保存します。ZnO の接続待ちと、HNO3 での中継再起動待ち、再起動上限、端末確認の再試行中にローカル版へ切り替えられる状態は `dev-head-relay-{offline,wait,error,local}.png` に保存します。テスト用メタデータを使用し、ダウンロード・交換は行いません。

`FUZUKUE_SHOT_CHAT_MARKDOWN=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、利用者の発言から返信の太字の途中までドラッグした画面を `chat-markdown-selection.png` に保存します。Ctrl+C の結果に空行と強調記号が含まれること、利用者の発言を全選択すると入力どおりにコピーできることも検査します。

同じシナリオで、Markdown の貼り付け、取り消し、やり直しの後に入力原文を照合します。太字の表示は `chat-input-bold.png`、太字の内側にカーソルを置いた編集状態は `chat-input-bold-edit.png`、コードブロックは `chat-input-code.png`、日本語の見出し、箇条書き、リンクは `chat-input-japanese.png` に保存します。送信待ちの編集欄は `FUZUKUE_SHOT_FOLLOWUPS=1` の `desk-followup-edit.png` で確認できます。Windows 実機では日本語 IME の候補ウィンドウが強調記号を表示した後もカーソルに追従することを確認します。

`FUZUKUE_SHOT_CHAT_LINKS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、通常のチャット返信に Markdown リンクを表示します。絶対パスの `DELIVERY.md`、日本語と空白を含む PNG の `file:` URL、ワークスペース相対パスをクリックまたはタップし、右ペインのプレビューを `chat-link-delivery.png`、`chat-link-image.png`、`chat-link-relative.png` に保存します。存在しないファイルの案内は `chat-link-unavailable.png` で確認できます。

HTTP と HTTPS は隔離した PATH の `xdg-open` に渡った引数を検査します。実際のブラウザーは起動しません。右クリックとドラッグ選択で開かないことを検査し、選択中の画面を `chat-link-selection.png` に撮影します。未対応のリンクとブラウザー起動失敗の案内は `chat-link-unsupported.png` と `chat-link-browser-error.png` で確認できます。Windows 実機では既定ブラウザーの起動、タッチの長押し、複数環境の選択、別端末からの認証接続で同じホストのファイルが表示されることを確認します。

`FUZUKUE_SHOT_FILES=1 bash scripts/shot.sh --fuzukue-client <出力先>` は、
「ファイル」メニューから Files タブを開き、フィクスチャの「観測 Notes」
フォルダーにある UTF-8 テキストをプレビューします。メインペインを
`files-main.png` に、右ペインの一覧を `files-right-listing.png` に保存します。
右ペインで別のファイルを選択し、Enter で開いて両方のプレビューを `files-right.png` に保存します。
全体設定で UI フォントを 14 px、編集用フォントを 18 px に変更して `global-font-settings.png` に、メインペインを 20 px、右ペインを 12 px に設定した一覧とプレビューを `files-font-override.png` に保存します。

標準のクライアントシナリオでは、送信直後の表示を `fuzukue-client-thinking-before-reply.png` に、狭幅で作業中・未着手・完了の手順と承認待ちのワーカーを同時に表示した例を `fuzukue-client-thinking-tasks-narrow.png` に保存します。後者は架空の進捗スナップショットを使い、作業の行が入力欄や操作ボタンの領域にはみ出さないことを確認します。

`bash scripts/shot.sh --fuzukue-client <出力先>` は、GitHub のフィクスチャで編集可能な不具合報告を `fuzukue-client-github-report-preview.png` に、会話に紐づけた Issue と返信欄を `fuzukue-client-github-issue-thread.png` に撮影します。新着 Issue の受信設定、受信箱、転送前の確認画面は、それぞれ `fuzukue-client-github-intake.png`、`fuzukue-client-github-inbox.png`、`fuzukue-client-github-review.png` に保存します。

論文の閲覧レイアウトは `bash scripts/shot.sh --rich-document-reader <出力先>` で確認できます。架空の文書を使い、目次からの移動、折りたたみと参照位置の復元、狭幅の目次、ファイルが書き換わらないことを検証します。日本語の操作文言は `FUZUKUE_HARNESS_LANG=ja` で表示できます。

複数の閲覧文書の初期表示は `bash scripts/shot.sh --rich-document-reader-corpus <文書ディレクトリ> <出力先>` で確認できます。ディレクトリ直下の Markdown を通常のリーダーで開き、1440 × 900 と 420 × 900 の PNG を文書ごとに保存します。画像は文書からの相対パスで参照します。

文書と会話の縦タブは `bash scripts/shot.sh --fuzukue-client-tabs <出力先>` で確認できます。隔離した文書と会話を使い、以前のローカルタブの移行、`--document` での起動、Toryo と配下のフォルダーの選択、同じ文書 ID での再オープン、未保存時の確認、切断後のクローズ要求の再送、クライアント再起動時のタブ一覧の読み込み、Ctrl+Shift+T での復元を検証します。

`bash scripts/shot.sh --fuzukue-client-latency <出力先>` は、隔離した実サーバーで各 43,200 イベントの会話 2 件とメモを 9 回切り替え、`remote-chat.png` と `remote-memo.png` を保存します。クリックから選択、正しい末尾の表示、描画完了までの経過時間を `tab_switch` にミリ秒で出力します。`tab_transport` の `hello` は起動時を含む接続数です。Python 3 のループバック中継で新規接続に `FUZUKUE_SHOT_CONNECT_MS`（既定 240）、各往復に `FUZUKUE_SHOT_RTT_MS`（既定 80）の遅延を加えます。実際の TLS 認証や Tailscale 回線は使用しません。

`FUZUKUE_SHOT_TAB_STRESS=1` を付けると、計測後に連続クリック、購読開始前後の更新、別端末で閉じたタブの再オープンも検証します。接続数にはこの追加操作も含まれます。

`FUZUKUE_SHOT_IO_PROFILE=1` でメモの連続読み取りと 4 MiB の添付の送受信を追加できます。`FUZUKUE_TRACE_MS=1` で通信とデータベースの所要時間を記録し、`python3 scripts/latency-report.py --buckets <ログファイル>` で 1 ms ごとに集計します。測定条件と読み方は [通信と操作の遅延](communication-latency.md) を参照してください。

`FUZUKUE_SHOT_MODEL_PROFILE=1` では、片方の CLI だけに 600 ms の遅延を入れたフィクスチャを使います。チャット設定を開いたときの保存値、最初の候補、全候補の表示を `model_settings` に記録し、`model-settings-partial.png` と `model-settings-ready.png` を保存します。再度開いたときのキャッシュ利用も検証します。

文書のソース切り替えと右資料ペインは `bash scripts/shot.sh --fuzukue-client-editor <出力先>` で確認できます。Toryo 上の架空の文書、PDF、画像を使い、上部ツールバー、ソース表示、資料ペインの文書別設定、タブを閉じて開き直したときの復元を検証します。クライアント側にコピーのないパスを `--document` で開き、保存時の競合、復旧通知、資料の再読み込みも確認します。

`scripts/shot.sh tests/shots/save-conflict.json` は、原稿に外部の変更を加え、保存時の競合、差分、下書きのコピーと TeX の子ファイルの競合を検査します。

原稿に外部の変更を加えた後、保存時の競合を `document-save-conflict.png`、差分を `document-save-compare.png`、下書きのコピーの保存先を `document-save-copy.png` に撮影します。コピーが手元の編集内容と一致し、再読み込みで外部の変更が反映されることも検査します。TeX の子ファイルの競合と差分は `paper-editor-child-conflict.png` に保存します。

同じシナリオでファイル一覧から `paper-editor.tex` を開き、SudaRe が `\input` と `\include` の両方の数式を表示することを確認します。`paper-editor-numbering.png` では、節 1 と小節 1.1、ファイルをまたぐ前方参照、補題 1.1、式 (1) と (2)、未解決の参照 `??` を確認します。`align` の `\notag` を付けた行には番号が付きません。

右ペインに PDF を開いた原稿を `paper-editor-preview.png` に撮影します。別行立て数式の上でボタンを押した時点、ドラッグ中、ボタンを離した時点のすべてで組版を維持し、選択した数式を区切り記号ごとコピーできることを検査します（`paper-editor-selection.png`）。Shift による選択、長押し、ドラッグして始点に戻る操作、ファイルをまたぐ置換の拒否、本文の IME 入力、表題の編集と取り消しも確認します。

同じ原稿タブで数式をクリックし、その式だけを TeX で表示した画面を `paper-editor-inline-tex.png` に撮影します。式の一部を選択して書き換え、取り消しとやり直しを経て、本文に戻った画面が `paper-editor-retypeset.png` です。Ctrl+S で保存した後は `\input` 先の変更範囲と、主原稿および `\include` 先の内容・更新時刻が変わらないことを検査し、`paper-editor-saved.png` に撮影します。ツールバーから明示的に開いたソースには、主原稿のプリアンブルと読み込み命令がそのまま残ります。最後に、子ファイルの外部変更があるときに保存しても下書きと外部の内容が保たれ、編集を取り消すと外部変更が反映されることを確認します。

数式の置換に日本語を含む分数を使う場合は `scripts/shot.sh tests/shots/sudare-japanese-editor.json`、行列なら `scripts/shot.sh tests/shots/sudare-structural-edit.json` を実行します。置換直後の画面は `paper-editor-replacement.png` です。

`--fuzukue-client-editor` シナリオの最後で [Beamer 編集](beamer.md) も検証します。使い捨ての slides.tex で段落の移動と交換、項目の移動、既存の自由配置と変換した段落のドラッグ、取り消しとやり直し、ページ順変更、保存と再オープンを行います。出力は `beamer-slides.png`、`beamer-move.png`、`beamer-swap.png`、`beamer-positioned.png`、`beamer-reopened.png` です。Windows 実機ではスワイプと長押しドラッグの区別、ペン操作、IME の確定位置も確認します。

`FUZUKUE_SHOT_CITATIONS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-editor <出力先>` は引用検索と挿入、診断、引用箇所への移動を検証します。複数キーのうちカーソル位置のキーから主原稿へ移動した後、検索結果の件数（`citation-counts.png`）をクリックしてファイル別の一覧（`citation-locations.png`）を開きます。「文献の主張と対応群」を開き、架空の文献と校合ストアから読み込んだ主張、版の候補、査読者不明の来歴と対応群を `citation-literature.png` に保存します。引用箇所へ戻り、読み込み先の章で該当キーを選択した画面を `citation-jump.png` に保存します。

Toryo の Linux テストで出力先を省略した場合、エディタのシナリオは終了後も画像を確認できるよう、共有ビルド領域の `/build/target/editor-shots.XXXXXXXX/` に撮影します。同じ条件で `--fuzukue-client` のフィクスチャは `/build/target/client-shots.XXXXXXXX/` に保存します。実際のディレクトリ名は実行ごとに標準出力に表示されます。

「フォルダーを開く…」と「新しいファイル…」は、`FUZUKUE_HARNESS_LANG=ja scripts/shot.sh tests/shots/folder-actions.json` で確認できます。画像名は `dev-folder-*.png` です。メインメニュー（`menu`）からフォルダーをたどって「このフォルダーを開く」を選び（`open`）、サイドバーのメニュー（`sidebar`）から「新しいファイル…」を開きます。作成先だけを並べた最初の列（`root`）、ホバーで子と孫の列を表示した状態（`new`）、作成先のパスと名前入力（`name`）、同名エラー（`error`）、名前を直して開いたファイル（`created`）を確認できます。

`scripts/shot.sh tests/shots/open-file.json` ではタイトルバーの「ファイル」から「ファイルを開く…」を選びます。登録済みのフォルダーとワークスペースの一覧を `dev-file-roots.png`、`Notes` → `Archive` とたどった状態を `dev-file-open.png`、さらに `Drafts` を展開した状態を `dev-file-deep.png`、`main.tex` を開いた画面を `dev-file-opened.png` に保存します。Ctrl+O から長い一覧の末尾に移動し、Esc で検索欄にフォーカスが戻ることと、検索画面からも同じメニューで文書を開けることを確認します。

どちらのシナリオでも列の位置、既存ファイルの内容、ソースの編集と保存、タップと Esc、矢印キーと Enter でのワークスペース直下への作成も検査します。`folder-actions.json` では画像の編集不可の案内を `dev-folder-uneditable.png` に保存します。英語では `FUZUKUE_HARNESS_LANG=en` と別の出力先を指定します。Windows 実機では IME の変換確定、タッチでの階層移動、認証済みの別端末から作成したファイルの保存と再読み込みを確認してください。

ファイル名変更は `FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client-rename <出力先>` で確認できます。日本語は `FUZUKUE_HARNESS_LANG=ja` と別の出力先を指定します。同じフィクスチャに新しいクライアントプロセスを接続し直してタブの復元まで検証します。比較項目は [ファイル名変更の GUI 比較](editor-tabs-design.md#ファイル名変更の-gui-比較) を参照してください。

サーバー再起動をまたぐタブの動作は `bash scripts/shot.sh --fuzukue-client-restart <出力先>` で確認できます。ハーネスがフィクスチャサーバーと実サーバー（Toryo フィクスチャ付き）を起動・停止し、再起動後の会話の履歴と結果、メモ、文書の検索、Ctrl+Shift+T での復元、未保存時の確認を検証します。続いてウィンドウごとに接続を切り、下書きや保存中のタブが保護されること、最終利用を 8 日前にしたほかのタブが切断中の再起動で閉じること、切断中に初めて入力した下書きが元の ID で復旧すること、明示して閉じたタブが閉じたままになること、保存後に新しいクライアントプロセスで復元できることを確かめます。隔離した実サーバーのデータベースは `python3` で読み書きし、Toryo の Unix ソケットは `/tmp` に置きます。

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

`python3 -I -B scripts/test-dev-resident.py` と `python3 -I -B scripts/test-dev-mac.py` は一時ホームで監督プロセスの動作と plist の作成・削除を検証します。実際のログイン項目やウィンドウは操作しません。

Mac 実機ではテスト用の標準ユーザーで次を確認します。

最初に常駐をオフにした状態で Finder から開きます。起動から 30 秒後にも履歴を開けること、`sh scripts/doctor-mac.sh` で `Toryo listening` と表示されること、`~/.fuzukue-dev/launcher.log` で接続拒否が増え続けていないことを確認します。⌘Q で終了し、両サーバーが停止したらもう一度開いて同じ確認を繰り返します。バンドル内のスクリプトを直接実行すると Finder 経由の起動と終了を検証できません。

1. インストール直後は「全体設定」の「常駐する」がオフで、開発版のログイン項目がないことを確認します。「常駐する」と「ログイン時に Dev を起動する」をオンにして設定を開き直し、登録がそのユーザーに限られていることを確認します。
2. ログアウトして再ログインします。ウィンドウが開かず、アクティビティモニタで開発版の `fuzukue-server` と `toryo-server` が各 1 プロセスだけ動いていることを確認し、PID を記録します。
3. Finder から開き、テスト用の仕事を開始して最後のウィンドウを閉じます。Dock から開き直し、同じ PID で仕事の進捗・結果が見えることを確認します。⌘Q でも繰り返し、連続して開いても画面とプロセスが重複しないことを確認します。
4. 「新版で再起動」と「前の版に戻す」では、ウィンドウを閉じた後、作業完了を待って指定した版に一度だけ切り替わることを確認します。再起動を選ばずに閉じた場合は、画面が勝手に開かないことも確認します。
5. 作業中に両方をオフにして閉じ、仕事の完了後に両プロセスが終了すること、次のログインでは自動起動しないことを確認します。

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
