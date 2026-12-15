# Linux で Workbench の画面を確認する

`scripts/shot.sh` は Linux 上に専用の仮想 X11 ディスプレイ（Xvfb）を起動します。実際の GPUI Workbench を描画し、WebSocket で secretaire に接続して JSON シナリオを再生します。WSL でも Windows のデスクトップにはウィンドウが出ません。

実クライアントの「画面を撮る」は、利用者の作業台を添付・メモ・報告に使う機能です。ヘッドレス撮影は隔離した画面で UI を検証するための機能です（[画面写真の設計](../cards/design/client-screenshots.md)）。

## 実行方法

リッチ文書の試作は `bash scripts/shot.sh --rich-document <出力先>` で確認できます。専用 Xvfb で `fuzukue-client` を起動し、コピーした架空の文書を使って資料への移動、固定図、左右入替、狭幅表示、ノード位置の保存を検証します。

`bash scripts/shot.sh --fuzukue-client <出力先>` は、取り込みが止まったジョブカードと再試行ボタンを `fuzukue-client-integration-stopped.png` に撮影します。利用枠については、Claude が警告色になるタイトルバーを `fuzukue-client-rate-limits.png` に、タップして開く詳細を `fuzukue-client-rate-limit-details.png` に保存します。

`FUZUKUE_SHOT_CONNECTION_PICKER=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、「接続先を選ぶ」を開いた画面と「戻る」で同じ会話に戻った画面を `fuzukue-client-connection-picker.png` と `fuzukue-client-connection-back.png` に保存します。初回起動では「戻る」が表示されないこと、Esc や接続確認中の「戻る」で現在の接続と下書きが保たれること、別の接続先に切り替わることをローカルのフィクスチャで検証します。

`FUZUKUE_SHOT_DIRECTORY_REVIEW=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、Mac の作業先の承認カードを `mac-directory-review.png` に保存します。架空のパスと作業先 ID を使い、承認・却下の両方が表示されるまで待ちます。実際の実行許可は変更しません。

`FUZUKUE_SHOT_FOLLOWUPS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、架空の会話で進行中の作業と承認待ちの作業を `desk-activity.png` に、ツール実行中の送信待ち一覧を `desk-followups.png` に保存します。先頭のメッセージを開いた編集欄は `desk-followup-edit.png`、狭い画面での受付の承認待ちは `desk-approval.png` で確認できます。未対応の接続先での送信抑止、編集をやめた後の表示、応答終了時の表示の消去も検査します。プロバイダーには接続しません。

`FUZUKUE_SHOT_CONTEXT=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、架空の会話の使用率をタップし、手動圧縮のメニュー、処理中、失敗、圧縮後の使用率待ちを `context-menu.png`、`context-running.png`、`context-failed.png`、`context-awaiting.png` に保存します。選択前の送信抑止、履歴・TODO・下書きの保持、圧縮中と完了後の Dev の再起動保留理由も確認します。プロバイダーには接続しません。

通常のシナリオでは、チャットの入力欄と履歴、読み取り専用文書に上下キーの押下とリピートを送ります。1 回ごとにウィンドウの行高とスクロール量を照合し、入力欄のフォーカス、改行・折り返し、選択、IME の変換中、末尾の追従と過去の履歴を追加した後の表示位置を検査します。チャットで上に 3 行移動する前後を `arrows-chat-before.png` と `arrows-chat-after.png` に、文書で下に 2 行移動する前後を `arrows-document-before.png` と `arrows-document-after.png` に保存します。

`FUZUKUE_SHOT_DEV_UPDATE=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、ZnO 専用の更新通知、下書きがある状態での保留、切り戻しの表示を `dev-update-available.png`、`dev-update-deferred.png`、`dev-update-rollback.png` に保存します。通知を閉じた後の再接続で再表示しないことも確かめます。同じシナリオで、ZnO の HEAD 更新要求、ビルド、両端末の保留理由、メニューを閉じた通知、HNO3 切替後の ZnO の保留、失敗、HNO3 の表示を `dev-head-{request,build,wait,banner,promoted,error,host}.png` に保存します。ZnO の接続待ちと、HNO3 での中継再起動待ち、再起動上限、端末確認の再試行中にローカル版へ切り替えられる状態は `dev-head-relay-{offline,wait,error,local}.png` に保存します。テスト用メタデータを使用し、ダウンロード・交換は行いません。

`FUZUKUE_SHOT_CHAT_MARKDOWN=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、利用者の発言から返信の太字の途中までドラッグした画面を `chat-markdown-selection.png` に保存します。Ctrl+C の結果に空行と強調記号が含まれること、利用者の発言を全選択すると入力どおりにコピーできることも検査します。

同じシナリオで、Markdown の貼り付け、取り消し、やり直しの後に入力原文を照合します。太字の表示は `chat-input-bold.png`、太字の内側にカーソルを置いた編集状態は `chat-input-bold-edit.png`、コードブロックは `chat-input-code.png`、日本語の見出し、箇条書き、リンクは `chat-input-japanese.png` に保存します。送信待ちの編集欄は `FUZUKUE_SHOT_FOLLOWUPS=1` の `desk-followup-edit.png` で確認できます。Windows 実機では日本語 IME の候補ウィンドウが強調記号を表示した後もカーソルに追従することを確認します。

`FUZUKUE_SHOT_CHAT_LINKS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client <出力先>` は、通常のチャット返信に Markdown リンクを表示します。絶対パスの `DELIVERY.md`、日本語と空白を含む PNG の `file:` URL、ワークスペース相対パスをクリックまたはタップし、右ペインのプレビューを `chat-link-delivery.png`、`chat-link-image.png`、`chat-link-relative.png` に保存します。存在しないファイルの案内は `chat-link-unavailable.png` で確認できます。

