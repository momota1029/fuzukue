server-request-error = 操作を完了できませんでした: { $detail }
server-workspace-error = ワークスペースを開けませんでした: { $detail }
server-test-discovery-error = テストを検出できませんでした: { $detail }
server-git-error = Git の操作に失敗しました: { $detail }
server-thread-not-found = スレッドが見つからない
server-thread-running = スレッドは実行中
server-message-required = メッセージを入力する
server-too-many-attachments = 添付が多すぎます
server-no-comments = 送るコメントがない
server-codex-exited = Codex app-server が終了した
source-cards-resolve = TeX 原稿のルートを解決できない
source-cards-no-root = TeX 原稿のルートが見つからない
source-cards-select-root = TeX 原稿のルートを選択
source-cards-repository = 原稿の Git 作業ツリーを特定できない
source-cards-locked = 原稿の状態がロックされている
source-cards-invalid-state = 原稿の map または patch が破損しているか、組が不完全
source-cards-base-mismatch = patch の基点が確定済み map と一致しない
source-cards-scan = 原稿カードを更新できない
source-cards-storage = 原稿の状態ファイルを読み書きできない
source-cards-not-open = この原稿のカードは開かれていない
source-cards-stale = 原稿カードが更新された。最新の世代を読み込む
source-cards-too-large = 原稿カードの応答がサイズの上限を超えている
source-cards-invalid-range = 原稿カードの取得範囲が無効
approval-run-command = コマンドの実行: { $command }{ $reason }
approval-change-files = ファイルの変更{ $reason }
approval-grant-turn-permissions = このターンに権限を付与: { $permissions }{ $reason }
approval-codex-mcp-elicitation = { $server } からの MCP リクエスト: { $message }
approval-codex-unsupported-request = Codex が { $method } を要求しました。このクライアントはこの要求に対応していません。{ $detail }
approval-git-push = Git プッシュ · { $source } → { $destination }{ "\u000A" }{ $urls }
approval-worker-write = 変更予定外の { $tool } · { $path }{ "\u000A" }SHA-256: { $hash }{ "\u000A" }{ $diff }
approval-git-push-findings = Git プッシュ · { $source } → { $destination }{ "\u000A" }{ $urls }{ "\u000A\u000A" }まだリモートにないコミットで記録した個人情報の指摘:{ "\u000A" }{ $findings }
server-privacy-findings-committed = 個人情報の指摘が { $count } 件ある状態で { $commit } をコミットした。プッシュの前に次の場所を確かめる。{ "\u000A" }{ $locations }
approval-worker-tests = { $directory } でテストを実行{ "\u000A" }{ $commands }
approval-git-pull = Git 取り込み（早送りのみ） · { $source } → { $destination }{ "\u000A" }{ $urls }
approval-create-issue = { $repo } に Issue を作成{ "\u000A\u000A" }{ $title }{ "\u000A\u000A" }{ $body }
approval-mark-issue-ready = { $repo }#{ $number } に dot:ready を付ける
approval-merge-issue = { $repo }#{ $number }「{ $title }」の成果を取り込み、GitHub に結果をコメントして閉じる{ "\u000A\u000A" }{ $changes }{ "\u000A\u000A" }{ $summary }
server-inbox-error = 添付を保存できませんでした: { $detail }
server-building-pdf = PDF 作成中…
server-built-pdf = PDF 作成完了
server-job-cancelled = 中止しました
server-review-running = 査読中…
server-review-superseded = 変更を取り込んだ
server-review-error = 査読に失敗しました: { $detail }
server-review-skipped = 査読を見送りました: { $detail }
server-compacting = 圧縮中…
server-compacted = 圧縮した
server-compaction-error = 圧縮に失敗しました: { $detail }
server-git-pushed = プッシュした
server-git-pulled = 取り込みが完了した
server-git-committed = コミットした · { $detail }
server-plan-done = 完了条件を満たした
server-plan-waiting = 確認したい点がある
server-plan-next = 次は { $detail }
server-plan-updated = 方針を更新: { $detail }
server-worker-question = 並行作業からの質問
server-front-desk-reply = 受付からの回答
server-default-model = { $detail } 既定
server-paused = 休憩中
server-claude-rate-limit = Claude が使用量の上限で止まった
server-rate-window = { $backend } の { $window } 枠が { $percent }
server-plan-update-error = 方針を更新できませんでした
server-goal-continuation-error = 目標を継続できませんでした
server-plan-review-error = 方針の見直し: { $detail }
server-tool-guard-desk = このターンでツールの呼び出しが上限を超えた。次のターンまで Fuzukue のツールを停止した。
server-tool-guard-worker = { $label } は上限を超えてもツールの呼び出しが続いたため停止した。作業ツリーと途中経過は残した。
server-front-desk-error = 受付への連絡: { $detail }
server-front-desk-switch-wait = 受付への連絡: 相手を替えるには Claude のターンの完了を待つ
server-claude-switch-wait = 相手を替えるには Claude のターンの完了を待つ
server-partner-switch-wait = 相談役を替えるにはターンの完了を待つ
server-codex-stopped = Codex: 止めた
server-bounded-edit-failed = { $attempts } 回試しましたが、修正と確認を終えられませんでした。作業が止まった理由は次のとおりです。{ $detail }
server-bounded-edit-needs-user = 修正を終えるには、次の点について判断または対応が必要です。{ $detail }
server-thread-save-error = スレッドを保存できない: { $detail }
server-agent-usage-error = 作業役の集計: { $detail }
server-resume-error = 再開できない: { $detail }
server-auto-approval-error = 自動承認に失敗しました: { $detail }
server-invalid-message = 不正な要求: { $detail }
server-codex-error = Codex: { $detail }
server-full-approval-until = 完全承認モードは { $at } まで有効{ "\u000A" }確認なしで進む: シェル、ファイル編集、手元で動くツール、作業の委譲、コミットとパッチの取り込み（個人情報の指摘がある場合も含み、プッシュの前にもう一度示す）。{ "\u000A" }確認する: プッシュ、公開などの外部への書き込み、Web へのアクセス、履歴を失う Git 操作、管理者権限の要るインストール、サーバーの認証情報、判定できないコマンド、外部の入力で始まったターン。「毎回確認」と「計画」のスレッドは引き続き確認する。{ "\u000A" }例外: 自動承認にする前に、起動設定で承認を auto か never と明示して起動した作業役は、その設定のままで、確認しないことがある。{ "\u000A" }コマンドの判定で防げるのはうっかりした誤りだけで、作業は隔離されない。外部の入力が届いた後も、ファイル編集は続くことがある。
server-full-approval-until-disabled = 完全承認モードは停止するまで有効{ "\u000A" }確認なしで進む: シェル、ファイル編集、手元で動くツール、作業の委譲、コミットとパッチの取り込み（個人情報の指摘がある場合も含み、プッシュの前にもう一度示す）。{ "\u000A" }確認する: プッシュ、公開などの外部への書き込み、Web へのアクセス、履歴を失う Git 操作、管理者権限の要るインストール、サーバーの認証情報、判定できないコマンド、外部の入力で始まったターン。「毎回確認」と「計画」のスレッドは引き続き確認する。{ "\u000A" }例外: 自動承認にする前に、起動設定で承認を auto か never と明示して起動した作業役は、その設定のままで、確認しないことがある。{ "\u000A" }コマンドの判定で防げるのはうっかりした誤りだけで、作業は隔離されない。外部の入力が届いた後も、ファイル編集は続くことがある。
server-worker-sandbox-unavailable = 作業役をプロセスごと隔離する bubblewrap は利用できません。CLI の権限確認で作業を続けます。
server-full-approval-off = 期限付きの「全て許可」を解除した。

