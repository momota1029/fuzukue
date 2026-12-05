# Attachments and inbox for the new stack

## Requested behavior

- Add images and other files by clipboard, window drop, or picker. Show removable pending items, allow image-only messages, and retain sent images across reconnects and restarts.
- Persist an inbox on the server with original name, size, type, time, and thread ownership. List, open, and remove files in the client without displacing the conversation or composer.
- Deliver images as actual image inputs to the conversation model, and provide paths and names for other files. Pass selected inputs to delegated jobs on either host as files in the job area, outside repository results; use native image input where supported.
- Transfer large files in chunks with an explicit size limit. Use Japanese labels where the client localizes.
- Verify using automated tests, headless captures, an isolated stack, a signed-in Codex image turn, delegated WSL and Windows jobs, and a native Windows build. Do not disturb the live stack.

## Design assumptions to verify during implementation

- Reuse the existing v1 file-transfer and image handling patterns where they fit the new protocol. Store payloads outside the repository in server-owned storage, indexed by opaque identifiers; associate messages with their uploaded files.
- A completed upload becomes an inbox item; deleting an item must have explicit, consistent behavior for messages that reference it. Chunk transfers should enforce a bounded per-file size and reject incomplete or oversized uploads.
- A job receives its own copy in its working area; host-specific paths must be generated on the receiving host. Repository change detection must exclude these inputs.
- Existing clients and stored conversations should continue to work when attachment fields are absent.
