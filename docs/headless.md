# Linux で fuzukue v3 の画面を確認する

[撮影用スクリプト](../scripts/shot.sh)は Xvfb 上の GPUI クライアントを操作して PNG を保存します。
WSL でも Windows のデスクトップにウィンドウは開きません。試験用サーバーの原稿とプロファイルは一時フォルダに作ります。

ソフトウェア描画が操作に追いつかない環境では、コマンドの先頭に `V3_SHOT_PACE=3` を付けると、マウスとキーの操作間隔、撮影前の待ち時間、状態確認の制限時間を 3 倍にできます。指定範囲は 1〜10 で、既定値は 1 です。

## 実行方法

[Linux のデモと回帰検査](experiments/fuzukue-v3.md#linux-のデモと回帰検査)に従って
`YULANG_DIR`、`FUZUKUE_YUMARK_CANVAS`、`FUZUKUE_YUMARK_APP`、`YUMARK_FONTS` を設定します。
Xvfb、XTest、xsel、ImageMagick の `import` と `compare` が必要です。
リポジトリのルートで、[シナリオ](headless-scenarios.md)を選んで実行します。

```sh
V3_SHOT_REMOTE_ROOTS=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-remote-roots
V3_SHOT_PROJECT=1 V3_SHOT_TEX=batch bash scripts/shot.sh --fuzukue-v3 /tmp/v3-project
V3_SHOT_PROJECT=1 V3_SHOT_TEX=reimport bash scripts/shot.sh --fuzukue-v3 /tmp/v3-reimport
V3_SHOT_PAGES=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-pages
V3_SHOT_PAGES=method bash scripts/shot.sh --fuzukue-v3 /tmp/v3-method
V3_SHOT_PAGES=settings bash scripts/shot.sh --fuzukue-v3 /tmp/v3-settings
V3_SHOT_PAGES=advanced bash scripts/shot.sh --fuzukue-v3 /tmp/v3-advanced
V3_SHOT_PAGES=article bash scripts/shot.sh --fuzukue-v3 /tmp/v3-article
V3_SHOT_PAGES=locate bash scripts/shot.sh --fuzukue-v3 /tmp/v3-locate
V3_SHOT_PAGES=locate V3_SHOT_REMOTE_PREVIEW=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-remote-locate
V3_SHOT_TEX_ZIP=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-tex-zip
V3_SHOT_SERVERS=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-cross-server
V3_SHOT_TEX_SYNC=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-tex-sync
V3_SHOT_DEVELOPMENT=defaults bash scripts/shot.sh --fuzukue-v3 /tmp/v3-defaults
V3_SHOT_DEVELOPMENT=restricted bash scripts/shot.sh --fuzukue-v3 /tmp/v3-restricted
```

この例は実際に［対話］からフォルダを開き、別の階層にある同名の TeX 原稿を二つ選びます。
`tex-list.png` で選択前、`tex-drafts.png` で作成後、`tex-review.png` で原文と下書きの比較、
`tex-saved.png` で新規保存の結果を確認できます。保存前にファイルができていないこと、
原本が変わらず、未確認の下書きと対応表が二組できたことも検査します。

参照先が未確定の原稿を対話から取り込む例では、`references-chat.png` に変換結果と件数、
`references-review.png` に保存前のキー一覧が残ります。

```sh
V3_SHOT_PROJECT=1 V3_SHOT_TEX=refs bash scripts/shot.sh --fuzukue-v3 /tmp/v3-references
```

出力先を省略すると `$(bash scripts/worker-cargo.sh --target-path)/v3-shots` に保存します。
ビルド先は [worker-cargo.sh](../scripts/worker-cargo.sh) で共有します。
ビルド済みの同じ版を繰り返し撮る場合は、`V3_SKIP_BUILD=1` を設定できます。
別の場所にあるバイナリを使う場合は `V3SERVER` と `V3CLIENT` に実行ファイルのフルパスを指定します。

`V3_SHOT_PAGES=method` はローカルのスライドの図形を Ctrl＋クリックして次のページに移り、
Ctrl＋5 で Method を開きます。手順 B を選んで原稿に戻り、保存した本文が変わらないことを検査します。

`V3_SHOT_PAGES=settings` は和文原稿で［文書設定］を開き、行分割、改ページ、
欧文書体と分綴の変更を保存します。`settings-panel.png` と `settings-changed.png` で
英文の折り返しを比較できます。取り消しとやり直しの後、［設定の行へ］で開いたソースと、
文末での選択を保持した状態を `settings-source.png` と `settings-preserved.png` に保存します。

`V3_SHOT_PAGES=advanced` は図を含む AMS 原稿で［詳細設定…］を開きます。
`advanced-custom.png` では基本の組み方と改ページの指定が異なり、和文の字幅に upLaTeX を選んだ状態を確認できます。
`advanced-type.png` は節ごとの式番号、右側の式番号、mathtools の波括弧、欧文のぶら下げと字幅調整を有効にした例です。
`advanced-invalid.png` では範囲外の値を反映できない状態を確認できます。
`advanced-leading-invalid.png` では 12 pt の本文に対して行送りが狭すぎる状態を確認できます。
全角の小数と 0 pt を含む14項目を反映し、取り消しとやり直し、タブごとの
リセットとキャンセルを検査します。図表と版面の設定、反映後の紙面は
`advanced-figures.png`、`advanced-paper.png`、`advanced-changed.png` に保存します。

### 紙面での選択と書式変更を確認する

```sh
V3_SHOT_PAPER_EDIT=format bash scripts/shot.sh --fuzukue-v3 /tmp/v3-format
V3_SHOT_DARK_PAPER=1 V3_SHOT_PAPER_EDIT=format bash scripts/shot.sh --fuzukue-v3 /tmp/v3-format-dark
```

日本語の語と段落の選択、逆方向へのドラッグ、余白での選択維持を検査します。
［B］をクリックした後に下線と取り消し線のキーを連続して送り、選択した語を
置き換えたときの原稿、書式の解除、操作ごとの取り消しを照合します。
`format-word.png` に選択時の操作、`format-combined.png` に太字と下線、
`format-math.png` に行内数式、`format-label.png` に参照名付き見出しの操作が残ります。

### 関数グラフと作図の部分編集を確認する

[組版エンジン](../tools/tex-layout/README.md) に `graph.yu` と `through.yu` を組み込んだ版を使います。

```sh
V3_SHOT_DRAWING=plot bash scripts/shot.sh --fuzukue-v3 /tmp/v3-plot
V3_SHOT_DARK_PAPER=1 V3_SHOT_DRAWING=plot bash scripts/shot.sh --fuzukue-v3 /tmp/v3-plot-dark
V3_SHOT_DRAWING=pull bash scripts/shot.sh --fuzukue-v3 /tmp/v3-pull
V3_SHOT_DARK_PAPER=1 V3_SHOT_DRAWING=pull bash scripts/shot.sh --fuzukue-v3 /tmp/v3-pull-dark
V3_SHOT_DRAWING=part bash scripts/shot.sh --fuzukue-v3 /tmp/v3-part
```

`drawing-plot-crossings.png` と `drawing-plot-panned.png` で、式と座標の対応、交点の目安、係数、表示範囲を確認できます。
`drawing-plot-paper.png` には組版された図が残ります。再度開いた後は `drawing-plot-row.png` で 2 本目だけを編集し、
他の式を保持できるか、入力途中の修正や取り消しができるかを検査します。
`drawing-part-point.png` と `drawing-part-shape.png` では点だけの編集と図形全体の編集を見比べられます。
`drawing-pull-wave.png` と `drawing-pull-period.png` は同じ波の山を上下または左右に引いた状態です。
`drawing-pull-compare.png` では変更前の高さの比較線を残し、重なった元の波だけを引きます。
`drawing-pull-bound.png` で全角の数値を係数に換え、`drawing-pull-fixed.png` で調整後の値を式に戻します。
操作の取り消し、やり直し、原稿への反映と紙面での取り消しも検査します。

### ダークモードでの紙面と PDF を確認する

```sh
V3_SHOT_PAPER_EDIT=dark bash scripts/shot.sh --fuzukue-v3 /tmp/v3-pdf
V3_SHOT_DARK_PAPER=1 V3_SHOT_PAPER_EDIT=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-dark-edit
```

`pdf-original.png` と `pdf-inverted.png` では、ダークモードのまま紙面の明度だけを切り替えます。
1 ページ目は Yulang の作図、2 ページ目は埋め込んだ PDF です。色の変化を画素単位で照合し、
ライトへの切り替えと再起動後の表示、選択した本文のコピー、PDF の保存を検査します。
`pdftoppm` が使える環境では、書き出した PDF の白地と曲線の色も確認します。
2 番目の例では、数式を編集中の `paper-formula.png` と記号を消した後の `paper-broken.png` で
仮組みの背景と文字を確認できます。

### 原稿から紙面への移動と双方向同期を確認する

`locate-saved.png` では保存後の最終ページ、`locate-math.png` では Ctrl＋クリックした
数式の行、`locate-auto.png` では自動保存後の第 4 ページを確認できます。通常のクリックで
動かないこと、紙面を隠した状態や［手動のみ］でも明示的な移動が働くことを検査します。

`tex-sync-follow.png` では外部で変わった証明、`tex-sync-choose.png` では同じ単語への
二つの変更を表示します。片方を選んだ後、親原稿が一語だけ変わり証明の変更も残ることを
検査します。`tex-sync-notify.png`、`tex-sync-paused.png`、`tex-sync-resumed.png`
の順に［通知のみ］、［オフ］、［自動で取り込む］へ切り替え、反映の有無を確認できます。

### 対話の権限を確認する

`defaults` では共通設定の［すべて許可］が新しい対話にも適用され、個別の［プランのみ］を解除すると既定に戻ることを確認します。
`restricted` では開発を許可していないサーバーに接続します。共通設定（`restricted-defaults.png`）と
対話（`restricted-chat.png`）の両方で［自動で許可］と［すべて許可］が無効の理由とともに表示されます。
無効な項目をクリックしても設定が変わらず、［確認］は選択できることを検査します。
`office-plus` では文章のみの対話（`office-plus-text-permissions.png`）のほか、総合受付で［自律開発］に
切り替える前後の権限メニュー（`office-plus-permissions.png`、`office-plus-git-permissions.png`）を比較できます。

### 対話と手元のアプリを確認する

```sh
V3_SHOT_DEVELOPMENT=local scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-dialogue
```

テスト用の接続先とアプリのコピーを使い、開発履歴、権限の切り替え、アプリの編集を確認します。
`dialogue-pr.png` には送信前の依頼文、`dialogue-reloaded.png` には再読込後のラベルと入力済みのメモが写ります。
このシナリオでは GitHub に送信しません。`V3_SHOT_DEVELOPMENT=1` では従来の開発履歴と Git 差分も検査します。
作業中に補足を拒否されたときの入力欄は `development-rejected.png`、同じ作業にボタンとキーボードで
補足した結果は `development-stream.png` で確認できます。
補足ボタンを押したまま作業が終わっても、ボタンを離したときに新規の依頼が始まらないことも検査します。
`V3_SHOT_DEVELOPMENT=attachments` は、さらに画像だけを貼り付け、送信前後の inbox と会話を照合します。

### 対話のガイドと開発メニュー

```sh
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=guide bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-guide
python3 -B scripts/test-v3-guide.py /path/to/fuzukue-v3-server
```

［＋］の［開発］（`guide-menu.png`）、画面を開くボタン（`guide-controls.png`）、Yulang 開発の依頼例（`guide-draft.png`）を確認します。
依頼例の追加では書きかけの文を残し、画面移動では依頼を送らず、権限も変更しないことを検査します。
`guide-language.png` では `/help yulang` のコード例をコピーします。
サーバーの検査では、模擬の Codex と Claude を使って、ガイドだけの回答と、応対役や開発担当への参考情報の渡し分けを確認します。

### ［本］の挿入と分担、条件別の Fast

```sh
V3_SHOT_BOOK=1 bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-book
V3_SHOT_MODELS=1 bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-models
```

［本］で［＋ 挿入］を開き（`book-insert.png`）、段落の後ろに円を挿入します（`book-circle.png`）。
保存後に取り消して元の本文と紙面に戻ることを確認し、同じメニューから作図画面を開きます。
［確認］で調査の上限を選び（`book-workers.png`）、［本を生成］で模擬の 12 人全員の報告を照合します。
`models-saved.png` では［本］の推敲で Fast と推論の強さ［高］を併用します。
モデルを替えた後、両方の指定が解除されることと、応答速度を［自動］にしても条件が残ることを確認します（`models-auto.png`）。

### 応対役と Git 作業の分担

```sh
V3_SHOT_PACE=3 V3_SHOT_DEVELOPMENT=agents bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-agents
```

模擬の Claude と Codex、一時 Git リポジトリを使います。歯車から共通設定を開いて保存し（`agents-defaults.png`）、
処理役にだけ Fast を設定し、別スレッドが作業中のまま個別に並列数を変更します。
`agents-roles.png` で応対方針と担当候補、`agents-saved.png` で保存後の表示、
`agents-merged.png` で担当別の報告、変更の統合とトークン数、`agents-restored.png` で共通設定に戻した状態を確認できます。
`python3 -B scripts/test-v3-agents.py /path/to/fuzukue-v3-server` では単独回答、競合、中断、再接続も検査します。

### OpenRouter

```sh
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=router bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-router
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=providers bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-providers
python3 -B scripts/test-v3-router.py /path/to/fuzukue-v3-server
```

一時サーバーにダミーの環境変数とモデル一覧を用意します。月間上限（`router-connection.png`）、
無料モデル検索（`router-search.png`）、対話ごとの上限と無料限定（`router-chat.png`）、
応対役の固定と処理役の自動選択（`router-automatic.png`）を確認します。
`providers` では［使用モデル］から Claude（`providers-claude.png`）と OpenRouter
（`providers-automatic.png`）を対話の既定に選び、Codex のサーバー設定が維持されることを確認します。
通信検査ではデスクトップと共有サーバーで権限、設定の競合、再起動後の復元、キーの非表示を検査します。
実際の API キーも推論も使いません。

### 開発チーム

```sh
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=team bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-team
python3 -B scripts/test-v3-team.py /path/to/fuzukue-v3-server
```

模擬モデルと一時リポジトリを使い、自律目標の確認、進捗と取込、判断待ち、長期記憶とスキル、
日報、実行予算を確認します。通信検査では実際のアカウントにアクセスせず、CLI の模擬応答で
利用停止、照会失敗、復旧、節約運転を確認します。

### 総合受付・AI 掲示板

```sh
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=office-plus bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-office-plus
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=office-claude bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-office-claude
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=office bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-office
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=office-stop bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-office-stop
python3 -B scripts/test-v3-office.py /path/to/fuzukue-v3-server
```

［対話］の左上の［＋］（`office-plus-menu.png`）から受付を置き、作業先を選ばずに依頼を書きます。
別の話題と往復したときの入力欄（`office-plus-chat.png`）と振り分け案（`office-plus-resumed.png`）を確認します。
受付を一覧から外して追加し直し（`office-plus-restored.png`）、下書きのまま予約できることと、余分な対話が増えないことを検査します。

模擬 CLI と使い捨ての Git リポジトリで、［総合受付］からの振り分け（`office-plan.png`）、
予約と判断待ち（`office-queue.png`）、重複した担当範囲の待機（`office-progress.png`）を確認します。
`office-preview.png` と `office-branch.png` は一時ホームの模擬履歴を取り込む前後です。
旧版の模擬履歴では、対話 ID 付きの一覧（`office-claude-import.png`）、質問と回答の確認
（`office-claude-preview.png`）、取込後の対話（`office-claude-imported.png`）を撮影します。
プレビューだけでは書き込まず、取込後も ID の対応表は端末にだけ残ることを検査します。
窓を閉じた後に先行作業を完了させ、待機していた予約の終了まで検査します。
`office-stop` では、対話で補足を書きかけのまま再試行中の予約を停止します（`office-stop.png`）。
停止後も下書きが残り（`office-stopped.png`）、別の予約は完了することを確認します。
通信検査では、再試行前の古い停止操作が届いても、新しい試行と別の予約が続くことを確認します。
モデルや検査の共通設定は `V3_SHOT_DEVELOPMENT=agents` の `agents-review.png` で確認できます。

### 作業モニターと定期実行

```bash
V3_SHOT_PACE=2 V3_SHOT_DEVELOPMENT=hub bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-hub
python3 -B scripts/test-v3-hub.py /path/to/fuzukue-v3-server
python3 -B scripts/test-v3-schedules.py /path/to/fuzukue-v3-server
```

模擬モデルを使って、複数の作業と判断待ち（`hub-overview.png`）、進捗と担当範囲（`hub-task.png`）、
繰り返しの条件（`hub-repeat.png`）、自動調整と作業実績（`hub-supervisor.png`）、
登録済みの予定（`hub-schedules.png`）を確認します。追加ツールの選択は `agents` の `agents-tools.png` で確認できます。
サーバー検査では通信中の連絡、失敗と再起動、許可済みモデルへの引き継ぎ、予定の重複防止と一時停止も確認します。

### すべて閉じて更新

```sh
FUZUKUE_BUILD_ID=1 V3_SHOT_UPDATES=ready V3_SHOT_PACE=2 bash scripts/shot.sh --fuzukue-v3 /tmp/fuzukue-update
```

GitHub Actions でビルドした Linux 版も検査できます。展開先の `V3SERVER` と `V3CLIENT` を指定し、
上のコマンドで `FUZUKUE_BUILD_ID=1` の代わりに `V3_SKIP_BUILD=1` を使います。

一時ホームの模擬 `gh` から開発版を取得し、照合後のボタン（`update-ready.png`）と未送信時の中止
（`update-unsent.png`）を確認します。別のウィンドウからも未送信の入力がある間は終了を止めます
（`update-peer-blocked.png`）。入力を片付けた後、両方の終了後に模擬インストーラーが一度だけ動くことも検査します。
実際の GitHub アカウントやアプリの導入先には触れません。

## PDF の比較用 HTML を撮影する

[紙面の比較](tex-sync.md#指定したページだけを重ねて比べる)で作った HTML は Chromium の
ヘッドレスモードで撮影します。GPUI や試験用サーバーを起動する必要はありません。
一時プロファイルを使い、新しい PNG に最初の組を保存します。

```sh
bash scripts/shot.sh --tex-review review.html review.png
```

実行ファイル名が `chromium` と異なる場合は環境変数 `CHROMIUM` にパスを指定します。

## シナリオを追加する

[shot-v3.py](../scripts/shot-v3.py) の既存の操作関数を使い、仮の原稿と資料を用意します。
入力やクリック後に保存が必要な操作では、`wait` でファイルやサーバーの状態を確かめます。
`shot` の引数が画像名になります。終了時には必要な画像だけを残します。

## 実機での確認

Xvfb で確認できるのは Linux 版の操作です。Windows ではスタートメニューから起動し、
タスクバーにピン留めして、いったん終了してから再び開きます。
表示倍率を変えて日本語入力中の文字やキャレットの位置を確認し、WSL への接続と保存も試します。

[旧クライアントの撮影手順](https://github.com/momota1029/fuzukue/blob/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/docs/headless.md)は当時のソースと一緒に参照できます。
