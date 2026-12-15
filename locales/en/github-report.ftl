github-report-menu = Report a bug
github-report-connected = Connected as { $login }
github-report-repo = Repository: { $repo }
github-report-preview = Review the title and body below. Sending posts them to GitHub as shown.
github-report-title = Title
github-report-title-prefix = Bug:
github-report-body = Issue body
github-report-send = Send
github-report-sending = Sending…
github-report-sent = Issue created
github-report-browser = Open in browser
github-report-long-body = The draft is too long for a browser link. Copy the missing fields into the GitHub form.
github-report-copy-body = Copy body
github-report-copy-title = Copy title
github-report-disabled = GitHub integration is unavailable on this server.
github-report-loading = Checking GitHub integration…
github-report-offline = The connection was interrupted. If you were sending a report, check GitHub before retrying.
github-report-response-error = GitHub returned an unexpected response.
github-report-account-changed = The connected account changed. Review the new sender before sending again.
github-report-empty = Enter a title and body for the report.
github-report-unknown = Unknown
github-report-template =
    { "**Before posting**" } Remove credentials and private content from the report and any attachments.

    { "##" } What you did

    <!-- Steps and inputs -->

    { "##" } What happened

    <!-- What you saw, including any error message -->

    { "##" } What you expected

    <!-- How it should work -->

    { "##" } Version or revision

    <!-- Version or commit ID displayed in the app -->

    { "##" } Workspace

    <!-- Workspace kind. Omit any private names. -->

    { "##" } Logs or screenshots

    <!-- Add attachments you can share -->

    { "##" } Diagnostics

    - App: { $version }
    - Revision: { $revision }
    - OS: { $os }
    - Protocol: { $protocol }
    - Workspace kind: { $kind }

github-auth-retry = Retry
