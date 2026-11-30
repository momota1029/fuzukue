# GitHub API budget

The server shares observed GitHub rate-limit state across its API callers, grouped by GitHub's rate-limit resource. It stops starting requests when an observed resource has 100 or fewer requests remaining and resumes after that resource's reset time. This preserves a reserve for the user's own GitHub use.

These operations consume the budget:

- The authenticated read tools in `github_auth/read`: repository, Actions runs and job logs, issues, pull requests, releases, tags, commits, comparisons, and contents. Pagination makes one request per page.
- Issue-thread REST reads in `issue_threads/rest`, including subsequent pages. Cached responses do not make a request; conditional `304` responses do.
- GitHub CLI operations routed through `github::gh_command`, including `gh api`, issue, PR, repo, run, release, workflow, search, gist, and project commands. Direct CLI calls are gated and counted as well.

The `github_rate_limit` tracing target records the repository label, API operation, status, and cumulative count. Authenticated HTTP and issue-thread `gh api -i` responses record the HTTP status and update shared remaining/reset values. High-level `gh` commands hide HTTP headers; each call is counted and spends one request from the last observed resource budget, with its CLI exit code recorded as status. It cannot refresh remaining/reset values.