server-parallel-limit = 並行数の上限に達している（{ $running }/{ $limit } 件が実行中。このスレッドの設定: { $setting ->
    [normal] 標準
    [economy] 節約
   *[full] 全力
    }）
server-usage-hold = { $backend } の使用量がリセット前に尽きる見込みのため保留中（リセット: { $reset }。消費が緩めば先に開始する）
server-usage-parallel = { $backend } の使用量に余裕がないため並行数を制限中（{ $running }/{ $limit } 件が実行中）
server-parallel-start-delay = 次の作業の開始間隔を確保中（{ $running }/{ $limit } 件が実行中。このスレッドの設定: { $setting ->
    [normal] 標準
    [economy] 節約
   *[full] 全力
    }）

server-job-wait-soft-cap = 同時実行数が通常上限に到達（実行中 { $running } 件、上限 { $limit } 件{ $unknown ->
    [true] 、変更予定のパスが不明
   *[false] { "" }
    }）。
server-job-wait-hard-cap = 同時実行数が最大上限に到達（実行中 { $running } 件、上限 { $limit } 件）。
server-job-wait-overlap = 「{ $title }」と変更予定のパス（{ $path }）が重複しているため、その作業の終了後に開始。
server-job-wait-overlap-unknown = 「{ $title }」の変更予定のパスが不明なため、その作業の終了後に開始。
server-job-wait-load = このコンピューターの負荷が高い（現在の CPU 負荷 { $load }、上限 { $limit }）。
server-job-wait-memory = このコンピューターの空きメモリが不足（現在 { $available } MiB、必要 { $minimum } MiB）。
server-job-wait-draining = サーバー更新のため、新規作業の開始を保留中。
server-job-wait-usage-pause = { $backend ->
    [goal] 目標の使用量により一時停止中
   *[backend] { $backend } の使用量により一時停止中
    }
