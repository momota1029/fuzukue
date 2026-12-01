server-request-error = Couldn’t complete the operation: { $detail }
server-workspace-error = Couldn’t open the workspace: { $detail }
server-test-discovery-error = Couldn’t discover tests: { $detail }
server-git-error = Git operation failed: { $detail }
server-thread-not-found = Thread not found
server-thread-running = This thread is already running
server-message-required = Enter a message
server-too-many-attachments = Too many attachments
server-no-comments = No comments to send
server-codex-exited = Codex app-server exited
source-cards-resolve = Couldn’t resolve the TeX manuscript
source-cards-no-root = No TeX manuscript root found
source-cards-select-root = Select a TeX manuscript root
source-cards-repository = Couldn’t locate the manuscript’s Git worktree
source-cards-locked = The manuscript state is locked
source-cards-invalid-state = The manuscript map and patch are invalid or incomplete
source-cards-base-mismatch = The patch base does not match the confirmed map
source-cards-scan = Couldn’t refresh the source cards
source-cards-storage = Couldn’t access or write the manuscript state
source-cards-not-open = No source cards are open for this manuscript
source-cards-stale = The source cards changed. Load the current generation
source-cards-too-large = A source card response exceeds the size limit
source-cards-invalid-range = The requested source card range is invalid
approval-run-command = Run command: { $command }{ $reason }
approval-change-files = Change files{ $reason }
approval-grant-turn-permissions = Grant permissions for this turn: { $permissions }{ $reason }
approval-codex-mcp-elicitation = MCP request from { $server }: { $message }
approval-codex-unsupported-request = Codex requested { $method }, which this client cannot fulfill.{ $detail }
approval-git-push = Git push · { $source } → { $destination }{ "\u000A" }{ $urls }
approval-worker-write = { $tool } outside touches · { $path }{ "\u000A" }SHA-256: { $hash }{ "\u000A" }{ $diff }
approval-git-push-findings = Git push · { $source } → { $destination }{ "\u000A" }{ $urls }{ "\u000A\u000A" }Recorded privacy findings in commits that are not on a remote yet:{ "\u000A" }{ $findings }
server-privacy-findings-committed = Committed { $commit } with { $count } privacy findings. Check these places before pushing.{ "\u000A" }{ $locations }
approval-worker-tests = Run tests in { $directory }{ "\u000A" }{ $commands }
approval-git-pull = Git pull (fast-forward only) · { $source } → { $destination }{ "\u000A" }{ $urls }
approval-create-issue = Create an issue in { $repo }{ "\u000A\u000A" }{ $title }{ "\u000A\u000A" }{ $body }
approval-mark-issue-ready = Add dot:ready to { $repo }#{ $number }
approval-merge-issue = Merge work for { $repo }#{ $number } “{ $title }”, post the result to GitHub, and close the issue{ "\u000A\u000A" }{ $changes }{ "\u000A\u000A" }{ $summary }
server-inbox-error = Couldn’t save the attachment: { $detail }
server-building-pdf = Building PDF…
server-built-pdf = PDF generated
server-job-cancelled = Stopped
server-review-running = Reviewing…
server-review-superseded = Restarting review for the latest changes
server-review-error = Review failed: { $detail }
server-review-skipped = Review skipped: { $detail }
server-compacting = Compacting…
server-compacted = Session compacted
server-compaction-error = Compaction failed: { $detail }
server-git-pushed = Push complete
server-git-pulled = Pull complete
server-git-committed = Committed · { $detail }
server-plan-done = Completion criteria met
server-plan-waiting = Waiting for your input
server-plan-next = Next: { $detail }
server-plan-updated = Plan updated · { $detail }
server-worker-question = Question from a parallel task
server-front-desk-reply = Reply from front desk
server-default-model = { $detail } default
server-paused = Waiting to resume
server-claude-rate-limit = Claude reached its usage limit
server-rate-window = { $backend } usage for { $window }: { $percent }
server-plan-update-error = Couldn’t update the plan
server-goal-continuation-error = Couldn’t continue the goal
server-plan-review-error = Couldn’t review plan: { $detail }
server-tool-guard-desk = Too many tool calls in this turn. Further Fuzukue tool calls are blocked until the next turn.
server-tool-guard-worker = { $label } was stopped after continuing to call tools past the limit. Its worktree and partial report were kept.
server-front-desk-error = Couldn’t contact front desk: { $detail }
server-front-desk-switch-wait = Front desk: Wait for Claude’s turn to finish before switching partners
server-claude-switch-wait = Wait for Claude’s turn to finish before switching partners
server-partner-switch-wait = Wait for the current turn to finish before switching partners
server-codex-stopped = Codex stopped
server-bounded-edit-failed = I couldn't finish and check this edit after { $attempts } attempt(s). Here is what stopped the work: { $detail }
server-bounded-edit-needs-user = I need your input before I can finish this edit. Here is what is needed: { $detail }
server-thread-save-error = Couldn’t save thread: { $detail }
server-agent-usage-error = Couldn’t load agent usage: { $detail }
server-resume-error = Couldn’t resume: { $detail }
server-auto-approval-error = Automatic approval failed: { $detail }
server-invalid-message = Invalid request: { $detail }
server-codex-error = Codex error: { $detail }
server-full-approval-until = Full approval is on until { $at }{ "\u000A" }Runs without asking: shell commands, file edits, local tools, delegated work, commits and patch integration, including privacy findings (listed again before a push).{ "\u000A" }Still asks: push, publishing and other outside writes, web access, history-destroying Git, administrator installs, server credentials, commands that cannot be checked, and turns driven by outside input. Threads set to ask every time or to plan keep asking.{ "\u000A" }Exception: workers started before automatic approval with approval explicitly set to auto or never keep that setting and may not ask.{ "\u000A" }Command checks only catch honest mistakes and do not isolate work. Edits may continue after an outside message.
server-full-approval-until-disabled = Full approval is on until turned off{ "\u000A" }Runs without asking: shell commands, file edits, local tools, delegated work, commits and patch integration, including privacy findings (listed again before a push).{ "\u000A" }Still asks: push, publishing and other outside writes, web access, history-destroying Git, administrator installs, server credentials, commands that cannot be checked, and turns driven by outside input. Threads set to ask every time or to plan keep asking.{ "\u000A" }Exception: workers started before automatic approval with approval explicitly set to auto or never keep that setting and may not ask.{ "\u000A" }Command checks only catch honest mistakes and do not isolate work. Edits may continue after an outside message.
server-worker-sandbox-unavailable = Bubblewrap process isolation is unavailable for this worker. Work can continue with the CLI’s permission prompts.
server-full-approval-off = The temporary Allow all setting is off.

