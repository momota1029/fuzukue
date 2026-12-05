# スレッド TODO の受け入れ確認

2026-12-05、`c30e195a` の Linux ビルドを、使い捨ての server home、Toryo 管理領域と Git プロジェクト、Toryo が新規生成した owner key、ポート 49887 で確認した。実際にサインインした Codex を窓口に使い、クライアントプロトコルで会話を送った。GUI の操作は確認していない。

- README のタイトル確認と行数確認を順番に依頼すると、窓口は TODO を 2 件作成し、前者を委譲した。祝賀メッセージが必要かという人だけの判断は会話で尋ね、TODO に入れなかった。
- 最初のジョブは `Acceptance fixture` を返して完了し、TODO は README の 1 行目を根拠として done になった。open work から消え、2 件目のジョブが自動で開始した。2 件目も 3 行と報告して根拠付きで done になった。
- server を再起動した後、両ジョブの completed 状態と両 TODO の根拠がデータベースに残り、元スレッドの open work は空だった。別スレッドの仕様判断待ち TODO も open work に残った。
- 未定義の reminders 機能では `consult` の進捗が現れ、窓口は TODO を判断待ちにして、アプリ内表示か期限時の通知かを一問だけ尋ねた。別の設計相談では `consult` の進捗が現れ、SQLite を主保存先にし Markdown を本文に使う案と、ファイル直接編集や同期のトレードオフを回答した。プロトコルの進捗表示は相談の呼び出しを示すが、相談の返答そのものは記録していないため、相談結果が最終回答へどう反映されたかは独立に検証できない。

相談モデルの未設定時の実装上の選択は Codex が `gpt-6.2-astra`、Claude Code が `opus`。今回の Codex 窓口は consult を上書きせずに実行した。Claude Code の相談は今回実行しておらず、実際の接続成功やサービス側のモデル解決は未確認。

`bash scripts/worker-cargo.sh test -q -p fuzukue-server` は専用 target と TMPDIR で 25 件成功。Toryo と server は確認後に停止した。今回コードの不具合は確認されなかった。