HTTP と HTTPS は隔離した PATH の `xdg-open` に渡った引数を検査します。実際のブラウザーは起動しません。右クリックとドラッグ選択で開かないことを検査し、選択中の画面を `chat-link-selection.png` に撮影します。未対応のリンクとブラウザー起動失敗の案内は `chat-link-unsupported.png` と `chat-link-browser-error.png` で確認できます。Windows 実機では既定ブラウザーの起動、タッチの長押し、複数環境の選択、別端末からの認証接続で同じホストのファイルが表示されることを確認します。

`FUZUKUE_SHOT_FILES=1 bash scripts/shot.sh --fuzukue-client <出力先>` は、
「ファイル」メニューから Files タブを開き、フィクスチャの「観測 Notes」
フォルダーにある UTF-8 テキストをプレビューします。メインペインを
`files-main.png` に、両方のペインを開いた状態を `files-right.png` に保存します。
全体設定で UI フォントを 14 px、編集用フォントを 18 px に変更して `global-font-settings.png` に、メインペインを 20 px、右ペインを 12 px に設定した一覧とプレビューを `files-font-override.png` に保存します。

同じコマンドは、GitHub のフィクスチャで編集可能な不具合報告を `fuzukue-client-github-report-preview.png` に、会話に紐づけた Issue と返信欄を `fuzukue-client-github-issue-thread.png` に撮影します。新着 Issue の受信設定、受信箱、転送前の確認画面は、それぞれ `fuzukue-client-github-intake.png`、`fuzukue-client-github-inbox.png`、`fuzukue-client-github-review.png` に保存します。

論文の閲覧レイアウトは `bash scripts/shot.sh --rich-document-reader <出力先>` で確認できます。架空の文書を使い、目次からの移動、折りたたみと参照位置の復元、狭幅の目次、ファイルが書き換わらないことを検証します。日本語の操作文言は `FUZUKUE_HARNESS_LANG=ja` で表示できます。

複数の閲覧文書の初期表示は `bash scripts/shot.sh --rich-document-reader-corpus <文書ディレクトリ> <出力先>` で確認できます。ディレクトリ直下の Markdown を通常のリーダーで開き、1440 × 900 と 420 × 900 の PNG を文書ごとに保存します。画像は文書からの相対パスで参照します。

文書と会話の縦タブは `bash scripts/shot.sh --fuzukue-client-tabs <出力先>` で確認できます。隔離した文書と会話を使い、以前のローカルタブの移行、`--document` での起動、Toryo と配下のフォルダーの選択、同じ文書 ID での再オープン、未保存時の確認、切断後のクローズ要求の再送、クライアント再起動時のタブ一覧の読み込み、Ctrl+Shift+T での復元を検証します。

`bash scripts/shot.sh --fuzukue-client-latency <出力先>` は、隔離した実サーバーで各 43,200 イベントの会話 2 件とメモを 9 回切り替え、`remote-chat.png` と `remote-memo.png` を保存します。クリックから選択、正しい末尾の表示、描画完了までの経過時間を `tab_switch` にミリ秒で出力します。`tab_transport` の `hello` は起動時を含む接続数です。Python 3 のループバック中継で新規接続に `FUZUKUE_SHOT_CONNECT_MS`（既定 240）、各往復に `FUZUKUE_SHOT_RTT_MS`（既定 80）の遅延を加えます。実際の TLS 認証や Tailscale 回線は使用しません。

`FUZUKUE_SHOT_TAB_STRESS=1` を付けると、計測後に連続クリック、購読開始前後の更新、別端末で閉じたタブの再オープンも検証します。接続数にはこの追加操作も含まれます。

`FUZUKUE_SHOT_IO_PROFILE=1` でメモの連続読み取りと 4 MiB の添付の送受信を追加できます。`FUZUKUE_TRACE_MS=1` で通信とデータベースの所要時間を記録し、`python3 scripts/latency-report.py --buckets <ログファイル>` で 1 ms ごとに集計します。測定条件と読み方は [通信と操作の遅延](communication-latency.md) を参照してください。

`FUZUKUE_SHOT_MODEL_PROFILE=1` では、片方の CLI だけに 600 ms の遅延を入れたフィクスチャを使います。チャット設定を開いたときの保存値、最初の候補、全候補の表示を `model_settings` に記録し、`model-settings-partial.png` と `model-settings-ready.png` を保存します。再度開いたときのキャッシュ利用も検証します。

文書のソース切り替えと右資料ペインは `bash scripts/shot.sh --fuzukue-client-editor <出力先>` で確認できます。Toryo 上の架空の文書、PDF、画像を使い、上部ツールバー、ソース表示、資料ペインの文書別設定、タブを閉じて開き直したときの復元を検証します。クライアント側にコピーのないパスを `--document` で開き、保存時の競合、復旧通知、資料の再読み込みも確認します。

`FUZUKUE_SHOT_CITATIONS=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-editor <出力先>` は引用検索と挿入、診断、引用箇所への移動を検証します。複数キーのうちカーソル位置のキーから主原稿へ移動した後、検索結果の件数（`citation-counts.png`）をクリックしてファイル別の一覧（`citation-locations.png`）を開きます。「文献の主張と対応群」を開き、架空の文献と校合ストアから読み込んだ主張、版の候補、査読者不明の来歴と対応群を `citation-literature.png` に保存します。引用箇所へ戻り、読み込み先の章で該当キーを選択した画面を `citation-jump.png` に保存します。

原稿に外部の変更を加えた後、保存時の競合を `document-save-conflict.png`、差分を `document-save-compare.png`、下書きのコピーの保存先を `document-save-copy.png` に撮影します。コピーが手元の編集内容と一致し、再読み込みで外部の変更が反映されることも検査します。TeX の子ファイルの競合と差分は `paper-editor-child-conflict.png` に保存します。