server-parallel-limit = Parallel limit reached ({ $running } of { $limit } running; this thread's setting: { $setting ->
    [normal] normal
    [economy] economy
   *[full] full
    })
server-usage-hold = Held because { $backend } usage is projected to run out before reset (resets { $reset }; starts sooner if the pace eases)
server-usage-parallel = { $backend } usage is tight, so fewer jobs run at once ({ $running } of { $limit } running)
server-parallel-start-delay = Waiting between job starts ({ $running } of { $limit } running; this thread's setting: { $setting ->
    [normal] normal
    [economy] economy
   *[full] full
    })

server-job-wait-soft-cap = soft cap reached ({ $running }/{ $limit } running{ $unknown ->
    [true] { "; write set unknown" }
   *[false] { "" }
    })
server-job-wait-hard-cap = hard cap reached ({ $running }/{ $limit } running)
server-job-wait-overlap = waiting for { $title } (overlapping { $path })
server-job-wait-overlap-unknown = waiting for { $title } (its write set is unknown)
server-job-wait-load = CPU load { $load }/{ $limit }
server-job-wait-memory = available memory { $available } MiB (minimum { $minimum } MiB)
server-job-wait-draining = server update is draining
server-job-wait-usage-pause = { $backend } usage pause
server-job-wait-usage-resume = { server-job-wait-usage-pause } (resumes { $reset })
server-job-wait-backend = { $backend } backend is initializing
server-job-wait-earlier = waiting for { $title } to start first
server-job-wait-slots = waiting for worker slots to be released
server-job-wait-goal-paused = the goal is paused
server-job-wait-storage = waiting to claim the saved assignment