server-job-wait-usage-resume = { server-job-wait-usage-pause }（再開 { $reset }）。
server-job-wait-backend = { $backend } の起動後に開始。
server-job-wait-earlier = 「{ $title }」の開始後に実行。
server-job-wait-slots = 作業枠に空きがない。
server-job-wait-goal-paused = 目標が一時停止中。
server-job-wait-storage = 保存済みの依頼を準備中。

server-canary-github-unavailable = 試運転からは GitHub を操作できない。
server-canary-action-unavailable = この操作は試運転中には使えない。
server-canary-report-unavailable = 試運転からは不具合を送信できない
server-canary-git-remote-unavailable = 試運転からは Git のリモート操作ができない。
server-update-confirm-action = 利用者の了承を得てから confirm=true で実行してください。
server-git-checkout-changed = この依頼は{ $requested }で出されたが、現在のチェックアウトは{ $current }。何も変更していない。{ $requested }に戻して、もう一度依頼してください。
server-update-or-shutdown-busy = サーバーの更新または停止のため、操作を受け付けられない。稼働に戻ってからやり直してください。
server-canary-single-listen-address = 試運転には待ち受けアドレスが一つ必要
server-canary-loopback-listen-address = 試運転は 127.0.0.1 で待ち受ける
server-canary-ended-after-restart = サーバーが再起動したため、試運転は終了した。{ "\u000A" }
server-update-procfs-required = 実行中のサーバーの保存には Linux の procfs が必要
server-canary-server-shutting-down = サーバーの終了処理が進んでいる
server-canary-swap-in-progress = サーバーの入れ替え中
server-canary-source-required = 自己更新のソースを設定してください
server-canary-positive-duration-required = canary_minutes には正の分数を指定してください
server-canary-isolation-linux-required = 試運転のファイル隔離には Linux が必要
server-canary-update-in-progress = サーバーの更新が進んでいる
server-canary-running-not-found = 稼働中の試運転が見つからない
server-canary-ended = 試運転は終了した
server-canary-promotion-in-progress = 試運転を昇格中
server-canary-source-not-found = 自己更新のソースが見つからない
server-canary-source-changed = 試運転を作ったあとに更新元のブランチまたはコミットが変わった（候補 { $commit }、現在 { $head }）。試運転を作り直してください
server-canary-stopped = 試運転を終了した。{ "\u000A" }
server-canary-connect-url = 試運転につなぐ URL は ws://{ $addr }/ws。{ "\u000A" }
server-canary-chat-login = 試運転でチャットを使うには、試運転用の CLI ログインか API キーが必要になる場合があります。{ "\u000A" }
server-canary-temp-removed = 試運転の一時ディレクトリを 1 件削除した。{ "\u000A" }
server-canary-stopped-with-server = サーバーの終了に合わせて試運転を終了した。{ "\u000A" }
server-canary-swap-cancelled = 入れ替えを中止した。{ "\u000A" }
server-canary-process-stopped = 試運転のサーバーを 1 件停止した。{ "\u000A" }
server-canary-windows-skipped = 試運転では Windows クライアントの事前ビルドと配布を省く。{ "\u000A" }
server-canary-project-independent-required = canary_project には本番と更新元から独立したディレクトリを指定してください
server-canary-project-required = canary_project にディレクトリを指定してください
server-canary-discarded-at-expiry = 制限時間に達したので、試運転を自動で破棄した。{ "\u000A" }
server-canary-process-exited = 試運転のサーバーが終了した ({ $status })
server-canary-expired = 試運転の制限時間に達した
server-canary-promoting-candidate = 試運転で使った候補を本番へ昇格する。{ "\u000A" }
server-canary-exited-before-health-check = ヘルスチェックの前に試運転のサーバーが終了した ({ $status })
server-canary-health-check-timed-out = 試運転のヘルスチェックが時間内に通らなかった
server-canary-free-port-not-found = 試運転用の空きポートが見つからない
server-canary-landlock-required = 試運転のファイル隔離には Landlock ABI 3 以降が必要

server-git-agent-guidance = 変更を示すときは git_status と git_diff を使う。利用者から頼まれたときや合意した変更が完了したときは、作業の区切りごとに要点が伝わるメッセージを書いて git_commit する。プッシュは利用者から頼まれたときだけ git_push で行う。ブランチの取り込みはターンの権限設定に従う。「全て許可」以外では、対象ブランチと後片付けの指定を利用者に確認してから merge_branch を呼び出す。
