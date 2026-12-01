chat-agent-default-model = Agent default{ STATUS_SEPARATOR() }{ $backend }{ STATUS_SEPARATOR() }{ $model }
chat-agents = Agents
chat-allow = Allow
chat-applied-cards-changed = Applied (cards changed: { $cards })
chat-apply-findings-in-a-separate-thread = Apply findings in a separate thread
chat-apply-in-a-separate-thread = Apply in a separate thread
chat-applying-comments = Applying { $count ->
    [one] { $count } comment
   *[other] { $count } comments
    } in a separate thread
chat-approve-edits-automatically = Accept edits
chat-permission-auto = Auto
chat-permission-allow-all = Allow all
chat-permission-inherit = Use workspace default
chat-permission-workspace-default = Workspace default
chat-permission-help = Applies to the next front desk and worker turns. External writes and destructive operations still require approval. Worker isolation depends on the CLI and host.
chat-permission-codex-help = Applies to the next front desk and worker turns. In Codex Auto, you still review sandbox escapes and network access.
chat-approval-waiting = Awaiting approval
chat-approval-in-dock = Awaiting approval
chat-question-in-dock = Question (answer above the message box)
chat-approval-details = Command or tool details
chat-approval-shell-once = This request can only be approved once here. Saved shell rules are available for commands the server can check.
chat-remember-shell = Always allow this command
chat-ask-every-time = Ask
chat-attach-files = Attach files
chat-attachment-retry = Retry
chat-attachment-transfer-interrupted = Upload interrupted
chat-attachment-preview-too-large = Saved in the inbox{ STATUS_SEPARATOR() }Too large to preview
chat-attachment-too-large-for-model = Saved in the inbox{ STATUS_SEPARATOR() }Too large to send
chat-attached-deck = Attached to { $kind } “{ $title }”
chat-automatic-review = Automatic review
chat-automatically-allowed = Automatically allowed
chat-auto-approved-count = { $count } automatically allowed
chat-automatically-declined = Automatically declined
chat-approval-pending = Awaiting approval…
chat-backend-model-and-reasoning-effort = Backend, model and reasoning effort
chat-cannot-open-the-file-picker = Couldn’t open the file picker: { $err }
chat-cannot-read-clipboard-image = Couldn’t read the clipboard image
chat-cannot-send-attachments = Couldn’t send attachments
chat-change-recipient = Change recipient
chat-choose-a-regular-file = Choose a regular file
chat-choose-attachments = Choose attachments
chat-attach-folder = Attach a folder
chat-folder-read-only = { $name }{ STATUS_SEPARATOR() }Read-only folder, no copy
chat-folder-copied = { $name }{ STATUS_SEPARATOR() }Copied folder
chat-folder-copy-preview = { $name }{ STATUS_SEPARATOR() }{ $size }, { $count } items
chat-folder-copy = Copy to server
chat-folder-copy-progress = { $name }{ STATUS_SEPARATOR() }Copying { $completed } / { $count } items
chat-folder-copy-exclusions = Skips links, Git metadata, build folders, and common credential files
chat-folder-copy-limit = Folder copy limit is 256 MiB, 10,000 items, and 64 levels
chat-folder-changed = The attachment changed while it was being prepared
chat-folder-invalid-name = The folder contains a name that cannot be copied
chat-folder-excluded = This folder is excluded from copying
chat-folder-needs-server-update = Update the server to attach a folder
chat-claude-cli-default = Claude CLI default
chat-cli-default = CLI default
chat-cli-default-chat = CLI default
chat-collapse = Collapse
chat-connect-to-a-server-that-supports-attachments = Connect to a server that supports attachments
chat-connection-lost-select-the-attachment-again = Connection lost. Select the attachment again.
chat-context = Context { $used } / { $limit_label }
chat-context-usage = Context usage
chat-default = Default
chat-default-advisor = Default advisor
chat-default-cli-model = Default CLI model
chat-default-model = Default model
chat-default-worker = Default worker
chat-deny = Deny
chat-done = Done
chat-elapsed-minutes-seconds = { $minutes }m { $seconds }s
chat-elapsed-seconds = { $seconds }s
chat-ended = Ended
chat-enter-a-message = Enter a message
chat-expand = Expand
chat-extra-high = Extra high
chat-failed = Failed
chat-failure-details = Failure details
chat-worker-recovery = The server stopped before the worker finished.
chat-fallback-advisor-same-backend = Fallback advisor (same backend)
chat-fallback-default-worker = Fallback default worker
chat-fallback-model = Fallback model
chat-fallback-progress-summary = Fallback progress summary
chat-final-report = Final report
chat-worker-messages = Worker messages
chat-high = High
chat-input-output-tokens = { $input_tokens } input{ STATUS_SEPARATOR() }{ $output_tokens } output tokens
chat-jump-to-latest = Jump to latest
chat-loading-attachment = { $name }{ STATUS_SEPARATOR() }Loading
chat-low = Low
chat-math = Math
chat-maximum = Maximum
chat-medium = Medium
chat-model-and-reasoning-effort-apply-next-turn = Model and reasoning effort. Apply next turn
chat-model-applies-next-turn = Model. Applies next turn
chat-no-fallback-model = No fallback model
chat-no-output = No output
chat-tool-details-loading = Loading full tool details…
chat-tool-details-unavailable = Full tool details are unavailable.
chat-no-usage-data-yet = No usage data yet
chat-none = None
chat-paper = Paper
chat-plan-only = Plan only
chat-planner = Planner
chat-plan-updated = Plan updated
chat-plan-updated-count = Plan updated ({ $count } times)
chat-plan-update-timeout = Plan update timed out (will retry on the next update)
chat-plan-update-timeout-count = Plan update timed out (will retry on the next update) ({ $count } times)
chat-plan-update-failed = Plan update failed (will retry on the next update)
chat-plan-update-failed-count = Plan update failed (will retry on the next update) ({ $count } times)
chat-plan-update-rejected = Plan update rejected (invalid output format)
chat-plan-update-rejected-count = Plan update rejected (invalid output format) ({ $count } times)
chat-goal-continuation-timeout = Goal continuation timed out
chat-goal-continuation-timeout-count = Goal continuation timed out ({ $count } times)
chat-goal-continuation-failed = Couldn’t continue the goal
chat-goal-continuation-failed-count = Couldn’t continue the goal ({ $count } times)
chat-progress-summary-model = Progress summary model
chat-reasoning-effort = Reasoning effort
chat-reasoning-effort-applies-next-turn = Reasoning effort. Applies next turn
chat-remove-attachment = Remove attachment
chat-remove-named-attachment = Remove { $name }
chat-research = Research
chat-resume-now = Resume now
chat-tool-running = Running
chat-tool-state-running = Running { $name }…
chat-save-as-draft = Save as draft
chat-save-findings-as-a-draft = Save findings as a draft
chat-saving = Saving…
chat-selected-recipient = Selected recipient
chat-type-a-message = Type a message
chat-send-held-for-update = Your message will be held until the update finishes
chat-send = Send
chat-send-ctrl-enter = Send (Ctrl+Enter)
chat-send-cmd-enter = Send (Command+Enter)
chat-send-to-this-worker = Send to this task
chat-stop = Stop
chat-stop-reply = Stop reply
chat-stop-thread = Stop thread
chat-stop-waiting = Stop waiting
chat-stop-worker = Stop worker "{ $title }"
chat-thinking = Thinking…
chat-consulting = Consulting…
chat-to-advisor = To advisor
chat-to-worker = To parallel task
chat-toggle-details = { $action } { $label }
chat-tool-calls = { $calls ->
    [one] { $calls } tool call
   *[other] { $calls } tool calls
    }
