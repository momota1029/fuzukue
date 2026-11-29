thread-details-available-tools = 使える道具
thread-details-clear-long-term-goal = 長期目標を解除
thread-details-cli-default = CLI 既定
thread-tools-partner = 相談役・作業役の設定
thread-tools-agents = スレッドのエージェント設定
thread-tools-artifacts = スレッドの成果物
thread-details-compact-session = セッションを圧縮
thread-details-complete = 完了
thread-details-completed = 済んだこと
thread-details-completion-criteria = 完了条件
thread-details-default = 既定
thread-details-default-model = 既定モデル
thread-details-default-worker = 既定の作業役
thread-details-deleted = { $label }{ STATUS_SEPARATOR() }削除済み
thread-details-input-cache = 入力のキャッシュ 読込 { $read }{ STATUS_SEPARATOR() }作成 { $written }
thread-details-session-copy-tooltip = { $id }{ "\u000A" }クリックでコピー
thread-details-next-steps = 次の手順
thread-details-partner = 相手
thread-details-paused-resume-time-unknown = 休止中{ STATUS_SEPARATOR() }再開時刻未定
thread-details-paused-until = 休止中{ STATUS_SEPARATOR() }{ $time }に再開
thread-details-plan = 方針
thread-details-plan-history = 過去の履歴
thread-details-planner = 方針役
thread-details-reasoning = 思考 { $effort }
thread-details-reasoning-effort = 思考 { $effort }
thread-details-requesting-compaction = 圧縮を要求中…
thread-details-review-plan = 方針を見直す
thread-details-settings-for-this-thread = このスレッドで使う設定
thread-details-throttled = 減速中
thread-details-to-verify = 確認すること
thread-details-tokens-until-auto-compaction = 自動圧縮まで { $count } トークン
thread-details-unsuccessful-approaches = 試して駄目だった方法
thread-details-worker = 作業役
thread-details-pace-full = 全力（上限なし）
thread-details-pace-normal = 標準（最大 { $limit } 件）
thread-details-pace-economy = 節約（最大 { $limit } 件）
thread-details-goal-title = 目標: { $title }
thread-details-goal-steps = 進み具合: { $done }/{ $total } 手順
thread-details-goal-pace = 並行数: { $pace }
thread-details-goal-pace-unset = 未設定
thread-details-goal-pace-tooltip = 同時に実行するジョブの上限。節約では方針の更新間隔も長くなり、使用量を抑える。
thread-details-goal-status = 状態: { $state }
thread-details-goal-ready = 進めてよい
thread-details-goal-waiting = 待ち
thread-details-goal-verification = 完了（確認待ち）
thread-details-step-blocked = 確認が必要: { $reason }
thread-details-pause-goal = 目標を一時停止
thread-details-goal-attention-question = 質問がある
thread-details-goal-attention-waiting = 入力待ち

command-parallel-setting = 並行数: { $setting ->
    [full] { thread-details-pace-full }
    [normal] { thread-details-pace-normal }
    [economy] { thread-details-pace-economy }
   *[unset] { thread-details-goal-pace-unset }
    }

folder-grant-heading = フォルダー
folder-grant-empty = 有効なフォルダー許可はありません
folder-grant-add = フォルダーを追加
folder-grant-path = サーバー上のフォルダーの絶対パス
folder-grant-allow-for = 読み取りを許可する期間
folder-grant-this-turn = このターンだけ
folder-grant-one-hour = 1 時間
folder-grant-today = 今日中
folder-grant-until-thread-ends = スレッド終了まで
folder-grant-no-expiry = 無期限
folder-grant-duration = 読み取り専用（{ $expiry }）
folder-grant-expires-at = 有効期限 { $time }
folder-grant-granted-by = 許可した利用者 { $principal }
folder-grant-revoke = 取り消す
folder-grant-cancel = キャンセル
folder-grant-audit = 読み取り履歴
folder-grant-audit-empty = フォルダー許可を使った読み取りはありません
folder-grant-audit-latest = 最新
folder-grant-audit-older = 以前
server-folder-access-request = { $path } の読み取り許可
thread-details-review-request = 方針画面からの見直し依頼
