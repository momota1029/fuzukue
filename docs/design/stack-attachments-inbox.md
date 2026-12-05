# Attachments and inbox for the new stack

## Requested behavior

- Add images and other files by clipboard, window drop, or picker. Show removable pending items, allow image-only messages, and retain sent images across reconnects and restarts.
- Persist an inbox on the server with original name, size, type, time, and thread ownership. List, open, and remove files in the client without displacing the conversation or composer.
- Deliver images as actual image inputs to the conversation model, and provide paths and names for other files. Pass selected inputs to delegated jobs on either host as files in the job area, outside repository results; use native image input where supported.
- Transfer large files in chunks with an explicit size limit. Use Japanese labels where the client localizes.
- Verify using automated tests, headless captures, an isolated stack, a signed-in Codex image turn, delegated WSL and Windows jobs, and a native Windows build. Do not disturb the live stack.

## Design assumptions to verify during implementation

- Reuse the existing v1 file-transfer and image handling patterns where they fit the new protocol. Store payloads outside the repository in server-owned storage, indexed by opaque identifiers; associate messages with their uploaded files.
- A completed upload appears in the thread inbox immediately. Removing a composer chip detaches it from the draft. Removing an inbox entry deletes its payload if it has never been sent. A sent message keeps its attachment when the inbox entry is removed.
- The client streams files up to 50 MiB in 384 KiB raw chunks. Each message can reference up to eight files. An unfinished upload disappears when its connection closes.
- The desk sends PNG, JPEG, GIF, and WebP as native image inputs. Codex uses `localImage` and Claude Code uses streaming image blocks up to 5 MiB. The desk also receives absolute paths and original names so it can inspect files with its native read-only tools. The client decodes bounded thumbnails.
- Delegation forwards the files from the current message to each worker selected for that turn. Toryo stages the chunks over its authenticated local agent route, then pins a host-local copy in the job directory alongside its working tree. The native adapters receive the local paths. Codex uses `localImage`; Claude Code uses its streaming image blocks for supported images up to 5 MiB.
- The protocol defaults missing attachment fields to empty. The conversation database gains a version-7 migration for attachment metadata. The payload directory lives in the fuzukue-server home beside the database.

## Existing implementation points

- The v1 client implements file drop and transfers in `crates/fuzukue/src/attachment_drop.rs` and clipboard attachment handling in `clipboard_attach.rs`. Its protocol defines an eight-item limit, a 4 MiB preview limit, and a 50 MiB model attachment limit; those are existing v1 limits, not yet limits for the new stack.
- The new client is the `fuzukue-client` binary under `crates/fuzukue/src/client`. The new server protocol is line-delimited JSON and the server caps an individual request line at 1 MiB, so file content needs multiple bounded requests or another framed transfer.
- The desk currently builds a Codex `turn/start` input containing text alone in `crates/fuzukue-server/src/desk/codex.rs`. Supplying a filename in text alone would not satisfy image input.
- If an upload is interrupted, the client reports the failure and the user can select the file again. Toryo accepts identical repeated chunks during job submission retries and releases the staging copy when it has pinned the job's copy.

## Dogfood rollout

Follow [the Windows and WSL rollout guide](../dogfood-windows-wsl.md#初回セットアップとバイナリ更新). Build and stage the Windows binaries and the WSL Toryo binaries from the same revision. Once active work has finished, stop the stack, back up the conversation database and its attachment directory if present, replace the WSL binaries, and start with the staged Windows binaries. Keep the existing home and workspace routes so the SQLite migration runs in place and Toryo job references still resolve. A rollback to an older server requires restoring the database backup alongside the previous binaries.

## Local regression checks

Run `crates/fuzukue-server/tests/resident_desk.py` with the built server binary to exercise the real wire protocol, including native image inputs, a multi-chunk file, restart, and inbox removal. A second argument selects the PNG output directory and runs the attachment scenario in `scripts/shot.sh`. The capture uses a temporary server home and checks the clipboard, window drop, image-only send, and inbox. Use a disposable stack on Windows to check the OS clipboard, drag and drop, and file-picker dialog.