chat-undo = { " " }(Undo)
chat-usage-model = Model: { $model }
chat-usage-cost = Cost: ${ $cost }
chat-unknown-model = Unknown model
chat-unspecified = Unspecified
chat-up-to-attachments-per-message = Up to { $max_attachments } attachments per message
chat-unsupported-clipboard-image = This clipboard image format isn’t supported
chat-usage-turns = Reasoning: { $effort }{ STATUS_SEPARATOR() }{ $turns ->
    [one] { $turn_count } turn
   *[other] { $turn_count } turns
    }
chat-use-defaults = Use defaults
chat-use-shared-settings = Use shared settings
chat-waiting = Waiting
chat-worker = Parallel task
chat-working = Working
chat-writing = Writing…
chat-review-writing = Writing
chat-save-memo = Save as memo
chat-memo-saved = Saved as memo
chat-copy-message = Copy message
chat-copy-code = Copy
chat-code-copied = Copied
chat-quote-reply = Quote reply
chat-worker-tools = { $worker }: { $calls ->
    [one] { $calls } tool call
   *[other] { $calls } tool calls
    }{ STATUS_SEPARATOR() }{ $status }
chat-loading-older = Loading earlier messages…
chat-loading-newer = Loading newer messages…
chat-start-of-thread = Start of thread
chat-earlier-worker-tools = { $calls ->
    [one] { $calls } earlier tool call
   *[other] { $calls } earlier tool calls
    }
