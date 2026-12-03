# Public split requests

## Conversation turns

Send `Speak` to reception with its data ID, a fresh request ID, a fresh
message ID, and the `expected_focus_revision` from the thread row. Use
revision zero for a thread that has never had focus. Use the returned
revision after clearing focus. Upload attachments with the conversation
variant of `BeginUpload`. After `CommitUpload`, pass each returned
`BytesRef` as a `TargetRef.read_grant`. Reception validates those grants
against the authenticated owner, thread, attachment digest, and size.
The combined attachment limit is 4 MiB.

Reception commits the user message, focus binding, and run before returning
`Receipt.accepted`. The accepted job ID is the message ID. Retry an uncertain
submission with the original request and message IDs and the original
payload. The reply is stored in conversation history. A run can finish after
the user changes focus. Its model input retains the focus from admission.

Get the exact model run with `GetJob`, using the thread and the admitted focus
revision. A running model has revision 1. Send `Stop` with that revision and
the accepted job ID. Reception records the cancellation before signalling the
model process and discards output that arrives after cancellation. A stopped
run remains addressable after changing focus. If reception restarts during a
run, its result is marked `OutcomeUnknown`.

Configure `conversation_model` in the reception JSON with an absolute
`program` path and optional `args`. The executable reads one UTF-8 JSON
object from stdin up to EOF and writes the response as UTF-8 text to stdout.
The JSON includes `thread_id`, `turn_id`, `focus_revision`,
`focus_folder_id`, `focus_directory`, `messages` in conversation order,
and the current prompt's `attachments` with `media_type` and
`bytes_base64`. IDs are arrays of 16 bytes. An unset focus produces null
folder and directory fields. A root focus uses an empty directory string.
The executable runs with an empty environment and a temporary working
directory. The adapter owns its provider configuration and credentials.
A successful reply must fit in 64 KiB.

## Work job details and approvals

Use the current thread and focus revision in `GetJob` and
`ReadLog.conversation`. Use the attempt ID and stream from `JobSnapshot.log_ends`
and specify a range of committed log bytes. Download the returned `BytesRef`
through reception's bulk endpoint. Changing focus invalidates earlier log
requests and download handles. Disposition of the underlying work job stays
with the work owner.

Use `GetApproval` on an approval ID and send its fingerprint and policy revision
with `ResolveApproval`. Allow grants one use. Reception delivers the decision to
the work owner recorded on the approval, even when focus has moved elsewhere.
A retry with the same request ID resumes any outstanding delivery. Once work
confirms its durable decision, reception acknowledges the request and closes
the outbox entry.

## Work library

Use the Library in the desktop View menu to find decks and cards in the
selected work folder. `SearchLibrary` returns folder-scoped deck and card
records. An empty query lists decks. A deck filter lists that deck's cards.
Use the returned offset to page over the current results. If the corpus
changes, start the search again. `SelectLibraryDeck` resolves a result's
directory to its current title, summary and kind so the desktop can show
the selection before opening it. All three methods are read-only.

Send `OpenLibraryRecord` with the selected work folder ID and a folder-relative
deck directory. Use the directory root variant for a deck at the work root.
The optional card path and ID travel together. The owner checks that the path
belongs to a configured card directory and still contains the requested ID.
The result includes the record's file path, which is the base for relative
links.

Reception authenticates the device, resolves its current grant and the
registered work owner, and rechecks authorization before returning the result.
An inaccessible folder returns `NotFound`. The work link pins the work data
generation and checks the delegated principal and folder scope. Library reads
require the owner's Files capability. The desktop keeps the selected deck and
the opened record as local view state.

## Focus-scoped file reads

Send `ReadFocusedFile` with the conversation ID, its current focus revision,
and a path relative to its focused directory. If the request includes a
destination data ID, use the focused work server's data ID. A stale focus
revision returns `Conflict`, a mismatched destination returns
`GenerationMismatch`, and a caller without access to the conversation
receives `NotFound`. Download the returned file handle through reception's
bulk listener. A focus change invalidates the handle.

## Client update delivery

Set `updates` in reception's JSON configuration. Each entry has a `name`,
`manifest_directory`, `artifact_directory`, and `public_key`. The manifest
directory contains the signed split distribution's `manifest.json` and
`manifest.sig`. The public key file contains the lowercase hexadecimal
Ed25519 verification key. Pin a distinct verification key for each channel
in reception and the clients. Reception verifies the manifest and stages
copies of the client artifacts at startup.

