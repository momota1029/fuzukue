# Toryo document rename contract

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

Toryo baseline `d31a05dfa247e8d9a4797a59ee4e8a320fde4766` is an ancestor of
the server integration base `04d875514fd405f2b0e8b8b6b95e42251c28f936`. Both
have the same `crates/toryo-core` tree and lack a document rename call. Apply
the Toryo checkpoint that introduces this document before wiring the server.

## Request and result

Send an authenticated local `owner_command` to the Toryo instance that owns
the registered workspace. Use the current revision from `read_document` and
generate a fresh Toryo request ID for each logical rename.

```json
{
  "op": "owner_command",
  "owner_key": "<owner key>",
  "command": {
    "op": "rename_document",
    "request": "<stable request ID>",
    "workspace": "<Toryo workspace ID>",
    "source": "notes/old.md",
    "destination": "notes/new.md",
    "expected_revision": "<source document revision>"
  }
}
```

Success is `{"type":"document_renamed"}`. The destination then holds the
original file, with the same document revision, and the source path is vacant
at the time of the move. The destination parent must already exist. Registered
workspaces use workspace-relative paths with `/`. The environment document
root uses two absolute paths with the same parent directory. Toryo requires a readable
UTF-8 source document, rejects Git metadata paths and symlink traversal, and
rejects identical path arguments. An occupied destination, including a
directory or dangling symlink, returns `DocumentDestinationExists`. A stale
source returns `DocumentRevisionChanged` when it reaches the revision check.
These failures preserve the source and any existing destination.

Linux uses `renameat2(RENAME_NOREPLACE)`. macOS uses `renamex_np` with
`RENAME_EXCL`. Both track the source device and inode for replay. On a
case-insensitive volume, a case-only change can resolve to the existing
source and be rejected as occupied. Windows uses `MoveFileExW` without
replacement or cross-volume copy flags. The operating system enforces
destination exclusivity even if another process creates the destination
after validation. Unsupported platforms and cross-filesystem moves return
`DocumentRenameUnavailable` where the platform reports that condition.

## Recovery and server integration

Keep the request ID and exact arguments until the operation is resolved.
Replay that owner command against the same Toryo management directory after
connection loss or a Toryo process restart. A replay returns the recorded
terminal result even if subsequent operations reuse either path. A different
command or argument under the same actor and ID returns `RequestConflict`.
Receipts use Toryo's configured request retention, seven days by default,
after which Toryo returns `RequestExpired`.

Toryo records the intent and original file identity before moving a file.
If the process stops before recording the result, replay can confirm the
original file at the destination or resume the exclusive move from the source
after rechecking the revision. If intervening filesystem changes obscure the
original file's location, Toryo returns `DocumentRenameUnconfirmed`. That
error can also indicate a failed journal write after the move. Replay once
the journal is available, then reconcile the workspace if it remains
unconfirmed. Preserve the original request ID during recovery. The revision
check serializes with Toryo document writes. External tools can still change
the source or its parent concurrently, and recovery after abrupt storage
loss is outside this contract.

For the fuzukue-server step, resolve both paths to the same registered Toryo
workspace and store the routing and request arguments before issuing the
command. Use the Toryo result when updating the server's document locator.
On transport failure, recover with the original command before updating that
locator.

## Server protocol

Send `rename_document` with `document_id`, a client-generated `operation_id`,
a workspace-relative `destination`, and the `expected_revision` from
`read_document`. The destination uses the canonical spelling of its parent
folder as listed by Toryo. The workspace is taken from the document's existing
locator. On success, `document_renamed` returns the original `document_id`,
the `operation_id`, the destination `locator`, and the new `display_name`.
`get_document` reads the current locator even if the document has moved again
since that response was recorded.

Retry the same request after a lost connection or a `document_rename_pending`
response, including after a server restart. On `document_rename_unconfirmed`,
retry with the same arguments and operation ID when Toryo is available. If
Toryo still cannot confirm the move, the workspace needs reconciliation. The
server keeps the original locator and reservation in both cases. Listings
return the reserved destination without a document ID until Toryo confirms the
result. Reads and saves by that ID return the pending or unconfirmed status
while its location is unresolved.

## Checkpoint verification

The Linux `toryo-core` suite passed, including collision, source preservation,
lost response and restart recovery. The Windows test code cross-checked for
`x86_64-pc-windows-gnu`. Verification was scoped to `toryo-core`. The workspace
test build stops on the existing Secretaire fixture errors.

## Desktop client

The sidebar action menu on the selected file tab takes a new basename in the
same parent folder.
The client records the operation ID, destination and revision locally before
sending the request. The action offers a retry with those arguments after a
lost response or unconfirmed result. Saving is disabled while the file
location is unresolved, and the tab is reported as protected from inactivity
closing until the rename is resolved. After a success receipt, the client reads
the current locator and updates the existing editor and its saved reference.
View settings and tabs are keyed by the document ID, which stays the same.
Other open windows keep showing the previous name until they load that tab again.

See the [GUI comparison record](../editor-tabs-design.md#ファイル名変更の-gui-比較)
for the English and Japanese capture scenarios and verification results.