chat-tool-group-status = { $label }{ STATUS_SEPARATOR() }{ $status }
chat-tool-group-error = { $label }{ STATUS_SEPARATOR() }Errors
chat-rewrite = Rewrite
chat-decided-approvals = Approval decisions ({ $count })
chat-status-working = Working…
chat-status-waiting = Waiting…
chat-status-count = { $count } { $count ->
    [one] job
   *[other] jobs
    }
chat-status-workers = { $count } { $count ->
    [one] worker
   *[other] workers
    }
chat-status-details = { $status } Show details
chat-activity-details = Details
chat-activity-send = Send
chat-activity-full-message = Full message
chat-job-list = Jobs
chat-job-name = Display name
chat-job-rename = Rename
chat-job-dismiss = Remove from list
chat-job-save = Save name
chat-job-cancel = Cancel
chat-job-name-help = Up to { $columns } display columns. A longer name is shortened in the list and kept in details.
chat-job-copy-id = Copy ID
chat-job-open-report = Open report
chat-job-default = Default
chat-job-model = Model ({ $value })
chat-job-effort = Effort ({ $value })
chat-job-tier = Tier ({ $value })
chat-job-backend = Backend ({ $value })
chat-job-tool-count = { $count ->
    [one] { $count } tool call
   *[other] { $count } tool calls
    }
chat-activity-last = Latest activity: { $activity }
chat-activity-elapsed = Elapsed: { $elapsed }
chat-attachment-enlarge = Enlarge { $name }
chat-tool-image = Tool image
chat-activity-working = Working
chat-activity-background-commands =
    { $count ->
        [one] { $count } command running
       *[other] { $count } commands running
    }
chat-activity-command = Command
chat-activity-command-running = Running
chat-activity-command-completed = Completed
chat-activity-command-failed = Failed
chat-activity-command-stopped = Stopped
chat-activity-waiting = Waiting
chat-wait-usage = Usage limit
chat-wait-usage-resume = Usage limit (resumes in { $remaining })
chat-wait-update-check = Preparing the server update
chat-wait-update-build = Building the server update
chat-wait-update-test = Testing the server update
chat-wait-update-shot = Checking the server update UI
chat-wait-update-publish = Publishing the server update
chat-wait-update-wait = Waiting to switch servers
chat-wait-update-swap = Switching servers
chat-wait-update-canary = Server update preview awaiting approval
chat-wait-worker = Worker completion
chat-wait-test = Test completion
chat-wait-build = Build completion
chat-wait-queued-turn = Next front desk turn
chat-wait-queued-count = { $count } queued
chat-wait-goal = Next goal step
chat-goal-verification = Done{ STATUS_SEPARATOR() }please check ({ $reason })
chat-goal-paused = Paused
chat-wait-watch = Next watch event

## Composer commands

