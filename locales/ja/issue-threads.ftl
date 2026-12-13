github-link = Issue に紐づける
github-unlink = GitHub の紐づけを外す
github-enter-reference = 番号か URL を入力
github-reference = Issue または PR の番号か URL
github-policy = GitHub の応対方針
github-policy-notify = 知らせるだけ
github-policy-ask = 受付が応対
github-policy-allow = 受付に任せる
github-open = 開いている
github-closed = 閉じた
github-merged = マージ済み
github-reopened = 再開した
github-comment = コメント
github-review = レビュー
github-review-comment = レビューへのコメント
github-labeled = ラベルを追加
github-unlabeled = ラベルを削除
github-check = CI チェックの更新
github-reply = GitHub に返信
github-posting = 投稿中…
github-reply-posted = GitHub に返信を投稿した
github-linked-thread = 紐づいたスレッドを開く · { $title }
github-waiting = GitHub のレート制限で監視を休止中。再試行まで { $time }。
github-batch = GitHub の更新（{ $count } 件）
github-approve-comment = { $item } に次のコメントを投稿しますか？
    { $body }
github-approve-labels = { $item } のラベルを変更しますか？
    追加: { $add }
    削除: { $remove }
github-approve-close = GitHub Issue { $item } を閉じますか？
    理由: { $reason ->
        [completed] 完了
       *[not_planned] 対応予定なし
    }{ $has_comment ->
        [yes] { "\u000A\u000A" }クローズ時のコメント:{ "\u000A" }{ $comment }
       *[no] { "" }
    }
github-reply-disconnected = GitHub の投稿結果が届く前に接続が切れた。
github-respond = 対応する
github-respond-all = まとめて対応する
github-respond-sending = 対応を申し込み中…
github-respond-legacy = 対応を申し込んだ。このサーバーでは進み具合を表示できない。
github-respond-unconfirmed = サーバーから対応状況を確認できなかった。もう一度試せる。
github-respond-queued = 対応の順番待ち。
github-respond-thread-busy = このスレッドで進行中の作業が終わるまで待機中。
github-respond-waiting-planner = このスレッドの計画が応答を許可するまで待機中。
github-respond-usage = エージェントの利用上限がリセットされるまで待機中。
github-respond-waiting-server = サーバーが応答を開始できるまで待機中。
github-respond-started = このスレッドで対応を開始した。
github-respond-rejected = サーバーがこのスレッドで対応を受け付けられなかった。スレッドを開き直して再試行できる。
github-respond-intake-changed = このスレッドはこの Issue の受付から外れた。現在の受付スレッドを開いて対応できる。
github-respond-unavailable = このサーバーでは GitHub の更新に対応できない。
github-respond-failed = サーバーがこのスレッドで対応を始められなかった。もう一度試せる。
github-author-owner = あなた
github-author-agent = エージェントの報告
github-author-other = その他の投稿者
github-full = 全文
github-more = その他の操作
github-issue-opened = 新しい Issue · { $title }
github-issue-repo-format = Issue のリポジトリは owner/name で指定する。
github-issue-repo-denied = Issue のリポジトリは [github].issue_repos の許可一覧に含まれていない。
github-approve-tracking-issue = { $repo } に from-fuzukue ラベル付きで Issue を作成{ "\u000A\u000A" }{ $title }{ "\u000A\u000A" }{ $body }
github-intake-set = このスレッドを Issue の受付にする · { $repo }
github-intake-remove = 受付を外す · { $repo }
github-intake-badge = 受付
github-intake-badge-repo = { $repo } の Issue 受付
github-intake-move = Issue の受付を移す
github-intake-move-question = { $repo } の Issue 受付を「{ $title }」からこのスレッドへ移す？
github-intake-open = この Issue のスレッドを開く
github-intake-back = Issue の受付に戻る
github-intake-issue-opened = 新しい Issue
github-intake-pr-opened = 新しい PR

github-approve-read-repo = 連携中の GitHub アカウントで { $repo } を読み取りますか？今回の操作を続けるには「許可」を押してください。

github-v2-issues = GitHub Issue スレッド
github-v2-reference = Issue 番号または GitHub Issue の URL
github-v2-no-links = この会話に紐づいている GitHub Issue はありません。
github-v2-reference-error = 正の Issue 番号、または GitHub Issue の URL を入力してください。
github-v2-repo-denied = このリポジトリはサーバーの GitHub 設定で許可されていません。
github-v2-auth-cli = サーバーで gh auth login を実行し、GitHub に接続してください。
github-v2-missing = この項目はこの会話にありません。
github-v2-empty = 投稿する本文を入力してください。
github-v2-failed = GitHub の操作に失敗しました。投稿をやり直す前に GitHub を確認してください。
github-v2-back = 紐づいた Issue 一覧
github-v2-refresh = Issue を更新
github-v2-review = GitHub のコメントを確認
github-v2-untrusted = このコメントは信頼されていない外部の内容です。転送すると受付が内容を要約します。
github-v2-forward = 受付に転送
github-v2-forwarded = GitHub から転送されたコメント · { $issue }
github-v2-enable = この会話で新着 Issue を受信
github-v2-enabled = 受信中
github-v2-disable = 受信を停止
github-v2-review-issue = GitHub Issue を確認
github-v2-untrusted-issue = この Issue は信頼されていない外部の内容です。転送すると受付が内容を要約します。
github-v2-forwarded-issue = GitHub から転送された Issue · { $issue }