server-canary-github-unavailable = GitHub actions are unavailable in the canary.
server-canary-action-unavailable = This action is unavailable in the canary.
server-canary-report-unavailable = Bug reports cannot be sent from the canary.
server-canary-git-remote-unavailable = Git remote actions are unavailable in the canary.
server-update-confirm-action = Ask the user and set confirm=true for this update action.
server-git-checkout-changed = The request was made on { $requested }, but the checkout is now on { $current }. Nothing was changed. Check out { $requested } and request it again.
server-update-or-shutdown-busy = A server update or shutdown is in progress. Try again once it finishes.
server-canary-single-listen-address = The canary requires one listen address.
server-canary-loopback-listen-address = The canary listens on 127.0.0.1.
server-canary-ended-after-restart = The canary ended because the server restarted.{ "\u000A" }
server-update-procfs-required = Saving the running server requires Linux procfs.
server-canary-server-shutting-down = The server is shutting down.
server-canary-swap-in-progress = The server is being replaced.
server-canary-source-required = Set the self-update source.
server-canary-positive-duration-required = Specify a positive number of minutes for canary_minutes.
server-canary-isolation-linux-required = Canary file isolation requires Linux.
server-canary-update-in-progress = A server update is in progress.
server-canary-running-not-found = A running canary could not be found.
server-canary-ended = The canary has ended.
server-canary-promotion-in-progress = The canary is being promoted.
server-canary-source-not-found = The self-update source could not be found.
server-canary-source-changed = The source branch or commit changed after the canary was created (candidate { $commit }, current { $head }). Create a new canary.
server-canary-stopped = The canary was stopped.{ "\u000A" }
server-canary-connect-url = Connect to the canary at ws://{ $addr }/ws.{ "\u000A" }
server-canary-chat-login = Chat in the canary may require a separate CLI login or an API key.{ "\u000A" }
server-canary-temp-removed = Removed one canary temporary directory.{ "\u000A" }
server-canary-stopped-with-server = Stopped the canary during server shutdown.{ "\u000A" }
server-canary-swap-cancelled = The server replacement was cancelled.{ "\u000A" }
server-canary-process-stopped = Stopped one canary server.{ "\u000A" }
server-canary-windows-skipped = The canary skips prebuilding and distributing the Windows client.{ "\u000A" }
server-canary-project-independent-required = Set canary_project to a directory separate from the live workspace and update source.
server-canary-project-required = Specify a directory for canary_project.
server-canary-discarded-at-expiry = The canary was discarded automatically at the time limit.{ "\u000A" }
server-canary-process-exited = The canary server exited ({ $status }).
server-canary-expired = The canary reached its time limit.
server-canary-promoting-candidate = Promoting the canary candidate to production.{ "\u000A" }
server-canary-exited-before-health-check = The canary server exited before the health check ({ $status }).
server-canary-health-check-timed-out = The canary health check did not pass in time.
server-canary-free-port-not-found = No free port for the canary was found.
server-canary-landlock-required = Canary file isolation requires Landlock ABI 3 or later.

server-git-agent-guidance = Use git_status and git_diff to show changes. When the user asks for a commit or the agreed changes are complete, use git_commit at meaningful checkpoints with messages that capture the changes. Use git_push only when the user asks. Follow the current turn's permission instructions for branch merges. Outside Allow All, ask the user to approve the branch and cleanup choice before calling merge_branch.