command-compact = Compact the conversation context
command-clear = Start a fresh session in this thread
command-new = Create a new thread
command-model = Show or set the conversation model
command-effort = Show or set the reasoning effort
command-escalate = Use the escalation model for one reply
command-escalation-unavailable = Could not use the escalation model. { $detail }
chat-escalated-reply = Escalated ({ $model })
chat-use-workspace-model = Use the workspace model and effort
command-archive = Archive this thread
command-pin = Pin this thread
command-goal = Show the current plan or revise it
command-pace = Show or set the goal’s parallel job limit
command-join = Rejoin a segmented thread record into one file
command-joined = Joined the thread record into one file.
command-split-done = Split the thread record into { $segments } sealed sections. The latest file is { $bytes } bytes and contains { $overrides } overrides.
command-split-eligible = This thread can be split. Back it up before running /split.
command-not-segmented = This thread record is already a single file.
command-stop = Interrupt the current turn
command-help = List the available commands
command-unknown = Unsupported command. Use /help to see the list.
command-busy = Commands are unavailable during a turn. Use /stop to interrupt it.
command-unavailable = This command is unavailable for the current backend.
command-usage = Usage: { $usage }
command-queued = Compaction queued.
command-cleared = New session
command-archived = Thread archived.
command-pinned = Thread pinned.
command-stopped = Interrupt requested.
command-idle = No turn is running.
command-default = Default
command-value = { $command } — { $value }
command-no-goal = This thread has no plan.
command-plan = Goal: { $goal }
    Completion criteria: { $condition }
    Next: { $next }
command-failed = { $command } failed — { $detail }
command-compacted = Conversation context compacted.
command-compacted-counts = Conversation context compacted ({ $before } → { $after } tokens)
command-context-high = Context usage is above { $percent }%. Use /compact to reduce it.
command-codex-rollover-review = This conversation has grown long. At the next chapter break, save the decisions and open questions in your chapter notes. Then use /compact to shorten the conversation.
chat-wait-compacting = Compacting…
chat-question-other = Other
chat-question-include-optional = Include this optional field
chat-question-text-placeholder = Type your answer
chat-question-send = Send
chat-question-dismiss = Dismiss
chat-question-answered = Answered: { $answers }
chat-question-dismissed = Question dismissed
chat-question-cancelled = Question cancelled

chat-compact-unsupported = Compaction requires a saved session and server support.
chat-compact-busy = Compaction is unavailable while the session is busy or paused.
chat-compact-running = Compaction is in progress.
chat-compact-send-failed = Could not send the compaction request.
chat-quota-five-hours = 5 hours
chat-quota-seven-days = 7 days
chat-quota-monday = Mon
chat-quota-tuesday = Tue
chat-quota-wednesday = Wed
chat-quota-thursday = Thu
chat-quota-friday = Fri
chat-quota-saturday = Sat
chat-quota-sunday = Sun
chat-quota-time-weekday = { $time } ({ $weekday })
chat-quota-resets-at = Resets at { $time }
chat-quota-no-reset = Reset time unavailable
chat-quota-no-pace = Pace unavailable
chat-quota-no-pace-headline = { $quota } needs more usage data for a forecast
chat-quota-percent = { $percent }% used
chat-quota-approximate = Approximate (since last reset): { $headline }
chat-quota-on-track = On track until the next reset at { $time }
chat-quota-at-limit = Paused. { $quota } has reached its limit
chat-quota-critical = High risk. { $quota } may run out in { $time }
chat-quota-caution = Caution. { $quota } may run out in { $time }

upload-git-inbox-path = Inbox attachments cannot be committed: { $path }
upload-git-inbox-staged = An inbox attachment is already staged. Specify paths outside the inbox.
upload-git-large-staged = A large file is already staged. Specify the paths to commit.
upload-disk-full = Cannot save the attachment: insufficient disk space.
upload-disk-reserve = Cannot save the attachment: insufficient disk space (16 MiB is reserved).
upload-retry-invalid = Invalid attachment retry key.
upload-retry-mismatch = Attachment retry information does not match.
upload-bib-read-error = Cannot read { $path }
upload-model-too-large = { $path } is saved in the inbox, but exceeds the 50 MiB limit for sending attachments to a model.
upload-read-too-large = { $path } is saved on disk, but is too large to read here ({ $limit } MiB limit).