同じシナリオでファイル一覧から `paper-editor.tex` を開き、SudaRe が `\input` と `\include` の両方の数式を表示することを確認します。`paper-editor-numbering.png` では、節 1 と小節 1.1、ファイルをまたぐ前方参照、補題 1.1、式 (1) と (2)、未解決の参照 `??` を確認します。`align` の `\notag` を付けた行には番号が付きません。

右ペインに PDF を開いた原稿を `paper-editor-preview.png` に撮影します。別行立て数式の上でボタンを押した時点、ドラッグ中、ボタンを離した時点のすべてで組版を維持し、選択した数式を区切り記号ごとコピーできることを検査します（`paper-editor-selection.png`）。Shift による選択、長押し、ドラッグして始点に戻る操作、ファイルをまたぐ置換の拒否、本文の IME 入力、表題の編集と取り消しも確認します。

同じ原稿タブで数式をクリックし、その式だけを TeX で表示した画面を `paper-editor-inline-tex.png` に撮影します。式の一部を選択して書き換え、取り消しとやり直しを経て、本文に戻った画面が `paper-editor-retypeset.png` です。Ctrl+S で保存した後は `\input` 先の変更範囲と、主原稿および `\include` 先の内容・更新時刻が変わらないことを検査し、`paper-editor-saved.png` に撮影します。ツールバーから明示的に開いたソースには、主原稿のプリアンブルと読み込み命令がそのまま残ります。最後に、子ファイルの外部変更があるときに保存しても下書きと外部の内容が保たれ、編集を取り消すと外部変更が反映されることを確認します。

Toryo の Linux テストで出力先を省略した場合、エディタのシナリオは終了後も画像を確認できるよう、共有ビルド領域の `/build/target/editor-shots.XXXXXXXX/` に撮影します。同じ条件で `--fuzukue-client` のフィクスチャは `/build/target/client-shots.XXXXXXXX/` に保存します。実際のディレクトリ名は実行ごとに標準出力に表示されます。

「フォルダーを開く…」と「新しいファイル…」は次のコマンドで確認できます。Workbench ではコピーしたプロジェクトと secretaire、Dev クライアントでは使い捨ての Toryo と fuzukue-server を使います。

```sh
bash scripts/shot.sh examples/lab tests/shots/folder-actions.json <Workbench出力先>
FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-folder-actions <Dev出力先>
```

Workbench の画像名は `folder-actions-*.png`、Dev の画像名は `dev-folder-*.png` です。メインメニュー（`menu`）からフォルダーをたどって「このフォルダーを開く」を選び（`open`）、サイドバーのメニュー（`sidebar`）から「新しいファイル…」を開きます。作成先だけを並べた最初の列（`root`）、ホバーで子と孫の列を表示した状態（`new`）、作成先のパスと名前入力（`name`）、同名エラー（`error`）、名前を直して開いたファイル（`created`）を確認できます。

Dev では、同じシナリオでタイトルバーの「ファイル」から「ファイルを開く…」を選びます。登録済みのフォルダーとワークスペースの一覧を `dev-file-roots.png`、`Notes` → `Archive` とたどった状態を `dev-file-open.png`、さらに `Drafts` を展開した状態を `dev-file-deep.png`、`main.tex` を開いた画面を `dev-file-opened.png` に保存します。Ctrl+O から長い一覧の末尾に移動し、Esc で検索欄にフォーカスが戻ることと、検索画面からも同じメニューで文書を開けることを確認します。

Dev では列の位置、既存ファイルの内容、ソースの編集と保存、タップと Esc、矢印キーと Enter でのワークスペース直下への作成も検査します。画像の編集不可の案内は `dev-folder-uneditable.png` に保存します。英語では `FUZUKUE_HARNESS_LANG=en` と別の出力先を指定します。Windows 実機では IME の変換確定、タッチでの階層移動、認証済みの別端末から作成したファイルの保存と再読み込みを確認してください。

