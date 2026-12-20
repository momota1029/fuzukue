# fuzukue

English: [README.md](README.md)

fuzukue は、AI エージェントと一緒に数学のノートや原稿を書き、研究を進めるための作業台です。GPUI のデスクトップアプリ `fuzukue-client` で会話、ノート、原稿、PDF を開きます。`fuzukue-server` が受付を担当し、プロジェクトの作業を Toryo に委ねます。

## v3 を試す

[Windows・WSL・Mac 用のプレリリース](https://github.com/momota1029/fuzukue/releases/tag/v3.0.0-preview.3)を[コマンドで導入](docs/experiments/fuzukue-v3.md#プレリリースを試す)できます。
見本の論文とスライドを紙面の上で編集できます。起動時に、定型応答のデモか、ログイン済みの Codex CLI を使う対話を選べます。Codex の利用には契約に応じて料金がかかります。

## ソースから起動する

macOS、Linux、Windows と WSL2 の手順は [開発版の初回セットアップ](docs/bootstrap-dev.md) を参照してください。サーバー側で Codex CLI または Claude Code にログインします。[Mac の手順](docs/install-mac.md)、[開発版の自己ビルド](docs/dev-self-build.md)、[署名付き配布版](docs/v2-github-release.md)、[テスト](docs/testing.md) も参照できます。

## 研究用のツール

編集可能な `.yu` 原稿で［Yumark プレビュー］を選ぶと、左でソースを書きながら右で組版結果を確認できます。同じフォルダーの章原稿や参考文献を別タブで書き換えると、保存前にプレビューに反映されます。[エンジンとフォントの準備](docs/yumark.md)を参照してください。

［＋］からチャットやファイルを直接開けます。書きかけの原稿に戻るには［前の作業］（Ctrl+Tab）、会話を探すには［検索］（Ctrl+K）を使います。[検索・ファイル一覧・設定から元の作業に戻る手順](docs/workspace-navigation.md#ラウンジと普段の画面を行き来する)を参照してください。

［＋］→［ワークスペースのフォルダー］（Ctrl+Shift+F）で、原稿を開いたまま[フォルダーを追加し、保存した場所へ切り替えられます](docs/workspace-navigation.md#ワークスペースのフォルダーを追加する)。前の作業へは Ctrl+Tab で戻れます。

画面上部の［ラウンジ］から、開発の仕様・コード・テスト、論文と出典、本の章をグループにまとめられます。Ctrl+Shift+H でラウンジのホームを開けます。執筆やレビューは会話なしで進められます。[ラウンジの使い方と共有範囲](docs/research-desk.md#ラウンジの使い方)を参照してください。

`cargo build --locked -p fuzukue-server` でビルドした後、Linux、WSL、macOS のリポジトリ直下から実行します。スキルの書き出し先には未作成のディレクトリを指定します。

```sh
target/debug/fuzukue-server research-harness --help
target/debug/fuzukue-server research-harness export-skills ./research-skills
target/debug/fuzukue-server pdf-audit /path/to/project paper.pdf
```

[研究ハーネス](docs/research-harness-port.md) には、執筆と研究手順のコマンド、テンプレート、HTML のコメント機能が含まれます。[PDF 検査](docs/pdf-audit.md) でリンク、しおり、SyncTeX を調べられます。受付からは [メール](docs/mail.md)、[フォルダーの読み取り許可](docs/folder-grants.md)、[GitHub Issue の受付](docs/issue-intake.md) が使えます。

## 報告・質問・貢献

本家の clone またはフォークから v2 を試す場合は、[開発版のビルドと復旧](docs/dev-self-build.md) を参照してください。

利用者やコントリビューターからの不具合報告、提案、質問は [GitHub Issues](https://github.com/momota1029/fuzukue/issues) で受け付けます。メンテナーの開発計画は [ロードマップのデッキ](roadmap/README.md) で管理します。Issue やプルリクエストを開く前に、[貢献ガイド](CONTRIBUTING.ja.md) と [AI と一緒に PR を送る手順](docs/contributing-with-ai.md) を参照してください。

## セキュリティ

このリポジトリでは、GitHub の非公開の脆弱性報告が有効です。GitHub の [非公開の報告フォーム](https://github.com/momota1029/fuzukue/security/advisories/new) から報告してください。

## ライセンス

fuzukue の自作コードは `MIT OR Apache-2.0` で公開します。[MIT License](LICENSE-MIT) または [Apache License 2.0](LICENSE-APACHE) のどちらかを選べます。同梱する第三者のコードや素材には、それぞれのライセンスが適用されます。[第三者ライセンス](THIRD_PARTY_NOTICES)
