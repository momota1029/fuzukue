# スレッド TODO の受け入れ確認

## 開発チャットだけでの合成テスト（2026-12-18）

[撮影手順](headless.md)の `--development-chat` で、Yulang の開発を想定した架空の会話を Linux で再生した。日本語・英語ともに発言は 6 回、タブは 1 枚。作業計画の作成、手動の割り当て、タブの切り替えは各 0 回。

1. 説明書の例は後回し、診断の修正は文言の判断待ちにした。図を描くという思いつきからは TODO も作業も増えなかった。名前解決の不具合を記録した時点で未着手は計 3 件。
2. 「内側の x が外側の x を隠す場合」と元の項目を絞り込み、許可した 1 件だけを委託した。[休憩中の会話と入力途中の文](../screenshots/development-chat/ja/chat-discussion-narrow.png)に作業中 1 件、未完了 3 件と表示された。
3. 420 px 幅で過去の発言を読んでいる間に完了通知を流した。受信前後で表示位置、入力先、未送信の文、カーソル位置は同じで、ダイアログも追加の送信もなかった。末尾に戻ると変更内容とファイル名、テスト名が見え、根拠を 1 回開くとログ名も読めた。[休憩の続きを送信](../screenshots/development-chat/en/chat-continued.png)しても残り 2 件は始まらなかった。

| 結果と未送信の文 | 1280 px | 420 px |
|---|---|---|
| 日本語 | [通常幅](../screenshots/development-chat/ja/chat-result.png) | [狭幅](../screenshots/development-chat/ja/chat-result-narrow.png) |
| 英語 | [通常幅](../screenshots/development-chat/en/chat-result.png) | [狭幅](../screenshots/development-chat/en/chat-result-narrow.png) |

使い捨ての Rust の例で、外側から探すと `inner_wins` が失敗し、内側から探す修正後に成功することを撮影前に検査した。作業報告はこの結果を台本で再現した。クライアントはテスト用サーバーから通常の会話の購読経由で報告を受け取った。別のサーバーテストでは各投稿を再送して重複がないこと、別スレッドに作業が漏れないこと、データベースを開き直しても完了根拠が残ることを確かめた。

窓口の解釈と選択、作業役の応答は固定した。未着手の候補に残る「後で」の扱いや休憩の判断は窓口への指示に依存する。実際の AI の判断精度、Yulang 本体、実機の IME や人が感じる中断の程度は評価していない。

## 以前の接続試験（2026-12-05）

2026-12-05、`c30e195a` の Linux ビルドを、使い捨ての server home、Toryo 管理領域と Git プロジェクト、Toryo が新規生成した owner key、ポート 49887 で確認した。実際にサインインした Codex を窓口に使い、クライアントプロトコルで会話を送った。GUI の操作は確認していない。

- README のタイトル確認と行数確認を順番に依頼すると、窓口は TODO を 2 件作成し、前者を委譲した。祝賀メッセージが必要かという人だけの判断は会話で尋ね、TODO に入れなかった。
- 最初のジョブは `Acceptance fixture` を返して完了し、TODO は README の 1 行目を根拠として done になった。open work から消え、2 件目のジョブが自動で開始した。2 件目も 3 行と報告して根拠付きで done になった。
- server を再起動した後、両ジョブの completed 状態と両 TODO の根拠がデータベースに残り、元スレッドの open work は空だった。別スレッドの仕様判断待ち TODO も open work に残った。
- 未定義の reminders 機能では `consult` の進捗が現れ、窓口は TODO を判断待ちにして、アプリ内表示か期限時の通知かを一問だけ尋ねた。別の設計相談では `consult` の進捗が現れ、SQLite を主保存先にし Markdown を本文に使う案と、ファイル直接編集や同期のトレードオフを回答した。プロトコルの進捗表示は相談の呼び出しを示すが、相談の返答そのものは記録していないため、相談結果が最終回答へどう反映されたかは独立に検証できない。

相談モデルの未設定時の実装上の選択は Codex が `gpt-6.2-astra`、Claude Code が `opus`。今回の Codex 窓口は consult を上書きせずに実行した。Claude Code の相談は今回実行しておらず、実際の接続成功やサービス側のモデル解決は未確認。

`bash scripts/worker-cargo.sh test -q -p fuzukue-server` は専用 target と TMPDIR で 25 件成功。Toryo と server は確認後に停止した。今回コードの不具合は確認されなかった。
