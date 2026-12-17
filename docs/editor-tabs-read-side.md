# File read interface

The server's `list_files` request takes a configured `toryo_id` and a workspace-relative directory (the empty string selects the root). The selected Toryo's configured project workspace owns the listing. Each regular file receives a persistent server document ID; directories have no document ID. The ID is the same one used by document registration and editor tabs. Symbolic links are omitted.

Use `read_document` for UTF-8 text. Its content revision is the SHA-256 revision used by conditional document writes, and the 256 KiB text limit (64 KiB with older peers) applies.

Use `read_file_chunk` for PDF, PNG, JPEG, GIF and WebP files. The request supplies a document ID and byte offset. The response contains the total size, media type, byte offset, base64 data (at most 384 KiB decoded), and SHA-256 revision of the entire file. Files up to 50 MiB are supported. Compare the revision and size across chunks and restart a read if either changes.

A dedicated `watch_file` connection takes a document ID and the revision already displayed by the client. It polls at one-second intervals and emits `file_changed` when the observed revision changes. A null revision means that the file could not be read, including deletion or temporary Toryo unavailability; the client should retry the read and preserve any unsaved text. Closing the connection stops watching. Polling can coalesce intermediate changes.

The Linux fixture exercises the same stdio bridge used inside WSL. Native Windows named-pipe and Windows-to-WSL execution still require validation on a Windows host; this Linux environment cannot establish those routes.
