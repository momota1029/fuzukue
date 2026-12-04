# Toryo を使った委譲（試験運用）

Linux または同じ WSL ディストリビューション内で、secretaire と同じソースからビルドした `toryo-server <management-directory> <actor-id> --agent-owner --owner-key-file <key-path>` を別プロセスで起動します。標準出力にはソケットのパスだけが出力され、owner key は新規作成する最大権限 0600 のファイルに渡されます。ファイルの親ディレクトリは他のユーザーがアクセスできない場所にし、secretaire に渡した後はファイルを削除してください。既存ファイルやシンボリックリンクは上書きしません。互換用の `--agent-owner` だけを使う場合は owner key が標準出力の 2 行目に出るため、ログに保存せず、専用パイプで直接受け取る必要があります。

Toryo のクライアントで、secretaire の作業ディレクトリと同じ Git ワークスペースを登録して開きます。登録・オープンの API は [client.rs](../crates/toryo-core/src/client.rs) と [クライアントのスモークテスト](../crates/toryo-core/tests/codex_client_smoke.rs) にあります。弱い分離の承認は自動で行いません。

secretaire の起動環境に次を設定すると、対応する委譲で Toryo を選びます。

- `FUZUKUE_DELEGATE_BACKEND=toryo`
- `FUZUKUE_TORYO_SOCKET`: 同じユーザーで接続できる Unix ソケットの絶対パス
- `FUZUKUE_TORYO_OWNER_KEY`: 現在のサーバーの owner key
- `FUZUKUE_TORYO_WORKSPACE`: 登録して開いたワークスペース ID

ソケットと owner key はサーバーの再起動ごとに変わります。セレクターを設定しなければ従来の委譲経路を使います。

現在 Toryo で実行する対象は、プラン権限の読み取り専用 Codex 作業です。モデルを明示し、通常の作業役として起動し、追加フォルダー権限・引き継ぎセッション・ブラインドレビュー・issue 指定・実行権限の指定を使わない作業に限ります。対象のワークスペースが開いており、ネットワークを許可せず、必要な分離条件が利用可能で、ジョブ専用 MCP 接続と指定モデル・effort を利用できる必要があります。方針の作業役や名前付き作業役も従来経路です。

既存の会話から依頼するときは、フロントデスクがツールを呼べる権限モードを使い、通常の `delegate` に `read_only: true`、Codex の `model`、`touches: []` を指定します。この指定では会話の権限を切り替えても、作業役の権限はプランに固定されます。セレクターを設定していない場合も、従来の作業役を同じプラン権限で実行します。

対象外または事前確認に失敗した作業は、元の条件のまま従来経路で実行します。ジョブの詳細には `execution_backend` と `execution_backend_reason` を記録します。Toryo への提出を試みた後や、提出済みか不明なときは従来経路に切り替えません。提出要求 ID と Toryo ジョブ ID の対応は保存しますが、owner key とジョブ専用 MCP の接続情報は保存しません。

書き込み権限（workspace-write / allow-all）は未対応です。対応には、Toryo が保存した成果を元の作業ディレクトリへ反映する手順、宣言された書き込み範囲と実行権限の維持、承認・競合・中断時の回復の検証が必要です。現在はこれらの権限を要求した作業を従来経路で実行します。
