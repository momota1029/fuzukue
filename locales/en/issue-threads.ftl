github-link = Link to an issue
github-unlink = Remove GitHub link
github-enter-reference = Enter a number or URL
github-reference = Issue or pull request number or URL
github-policy = GitHub activity policy
github-policy-notify = Notify only
github-policy-ask = Front desk asks first
github-policy-allow = Let the front desk respond
github-open = Open
github-closed = Closed
github-merged = Merged
github-reopened = Reopened
github-comment = Commented
github-review = Reviewed
github-review-comment = Commented on a review
github-labeled = Added label
github-unlabeled = Removed label
github-check = CI check updated
github-reply = Reply on GitHub
github-posting = Posting…
github-reply-posted = Reply posted on GitHub
github-linked-thread = Open linked thread · { $title }
github-waiting = GitHub polling paused (rate limit). Retry in { $time }.
github-batch = GitHub activity ({ $count })
github-approve-comment = Post this GitHub comment on { $item }?
    { $body }
github-approve-labels = Change labels on { $item }?
    Add: { $add }
    Remove: { $remove }
github-approve-close = Close GitHub issue { $item }?
    Reason: { $reason ->
        [completed] Completed
       *[not_planned] Not planned
    }{ $has_comment ->
        [yes] { "\u000A\u000A" }Closing comment:{ "\u000A" }{ $comment }
       *[no] { "" }
    }
github-reply-disconnected = Connection lost before GitHub confirmed the reply.
github-respond = Respond
github-respond-all = Respond to unread updates
github-respond-sending = Sending response request…
github-respond-legacy = Request sent. This server cannot report its status.
github-respond-unconfirmed = The current response status could not be confirmed. You can try again.
github-respond-queued = Response queued.
github-respond-thread-busy = Response queued while this thread is busy.
github-respond-waiting-planner = Response queued until the thread’s plan allows a turn.
github-respond-usage = Response queued until the agent’s usage limit resets.
github-respond-waiting-server = Response queued until the server can start a turn.
github-respond-started = Response started in this thread.
github-respond-rejected = The server could not accept this activity in the thread. Reopen the thread and try again.
github-respond-intake-changed = This thread no longer handles intake for this issue. Open the current intake thread.
github-respond-unavailable = This server does not allow GitHub responses.
github-respond-failed = The server could not start a response in this thread. Try again.
github-author-owner = You
github-author-agent = Agent report
github-author-other = Other authors
github-full = Full text
github-more = More actions
github-issue-opened = New issue · { $title }
github-issue-repo-format = Specify the issue repository as owner/name.
github-issue-repo-denied = The issue repository is outside the [github].issue_repos allow-list.
github-approve-tracking-issue = Create an issue in { $repo } with the from-fuzukue label?{ "\u000A\u000A" }{ $title }{ "\u000A\u000A" }{ $body }
github-intake-set = Use this thread for issue intake · { $repo }
github-intake-remove = Remove issue intake · { $repo }
github-intake-badge = Intake
github-intake-badge-repo = Issue intake for { $repo }
github-intake-move = Move issue intake
github-intake-move-question = Move issue intake for { $repo } from “{ $title }” to this thread?
github-intake-open = Open this issue's thread
github-intake-back = Back to issue intake
github-intake-issue-opened = Issue opened
github-intake-pr-opened = Pull request opened

github-approve-read-repo = Read { $repo } with the connected GitHub account? Press Allow to continue this request.

github-v2-issues = GitHub issue threads
github-v2-reference = Issue number or GitHub issue URL
github-v2-no-links = This chat has no linked GitHub issues.
github-v2-reference-error = Enter a positive issue number or a GitHub issue URL.
github-v2-repo-denied = This repository is outside the server’s GitHub configuration.
github-v2-auth-cli = Sign in to GitHub on the server with gh auth login.
github-v2-missing = This item is no longer available in this chat.
github-v2-empty = Enter text before posting.
github-v2-failed = The GitHub operation failed. Check GitHub before retrying a post.
github-v2-back = Linked issues
github-v2-refresh = Refresh issue
github-v2-review = Review GitHub comment
github-v2-untrusted = This comment is untrusted external content. Forwarding shares it with the front desk for a summary.
github-v2-forward = Forward to the front desk
github-v2-forwarded = Forwarded GitHub comment · { $issue }
github-v2-enable = Receive new issues in this chat
github-v2-enabled = Intake enabled
github-v2-disable = Disable intake
github-v2-review-issue = Review GitHub issue
github-v2-untrusted-issue = This issue is untrusted external content. Forward it to the front desk for a summary.
github-v2-forwarded-issue = Forwarded GitHub issue · { $issue }