ファイル名変更は `FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client-rename <出力先>` で確認できます。日本語は `FUZUKUE_HARNESS_LANG=ja` と別の出力先を指定します。同じフィクスチャに新しいクライアントプロセスを接続し直してタブの復元まで検証します。比較項目は [ファイル名変更の GUI 比較](editor-tabs-design.md#ファイル名変更の-gui-比較) を参照してください。

サーバー再起動をまたぐタブの動作は `bash scripts/shot.sh --fuzukue-client-restart <出力先>` で確認できます。ハーネスがフィクスチャサーバーと実サーバー（Toryo フィクスチャ付き）を起動・停止し、再起動後の会話の履歴と結果、メモ、文書の検索、Ctrl+Shift+T での復元、未保存時の確認を検証します。続いてウィンドウごとに接続を切り、下書きや保存中のタブが保護されること、最終利用を 8 日前にしたほかのタブが切断中の再起動で閉じること、切断中に初めて入力した下書きが元の ID で復旧すること、明示して閉じたタブが閉じたままになること、保存後に新しいクライアントプロセスで復元できることを確かめます。隔離した実サーバーのデータベースは `python3` で読み書きし、Toryo の Unix ソケットは `/tmp` に置きます。

Debian / Ubuntu では、通常の Rust・C ビルド環境に加えて次のパッケージが必要です。

```sh
sudo apt install xvfb xauth x11-utils imagemagick python3 libvulkan1 mesa-vulkan-drivers \
  pkg-config libfontconfig-dev libxcb1 libxkbcommon0 libxkbcommon-x11-0 \
  fonts-ipaexfont-gothic fonts-ipaexfont-mincho fonts-dejavu-core fonts-dejavu-mono
```

撮影前に、撮影と同じ環境で `bash scripts/shot.sh --check-deps` を実行できます。ビルドせずに、必要なコマンドと共有ライブラリ、ソケット、必須フォント 7 ファイルと Lavapipe の ICD の読み取り、専用 Xvfb への接続を確認します。Vulkan での描画は撮影時に確認します。

Toryo の Linux 版で検証するときは、このコマンドをプロジェクトのテストに指定し、`run_tests` で実行します。設定したテストのサンドボックスでは、IPAex Gothic、IPAex Mincho、DejaVu の各ディレクトリ、XKB のデータと Lavapipe の ICD ファイルを読み取り専用でマウントします。WSL で読めるファイルがテスト内で見えない場合は、起動中の Toryo のバージョンを確認してください。`crates/toryo-core/src/linux.rs` の変更を反映するには、更新版の Toryo を起動してから再度確認します。

```sh
scripts/shot.sh examples/lab tests/shots/chat.json
scripts/shot.sh examples/lab tests/shots/chat-live.json
scripts/shot.sh examples/lab tests/shots/xml-components.json
scripts/shot.sh examples/lab tests/shots/ui-kit.json
scripts/shot.sh examples/lab tests/shots/reply-flowchart.json
scripts/shot.sh examples/lab tests/shots/tiers.json
scripts/shot.sh examples/lab tests/shots/trash.json
scripts/shot.sh examples/lab tests/shots/rewrite.json
scripts/shot.sh examples/lab tests/shots/composer.json
scripts/shot.sh examples/lab tests/shots/sidebar.json
scripts/shot.sh examples/lab tests/shots/file-browser-tree.json
scripts/shot.sh examples/lab tests/shots/folder-actions.json
scripts/shot.sh examples/lab tests/shots/distribution.json
scripts/shot.sh examples/lab tests/shots/self-update.json
scripts/shot.sh examples/lab tests/shots/library.json
scripts/shot.sh examples/extensions tests/shots/extensions.json
scripts/shot.sh examples/lab tests/shots/memos.json
scripts/shot.sh examples/lab tests/shots/review-reports.json
scripts/shot.sh examples/lab tests/shots/ledger.json
scripts/shot.sh examples/lab tests/shots/paper.json
scripts/shot.sh examples/lab tests/shots/open-paper.json
scripts/shot.sh examples/lab tests/shots/open-document.json
scripts/shot.sh examples/lab tests/shots/card-edit.json
scripts/shot.sh examples/lab tests/shots/change-history.json
scripts/shot.sh tests/shots/fixtures/editor tests/shots/editor.json /tmp/lab-shots/editor
scripts/shot.sh tests/shots/fixtures/lsp tests/shots/lsp.json /tmp/lab-shots/lsp
scripts/shot.sh examples/lab tests/shots/symbols.json /tmp/lab-shots/symbols
scripts/shot.sh examples/lab tests/shots/math-select.json
scripts/shot.sh examples/lab tests/shots/pdf-popup.json
scripts/shot.sh examples/lab tests/shots/comment-side-thread.json
scripts/shot.sh examples/lab tests/shots/thread-info.json
scripts/shot.sh examples/lab tests/shots/folder-grants.json
scripts/shot.sh examples/lab tests/shots/right-pane-resize.json
scripts/shot.sh tests/shots/fixtures/card-markdown tests/shots/card-markdown.json
scripts/shot.sh examples/lab tests/shots/chat-scroll-growth.json
scripts/shot.sh --git examples/lab tests/shots/git.json
scripts/shot.sh examples/lab tests/shots/thread-menu.json
scripts/shot.sh examples/lab tests/shots/codex-partner.json
scripts/shot.sh examples/lab tests/shots/roles.json
scripts/shot.sh examples/lab tests/shots/routing.json
scripts/shot.sh examples/lab tests/shots/review-agents.json
```

第 3 引数を省略すると、`${TMPDIR:-/tmp}/lab-shots/<シナリオ名>/` を使います。コピーやリンク用ファイルを置く一時ディレクトリも `${TMPDIR:-/tmp}` に作ります。`TMPDIR` に指定するディレクトリは、撮影用にコピーするプロジェクトの外に用意してください。成功した PNG のパスを標準出力に、ビルドやエラーの情報を標準エラー出力に出します。UI 変更の報告には、この PNG パスを添付してください。

ローカル実行では、プロジェクトを一時ディレクトリにコピーします。Git メタデータ、ビルドキャッシュ（`.lake`、`target`）、コピーの外を指すシンボリックリンクは除きます。サーバーは隔離した設定・状態ディレクトリと動的に割り当てられたループバックポートを使い、終了時に停止します。固定応答で再現する Claude Code（`tests/shots/claude`）と Codex app-server（`tests/shots/codex`）を使い、分離した PATH で起動します。シナリオに `build_paper` がある場合は、その PATH に PDF ビルド用の CLI も追加します。自動査読はシナリオに `"auto_review": true` がある場合だけ有効です。自動ビルドは無効、自動承認は手動確認に設定しています。チャットシナリオの「承認」付きの発言では、ツールの表示と承認リクエストまで再現します。

Linux では起動前に、フィクスチャ用の `127.0.0.1` の TCP リスナーと Xvfb 用の Unix ソケットを検査します。その操作が権限で拒否された場合は、`headless capture needs loopback sockets; this environment forbids them` と 1 行出力して終了コード `77` で撮影をスキップします。起動済みサーバーを使う `--url` では Xvfb 用の Unix ソケットを検査します。

Toryo の Linux コマンド実行では、`allow_local_connections` に対応しています。Bubblewrap がジョブ専用のネットワーク名前空間を作り、その中のループバックを使います。

作業役にはジョブ専用の `TMPDIR` が渡ります。Codex の Linux プロファイルでネットワークを無効にすると、ループバック TCP も Unix ソケットの `bind` も拒否されます。`network.enabled = true` はネットワークを有効にする設定です。プロキシの宛先設定から、撮影に必要な Unix ソケットの `bind` だけをジョブ領域に許可することはできません。Claude Code の起動時に設定するファイル用フックも、外側のサンドボックスのソケット制限は変更できません。撮影をスキップした場合は、撮影に必要なソケットを使える環境で実行してください。[ワークスペースの設定](../cards/design/workspaces.md) [Codex の Linux ソケット制限](https://github.com/openai/codex/blob/rust-v0.169.0/codex-rs/linux-sandbox/src/seccomp.rs)

起動済みサーバーの表示を確認する場合は `--url` を使えます。

```sh
scripts/shot.sh --url ws://127.0.0.1:7878/ws /tmp/read-only.json /tmp/lab-shots/live
```

このモードでは WebSocket の初期ハンドシェイクでスナップショットとイベントを受け取り、必要に応じて表示用ファイルを HTTP GET します。サーバーの変更を伴う送信操作は遮断されます。デッキの選択を変更する送信操作も遮断されるため、`open_paper` ステップで開けるのはサーバーの共有デッキです。認証が必要な `ws://` のサーバーでは `FUZUKUE_SHOT_TOKEN` を環境に設定できます。トークン付き接続には、信頼できるループバックまたはトンネルを使ってください。

`composer_status_fits_and_aligns_with_stop` は、600 px と 1440 px のウィンドウ幅で、入力欄の使用量リングと停止ボタンの中心が水平方向に 1 px 以内で揃い、状態欄の操作が一行に収まることを確認します。ライトとダークの両方で、リングのツールチップが入力欄の上に収まることも確認します。

## 作業役からの撮影

`scripts/shot.sh` が終了コード `77` で止まったら、`list_screenshot_scenarios` でフィクスチャと画像名を確認し、`capture_screenshot` を呼びます。たとえば `{"scenario":"sidebar","names":["sidebar-dark"]}` を渡すと、サーバーが共有作業ツリーの未コミット変更を含めてビルドし、隔離した画面で撮影します。撮影は受付からも呼び出せます。サーバーがビルドする作業ツリーには信頼できるコードを置いてください。

結果に表示される画像で UI を確認します。画像を表示できない場合は、結果の PNG パスを開きます。出力は `target/shots/<ジョブ ID またはセッション ID>/<時刻>/` に置きます。作業役からそこを開けない場合はジョブの一時ディレクトリに置きます。各保存先には直近 10 回分を残します。`names` を省略すると全画像を撮り、結果には最大 3 枚を添付します。対応するシナリオでは `theme`（`light` / `dark`）と `size`（`width` / `height`）を上書きできます。

撮影はサーバー全体で順番に実行されます。撮影開始からの上限は既定で 20 分で、`server.toml` の `[screenshots].timeout_seconds` で変更できます。MCP 用シナリオの JSON に `"mode": "url"` を設定すると、`[screenshots].url` に設定した検証用サーバーのループバック URL（例 `ws://127.0.0.1:7879/ws`）へ読み取り専用で接続します。

## シナリオを書く

シナリオは `steps` 配列を持つ JSON です。配列の上から順に実行します。

```json
{
  "steps": [
    {"action": "size", "width": 1120, "height": 900},
    {"action": "theme", "theme": "light"},
    {"action": "connect"},
    {"action": "open_paper", "deck": "papers/levy-families"},
    {"action": "scroll", "pane": "paper", "pixels": 400},
    {"action": "screenshot", "name": "paper"}
  ]
}
```

| `action` | 指定するキーと動作 |
| --- | --- |
| `size` | `width` と `height`。既定は 1440×900。320×240 から 3840×2160 の範囲で変更できます。 |
| `theme` | `theme` に `light` または `dark`。 |
| `locale` | `locale` に `ja` や `en`。開いているウィンドウに適用します。最初の接続時からこの言語を使う場合は `connect` より前に指定します。 |
| `comment_destination` | `side_thread` が `true` なら論文のコメントを別スレッドで反映し、`false` なら今のスレッドに送る（既定）。 |
| `connect` | シナリオで一度だけ実行し、初期のワークスペース、論文、スレッド一覧の受信を待ちます。 |
| `distribution_preview` | サーバー設定に撮影用の接続 URL と更新通知を表示します。 |
| `self_update_preview` | サーバー設定に撮影用のコミット、進捗、工程ログを表示します。 |
| `wait_event` | `event` にプロトコルの `type`（例 `approval_requested`）、任意で `timeout_ms`。到着済みのイベントも数え、同じ種別で繰り返すと次の 1 件を待ちます。 |
| `resolve_approval` | 選択中のスレッドで最初の承認待ちのボタンをクリックします。`decision` は `accept` または `decline`。ローカルのフィクスチャ専用です。 |
| `wait_git` | Git の状態が届くまで待ちます。任意の `path` は変更一覧の相対パス、`diff` は開いた差分に含まれる文字列、`commit` は変更がなくなった時点の最新コミットの件名です。 |
| `wait_idle` | 選択中のスレッドが実行中でなく、受信のない状態が `quiet_ms` 続くまで待ちます。既定は 200 ms。任意で `timeout_ms`。承認待ちには `wait_event` を使います。 |
| `open_workspace` | フィクスチャの `path` を登録して開き、パス末尾が `path_tail` のワークスペースのスレッド一覧を待ちます。 |
| `switch_workspace` | パス末尾が `path_tail` のサイドバー行をクリックし、切り替え先のスレッド一覧を待ちます。フィクスチャ専用です。 |
| `select_thread` | `title` に一覧で一意の完全なスレッド名。 |
| `seed_thread_switch` | 300 発言ずつの履歴を持つスレッドを 2 件、クライアント内に作って最初のスレッドを選びます。 |
| `assert_active_thread` | 選択中のスレッド名が `title` と一致することを確認します。 |
| `open_thread_menu` | 選択中のスレッド行の「…」をクリックします。 |
| `hover_thread` | `title` で指定したスレッド行にポインターを置きます。 |
| `wait_thread_pinned` | `title` で指定したスレッドのピン留めが一覧に反映されるまで待ちます。 |
| `wait_thread_archived` | `title` と一致するスレッドのアーカイブが一覧に反映されるまで待ちます。 |
| `assert_delegate_report` | `model` の作業者の完了報告が届くまで待ちます。 |
| `wait_delegate_text` | 実行中の作業役の発言に `text` が含まれるまで待ちます。 |
| `wait_partner_text` | 相談役の発言に `text` が含まれるまで待ちます。 |
| `wait_responding` | 入力欄に停止ボタンが表示され、入力欄の上に `status` と一致する応答状態が表示されるまで待ちます。 |
| `wait_reviews` | `deck` と `kinds` で指定した査読がすべて実行中（`running: true`）か完了済み（`running: false`）になるまで待ちます。 |
| `assert_model` | 選択中のスレッドの相談役のモデル ID が `model` と一致することを確認します。 |
| `assert_worker_model` | 選択中のスレッドの作業役のモデル ID が `model` になるまで待ちます。 |
| `upload` | `name` の一時ファイルに `text` を書き、選択中のスレッドの通常の添付処理でアップロードします。ローカルのフィクスチャ専用です。 |
| `wait_inbox_proposal` | 選択中のスレッドに `to` の保存先提案が届くまで待ちます。 |
| `assert_order` | 要素 ID の `above` が `below` より上に描画されたことを確認します。 |
| `assert_tool_pane_layout` | 会話ヘッダーと入力欄が表示され、`open` が `true` の場合は個別画面の閉じるボタンがペイン内にあることを確認します。 |
| `wait_element` | `id` の要素が描画されるまで待ちます。 |
| `wait_trash_title` | `title` と一致する項目のタイトルがゴミ箱に描画されるまで待ちます。 |
| `start_comment` | ローカルのフィクスチャで、`card` のコメント入力欄を開きます。任意の `quote` で引用を指定できます。 |
| `new_thread` | 新しいスレッドを作り、選ばれるまで待ちます。任意の `deck` で添付先のプロジェクト相対パスを指定できます。 |
| `attach_deck` | `deck` を選択中のスレッドに添付し、一覧への反映を待ちます。ローカルのフィクスチャ専用です。 |
| `open_paper` | `deck` にプロジェクト相対のデッキディレクトリ。論文編集を開き、本文を待ちます。任意の `via` に要素 ID を指定すると、該当要素をクリックして開きます。 |
| `build_paper` | 開いている論文の PDF を手動ビルドし、結果を待ちます。ローカルのフィクスチャ専用です。 |
| `wait_pdf` | 論文の PDF 表示で先頭ページの描画を待ちます。 |
| `click_pdf_card` | SyncTeX の対応情報を使い、`card` の矩形を画面に出して実際にクリックします。指定カードのポップアップが開くまで待ちます。 |
| `scroll` | `pane` に `paper` または `chat`、`pixels` に移動量。正で下、負で上です。 |
| `wheel` | `pane`（`paper` / `chat`）の中央に本物の ScrollEvent を送ります。`pixels`・`pages`・`lines`（既定 -3）のどれかを指定します。 |
| `log_scroll` | 論文とチャットのスクロール位置を標準エラーに出します。 |
| `assert_card_scrollbar_drag` | 開いている長い Markdown カードのつまみをドラッグし、つまみの位置・長さ、本文の高さ、スクロール範囲をフレームごとに検証します。 |
| `assert_transcript_scroll_growth` | 未接続の会話にフィクスチャを作り、前後に行が増えたときの表示位置、ドラッグ中のつまみ、末尾追従を検証します。 |
| `scroll_to_card` | `id` の論文カードへ移動します。証明の開閉は `expand_proofs` やクリックで操作できます。 |
| `wait_paper_card` | `deck` の論文が開き、`card` へのスクロールが完了するまで待ちます。任意の `text` を指定すると、エディタが閉じ、表示する本文にその文字列が反映されるまで待ちます。 |
| `expand_proofs` | 開いている論文の証明をすべて展開します。 |
| `click` | 表示されている GPUI の要素 `id`（例 `new-thread`、`chat-input`）、または左上原点の `x` と `y`。ID が重複しない要素を使ってください。 |
| `ctrl_click_text` | 論文の `card`（カード ID）の主張にある `text` を Ctrl+クリックします。 |
| `hover` | 表示されている GPUI の要素 `id` の中央にポインターを移動します。 |
| `drag` | 左上原点の `from_x`、`from_y` から `to_x`、`to_y` まで左ボタンでドラッグします。 |
| `drag_from_element` | 表示されている要素 `id` の中央から、右・下を正とする相対座標 `dx`、`dy` まで左ボタンでドラッグします。数式を指定する場合、要素 ID は `formula:` に前後の空白と区切りを除いた TeX をつなげたものです。 |
| `assert_sidebar_width` | `width` とサイドバーの描画幅、設定の幅がそれぞれ 1 px 未満の差で一致することを確認します。 |
| `assert_file_tree_labels` | `paths` の各フォルダー名に 2.5 rem 以上の表示幅があることを確認します。空文字列はルートを表します。 |
| `type` | フォーカス中の入力欄に `text` を入力します。日本語や改行も指定できます。 |
| `key` | `key` に `Ctrl+Enter`、`shift-tab`、`pagedown` などのキー。 |
| `wait` | `ms` の間待ちます。 |
| `screenshot` | `name` に拡張子なしのファイル名。半角英数字、ハイフン、アンダースコアを使えます。 |

イベント待ちのタイムアウトの既定値は 15 秒です。位置がレイアウトによって変わる操作では、`click` の座標よりも要素 ID を使うと安定します。ID は画面を作る Rust コードの `.id(...)` やボタンのコンストラクターで確認できます。仮想リストの画面外にある要素は、スクロールして表示してからクリックしてください。

`chat.json` は Markdown と論文マクロを使う数式入りのユーザー発言、Markdown 装飾付きの入力欄、Claude Code セッション、ツールグループ、未承認リクエスト、作成欄ツールバーをライトとダークで撮ります。拒否後の折り畳まれた行を `chat-approval-folded.png` に撮ります。`sidebar.json` はライトとダークでピン留め、ホバー時のスレッド操作、接続メニュー、パンくず付きのサーバーフォルダ選択を撮ります。表示メニューから資料庫を開く操作、ヘルプメニューから開く設定、ドラッグによる幅変更も確認します。`paper.json` は添付論文を開く操作、狭い幅での本文、定理枠、別行立て数式、証明と番号付きリストを確認します。

`codex-partner.json` は「相談役・作業役の設定」のモデル一覧、Codex の返信、重い作業の最終報告とセッション ID を撮ります。`chat-live.json` は会話末尾の応答状態、作業役の発言、折りたたまれた道具の件数、最終報告を撮ります。`agents.json` は並行する作業の状態が入力欄の上で一行にまとまる様子と、ホバーで作業ごとの詳細が開く様子を撮ります。撮影モードではアニメーションの位相を固定します。

`composer-context.json` は、広い画面と狭い画面で入力欄の使用量メーターとポップオーバーを撮ります。`thread-info.json` はフィクスチャの会話を圧縮し、使用量と結果を撮ります。

`tiers.json` は会話中の作業の詳細に段階とモデルが表示されるところを `tier-details.png` に、設定のエージェント欄で段階別の集計が表示されるところを `tier-usage.png` に撮ります。`open_delegate_details` は会話中の最後の作業の詳細をクリックします。

`chat-live.json` の `delegate-below-reply.png` は、受付の返事と作業役の欄の順序を確認してから撮ります。`trash.json` はメモの削除確認とゴミ箱を `trash-confirmation.png`、`trash.png` に撮ります。`rewrite.json` は発言の操作列と作り直した返事を `rewrite-action.png`、`rewrite-result.png` に撮ります。

`roles.json` は Codex の相談役から Claude の作業役に委譲します。作業中に「作業役へ」のまま追加の指示を送り、その発言と送信先を `roles-steering.png` に撮ります。報告を受けた相談役の締めは `roles-complete.png` に撮ります。

`routing.json` は新規スレッドで相談を送り、Claude の応答にあるカード ID で論文に付くと、取り消し付きの通知を `/tmp/lab-shots/routing/routing-auto-attach.png` に撮ります。`sources.bib` を添付して、添付の「…」メニューに出る保存先の提案を `routing-inbox.png` に撮り、提案を選んで確定します。Ctrl+K に「Lévy 族」を入力した結果を `routing-search.png` に撮ります。
`review-agents.json` は導入カードを編集し、約 5 秒後に Claude の文章査読と Codex の数学査読が同時に動くところで追加の質問を送ります。相談役の返信と査読の経過時間を `review-agents-running.png` に、査読完了後の「指摘 1 件」を `review-agents-done.png` に撮ります。最後に文章査読の件数をクリックして、導入カードへ移動することを確認します。
`consistency-review.json` は論文ビューで定義カードを保存し、整合確認の実行中の行を `consistency-review-running.png` に、指摘 1 件の行を `consistency-review-done.png` に撮ります。
`routing.json` は新規スレッドで相談を送り、Claude の応答にあるカード ID で論文に付くと、取り消し付きの通知を `/tmp/lab-shots/routing/routing-auto-attach.png` に撮ります。`sources.bib` を添付して、添付の「…」メニューに出る保存先の提案を `routing-inbox.png` に撮り、提案を選んで確定します。Ctrl+K に「Lévy 族と球面の集中」を入力して、候補に「スライド」が付く様子を `routing-search.png` に撮ります。領域外をクリックして閉じた状態を `routing-search-closed.png` に撮ります。

`extensions.json` は初回の権限ダイアログを `extension-permissions.png`、承認後に表示メニューから開いた「メモの統計」を `extension-memo-stats.png` に撮ります。

`open-paper.json` はチャットから Claude のフィクスチャに MCP の `open_paper` を呼び出させ、添付された論文のカードとチャットを撮ります。`card-edit.json` はカードの編集アイコンをクリックし、編集中と保存後の再描画を撮ります。編集アイコンの ID は本文が `edit-paper-statement-<カード ID>`、別ファイルの証明が `edit-paper-proof-<カード ID>` です。

`change-history.json` は人の保存をカードの履歴から開いて `change-history-card.png` に、Claude の発言の操作列を `change-history-actions.png` に、操作列から開いた差分を `change-history-turn.png` に撮ります。

`symbols.json` は球面のオブザーバブル直径の原稿で「Lévy 族」を Ctrl+クリックし、別デッキの定義カードへ移動します。「使っている所」を `/tmp/lab-shots/symbols/symbols-references.png` に撮ります。

`pdf-popup.json` は論文を手動ビルドし、中央の PDF、球面の集中定理のハイライトとポップアップ、ポップアップ内の TeX エディタを撮ります。`latexmk`、`uplatex`、`dvipdfmx`、`pdflatex`、`pdfinfo`、`kpsewhich` を用意してください。

`math-select.json` は球面の集中定理のインライン数式から後続の日本語へドラッグし、選択と「コメント」ボタンを `math-selection.png`、ボタンから開いた TeX 引用付きの下書きを `math-comment-draft.png` に撮ります。

`git.json` は「表示」メニューから開く Git、ファイル差分、コミット完了を `git-status.png`、`git-diff.png`、`git-commit.png` に撮ります。`--git` はコピー先を `main` ブランチの Git リポジトリとして初期化し、専用の著者情報で初回コミットを作ってから `git-shot.txt` を変更します。元のプロジェクトには触れません。

`workspaces.json` は 2 つのフィクスチャを切り替え、`workspace-sidebar.png` と `workspace-switched.png` を撮ります。既定のプロジェクトは一時ホームの `~/project` にコピーし、`--workspace` で指定した 2 つ目は `~/workspace-other` にコピーします。

```sh
scripts/shot.sh --workspace examples/code-pilot examples/lab tests/shots/workspaces.json
```

`workspace-requests.json` は同じ二つのフィクスチャと一時端末トークンを使います。通常の会話で依頼を下書きし、別のワークスペースに移動してから送り元の Inbox で確認・送信します。受信側の Inbox からの着手と、質問・回答・結果の往復も通します。出力は `workspace-request-preview.png`、`workspace-request-pending-inbox.png`、`workspace-request-inbox.png`、`workspace-request-question.png`、`workspace-request-result.png` です。

```sh
scripts/shot.sh --workspace examples/code-pilot examples/lab tests/shots/workspace-requests.json
```

## Linux の差と Windows で確認する項目

- 描画は Mesa Lavapipe を使用します。既定パスにない場合は `FUZUKUE_SHOT_VK_DRIVER` で ICD の JSON を指定できます。
- フォント探索は IPAex Gothic / Mincho と DejaVu Sans / Serif / Sans Mono に固定します。検証に使った版は IPAex 004.01、DejaVu 2.37 です。Windows の游ゴシックや游明朝とは字形、フォールバック、改行位置が異なります。同じ Linux 環境で PNG を比較してください。
- PNG は描画領域のサイズと単色画像の有無を自動検査します。本文の右端、改行、数式の配置は PNG で確認してください。
- タッチジェスチャー、IME の変換中表示と候補ウィンドウ、Windows のフォントと DirectX 描画、OS ファイル選択ダイアログは Windows 実機で確認してください。カードの本文と証明のエディタでは、日本語入力中の表示、候補の確定、Ctrl+Enter と Esc の挙動も確認してください。シナリオの `type` は確定した文字列を GPUI に渡す操作です。
- clang + mold で `library not found: xcb` などが出る場合は、実行用の共有ライブラリはあってもリンク用の `.so` 名が未インストールの場合があります。`shot.sh` は一時的なリンク名を補います。シェルから直接クライアントのテストをリンクする環境には `libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev` を入れてください。クライアントの `cargo check` には `RUST_FONTCONFIG_DLOPEN=1` を使います。
- 論文の PDF 表示では、高 DPI やウィンドウのリサイズ後もクリック位置とハイライトが一致すること、PDF の文字選択がコメントの引用に入ること、保存と再ビルドの後に表示位置が保たれることを確認してください。
- 論文カードでは、インライン数式と別行立て数式を起点・終点に前後の本文や段落をまたいで選択し、Ctrl+C とコメントの引用に区切り付きの TeX が入ることを確認してください。ダブルクリックで数式を、トリプルクリックで数式を含む段落を選択できることも確認してください。
- マウス設定を「1 画面ずつスクロール」に変え、PDF のホイール 1 ノッチでウィンドウの高さの約 9 割だけ進むことを確認してください。PDF にフォーカスを置き、PageUp・PageDown、Space・Shift+Space、Home・End と矢印キーでも移動を確認してください。

### 研究 Issue の作業場

```sh
scripts/shot.sh examples/lab tests/shots/workshop.json
```

`wait_research_issue` を含むシナリオは、コピーした研究室に一時 Git の `main` を作り、`tests/shots/gh` と作業役のスタブを利用します。 `--workshop` でもこの準備を明示できます。[作業場の撮影シナリオ](../tests/shots/workshop.json) は、スタブの Issue #12 と Hamming 距離のカードで着手可、作業中、確認待ちを通す。出力は `workshop-list.png`（中央の一覧）、`workshop-ready.png`（本文と履歴）、`workshop-running.png`（新規スレッドと作業役）、`workshop-needs-review.png`（報告と「取り込む」）。GitHub や Lake の実環境は使用しない。

`review-reports.json` はサンプル投稿を使い、論文カードの査読マーカー、投稿の指摘表、状態絞り込みから開いた指摘の詳細を撮ります。PNG は `review-card-marker.png`、`review-points.png`、`review-point.png` です。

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

同じ `--fuzukue-client-editor` シナリオの最後で [Beamer 編集](beamer.md) も検証します。使い捨ての slides.tex で段落の移動と交換、項目の移動、既存の自由配置と変換した段落のドラッグ、取り消しとやり直し、ページ順変更、保存と再オープンを行います。出力は `beamer-slides.png`、`beamer-move.png`、`beamer-swap.png`、`beamer-positioned.png`、`beamer-reopened.png` です。Windows 実機ではスワイプと長押しドラッグの区別、ペン操作、IME の確定位置も確認します。

### 原稿の保存競合

`bash scripts/shot.sh tests/shots/fixtures/save-conflict tests/shots/save-conflict.json` は、ディスク上の原稿と異なる読み込み時点の本文をエディターに設定し、編集後に Ctrl+S で競合を起こす。TeX ソースと Markdown カードの差分を `source-save-conflict.png` と `card-save-conflict.png` で確認する。
