thread-details-available-tools = Available tools
thread-details-clear-long-term-goal = Clear long-term goal
thread-details-cli-default = CLI default
thread-tools-partner = Partner and worker settings
thread-tools-agents = Thread agent settings
thread-tools-artifacts = Thread artifacts
thread-details-compact-session = Compact session
thread-details-complete = Complete
thread-details-completed = Completed
thread-details-completion-criteria = Completion criteria
thread-details-default = Default
thread-details-default-model = Default model
thread-details-default-worker = Default worker
thread-details-deleted = { $label }{ STATUS_SEPARATOR() }Deleted
thread-details-input-cache = Input cache: { $read } read{ STATUS_SEPARATOR() }{ $written } written
thread-details-session-copy-tooltip = { $id }{ "\u000A" }Click to copy
thread-details-next-steps = Next steps
thread-details-partner = Partner
thread-details-paused-resume-time-unknown = Paused{ STATUS_SEPARATOR() }Resume time unknown
thread-details-paused-until = Paused{ STATUS_SEPARATOR() }Resumes in { $time }
thread-details-plan = Plan
thread-details-plan-history = Past history
thread-details-planner = Planner
thread-details-reasoning = Reasoning: { $effort }
thread-details-reasoning-effort = Reasoning: { $effort }
thread-details-requesting-compaction = Requesting compaction…
thread-details-review-plan = Review plan
thread-details-settings-for-this-thread = Settings for this thread
thread-details-throttled = Throttled
thread-details-to-verify = To verify
thread-details-tokens-until-auto-compaction = { $count } tokens until auto-compaction
thread-details-unsuccessful-approaches = Unsuccessful approaches
thread-details-worker = Worker
thread-details-pace-full = Full (unlimited)
thread-details-pace-normal = Normal (up to { $limit })
thread-details-pace-economy = Economy (up to { $limit })
thread-details-goal-title = Goal: { $title }
thread-details-goal-steps = Progress: { $done }/{ $total } steps
thread-details-goal-pace = Parallel jobs: { $pace }
thread-details-goal-pace-unset = Unset
thread-details-goal-pace-tooltip = Maximum jobs running at once. Economy also slows plan updates and saves usage.
thread-details-goal-status = Status: { $state }
thread-details-goal-ready = Ready to proceed
thread-details-goal-waiting = Waiting
thread-details-goal-verification = Done (verification pending)
thread-details-step-blocked = Needs confirmation: { $reason }
thread-details-pause-goal = Pause goal
thread-details-goal-marker = Has a goal: { $title }
thread-details-goal-attention-blocked = { $count ->
    [one] Step waiting on you ({ $count })
   *[other] Steps waiting on you ({ $count })
    }
thread-details-goal-attention-question = Question pending
thread-details-goal-attention-waiting = Awaiting input

command-parallel-setting = Parallel jobs: { $setting ->
    [full] { thread-details-pace-full }
    [normal] { thread-details-pace-normal }
    [economy] { thread-details-pace-economy }
   *[unset] { thread-details-goal-pace-unset }
    }

folder-grant-heading = Folders
folder-grant-empty = No active folder grants
folder-grant-add = Add folder
folder-grant-path = Absolute folder path on the server
folder-grant-allow-for = Allow read-only access for
folder-grant-this-turn = This turn
folder-grant-one-hour = 1 hour
folder-grant-today = Today
folder-grant-until-thread-ends = Until the thread ends
folder-grant-no-expiry = No expiry
folder-grant-duration = Read-only for { $expiry }
folder-grant-expires-at = Expires at { $time }
folder-grant-granted-by = Granted by { $principal }
folder-grant-revoke = Revoke
folder-grant-cancel = Cancel
folder-grant-audit = Read history
folder-grant-audit-empty = No reads using folder grants
folder-grant-audit-latest = Latest
folder-grant-audit-older = Older
server-folder-access-request = Read-only access to { $path }
thread-details-review-request = Review request from the plan view
