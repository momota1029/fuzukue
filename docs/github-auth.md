# GitHub と連携する

## fuzukue-client と fuzukue-server（v2）

v2 ではサーバーを実行するユーザーの GitHub CLI 認証を使います。サーバーで `gh auth login --hostname github.com` を実行すると、タイトルバーの GitHub メニューで投稿に使うアカウントを確認できます。「不具合を報告」では送信前に題名と診断情報を含む本文を編集できます。

報告先と追加の Issue リポジトリは、fuzukue-server のホームにある `config.toml` で設定します。報告先を省略した場合は `momota1029/fuzukue` を使います。Issue 番号だけを入力すると報告先のリポジトリで検索します。

```toml
[github]
report_repo = "momota1029/fuzukue"
issue_repos = ["owner/another-project"]
```

会話を開いた状態で GitHub メニューの「GitHub Issue スレッド」から Issue を紐づけると、コメントの閲覧と返信ができます。紐づけた後の外部コメントは、その会話の受信箱に入ります。「受付に転送」を押したコメントだけが受付に届き、受付が内容を要約します。

新着 Issue は会話ごとに受信を有効にできます。[v2 の受信手順](issue-intake.md) を参照してください。