Unpaired clients use HTTPS with HTTP/2. Fetch
`/updates/v1/<channel>/manifest.json` and
`/updates/v1/<channel>/manifest.sig` from reception's control listener.
Verify the signature over the exact manifest bytes with the selected
channel's pin. Select the signed client artifact for the platform and fetch
`/updates/v1/<channel>/<release_id>/<artifact.name>` from the bulk listener.
Check the signed size and SHA-256 before passing the file to the platform
installer. The manifest uses profile `distribution` and schema 3. The
Windows target is `x86_64-pc-windows-msvc` and the Android target is
`android`. Reception serves the configured release for each channel.

## Integration with conversation feeds

The three-process fixture in `split_local` uses generated TLS material,
two temporary work roots, a stand-in model, and separate test update keys.
It checks both work owners' decisions and the reception and work job
paths. The fixture verifies signed Windows and Android payload bytes over
the bulk listener.

Reception publishes `Speak` lifecycle changes as `TurnUpdate` deltas on
the conversation's History feed, alongside the user and assistant messages.
A History reset includes the active reception model turn, if any. A valid
cursor can replay the durable terminal event for completion, cancellation,
failure, or interruption. The work owner's Activity feed continues to
track work turns at the selected focus.

The Jobs feed publishes `LogAdvanced` deltas and includes committed log
ends in its snapshots. The feed and `GetJob` use the same attempt ID as
`ReadLog`, through `store::work::logs::log_attempt_id`. Log writes advance
the feed cursor while preserving the state revision used by `Stop` and
`Cancel`.

## Workspace files and TeX

[Workspace request contract](workspace-requests.md) covers directory
browsing, focus-bound source saves and scoped TeX builds.

## GitHub account and reports

Reception can enable a shared account with the optional `github` object in its
public launch configuration. Set `user_id` to the registered reception user's
16-byte ID, `credential_directory` to an absolute directory outside the front
database and all project checkouts, and `oauth_client_id` to a device-flow
client ID. The optional `oauth_scope` is `public_repo` (default) or `repo`.
Set `report_repo` to an allowed `owner/repo` to enable reports. Reception stores
the credential separately from the database, in a file named for the database
and user. Pairing another user grants no access to the account. Deployment has
to configure the split account explicitly and the user has to connect it
through split reception.

Use the authenticated control lane and the `/rpc/v1/client/` prefix:

| Method | First request | After explicit user confirmation |
| --- | --- | --- |
| `GitHubStatus` | Send `Empty`. Read `GitHubAccount` for the state, login if connected, and configured report repository. | Poll this method while connecting and refresh after reconnecting to reception. |
| `GitHubConnect` | Send `GitHubAccountChange` with no decision. | Send the returned approval ID and `Allow` to `GitHubConnect`. Show the verification URI, user code and expiry from the pending account result. The user completes authorization in the browser. |
| `GitHubDisconnect` | Send `GitHubAccountChange` with no decision. Show the connected login from the approval if present. | Send the returned approval ID and `Allow` to `GitHubDisconnect`. The account result is disconnected. A pending device flow is canceled. For account switching, confirm the subsequent Connect separately. |
| `GitHubSubmit` | Send a `GitHubSubmit.draft` with the repo and login from Status and the user's exact title and body. Show the canonical repo and login from the approval alongside that draft. | Send `GitHubSubmit.decision` with the returned approval ID and `Allow`. Show the issue URL from `GitHubSubmitted`. Prepare again if the user edits the draft. |

The first request for each mutation returns `GitHubApproval`. Keep the existing
explicit Connect, Disconnect and Submit user actions. Send `Allow` only after
the user has approved the matching prompt, or send `Deny` to dismiss it
(`Ack`). These confirmations travel on their original GitHub method. Supply
the current destination data ID and a fresh request ID for each new step.
Confirmation IDs expire after three minutes and are bound to the method and
the device credential that requested them. Account changes invalidate pending
approvals. A different paired device of the same user can read the account
state. The initiating device alone receives the challenge. Use polling for
account changes, a generic account icon, and the client's workspace context to
choose the report template.

An unconfigured account or an unauthorized user receives `NotFound`.
`Conflict` means the account or pending action changed, so refresh Status
before offering a new confirmation. Retry a missing confirmation response with
the same approval ID and choice. Reception retains up to 32 completed decision
results for three minutes in the current process. A restarted reception rejects
the old approval. If the Submit response was lost and the original outcome
cannot be recovered, or Submit returns `OutcomeUnknown`, show an indeterminate
outcome and ask the user to check the target repository before offering a new
submission.

The GitHub operations use request tags 34–37 and result tags 19–21. Submit
accepts a nonblank title up to 1,024 UTF-8 bytes and a nonblank body up to
65,536 UTF-8 bytes.
