# Split workspace requests

All three operations use the enrolled device bearer on reception's control
origin. Each request has a fresh UUID in `RequestMeta.request_id`. Reception
returns work-owned files through the authenticated bulk origin.

| Desktop action | Public request | Result |
| --- | --- | --- |
| Browse the registered root or a subdirectory | `QueryTarget(WorkQuery.list_files)` with an explicit `DirectoryRef` and `PageRequest` | `QueryResult.files`, containing typed file/directory rows and a continuation |
| Save an existing TeX source | `SaveTexSource` with `ConversationFocus`, `FileRef`, the saved buffer's SHA-256 and the full UTF-8 replacement | `saved_tex_source`, the SHA-256 of the saved bytes |
| Build a saved TeX root | `BuildTex` with `ConversationFocus`, the root `FileRef` and the saved root's SHA-256 | `tex_build`, containing an authenticated PDF reference on success or diagnostics on failure |

## Browse and open

Use `ListFolders` to obtain a registered folder ID. Set
`DirectoryRef.directory` to `root` or a slash-separated relative path. Omit
`RequestMeta.destination_data_id` on `QueryTarget` to resolve the current work
registration. The explicit-folder query can alternatively pin that work
generation. Entries are immediate children sorted by UTF-8 name. The service
skips hidden names, symbolic links and special files. An optional `filter`
matches a case-sensitive basename substring. The page token is bound to the
folder, work data generation, directory, filter and visible listing. On a page conflict, restart
the listing. An explicit `ReadFile` query opens a returned file. Browse and
open require a current folder grant and work file capability.

## Save and build

Set the mutation destination to the **reception** data ID. Supply the thread
ID and the current non-cleared focus revision from its row or the `SetFocus`
result. The explicit file's folder must match that focus. Reception checks
the thread, folder grant and registered generation before forwarding and
checks them again before returning the result. A wrong focus revision is a
conflict. A current focus with a mismatched file owner is denied. A caller
without access to the thread or folder receives `NOT_FOUND`. Explicit browse
and open continue to work for other granted folders after a focus change.
A PDF grant stops working when the focus revision or folder authorization
changes. Build on the control connection can take up to 75 seconds before
reception stops waiting for work.

Save accepts an existing regular `.tex` file and a UTF-8 buffer without NUL
within the unary frame limit. It checks the caller's base digest and replaces
the source atomically. A repeat of the same contents returns the same
digest. On a conflict, keep the edit buffer and read the current file before
retrying. Build uses an explicit saved root and returns fresh PDF bytes via
the existing bulk download route. The PDF is transient. Failed builds return
diagnostics without an output reference. The current byte transfer supports
PDFs up to 1 MiB and the build grant expires in 30 seconds.

## Work owner configuration

Directory browsing uses the existing `read_files` setting on Linux and
Windows work owners. Enable `"tex_editor": true` alongside
`"read_files": true` on a Linux work owner to advertise the Documents
capability for source saves and builds. The owner needs bubblewrap at
`/usr/bin/bwrap` and a system TeX distribution with `latexmk` and pdfLaTeX.
The build runs with a read-only project, private temporary output, no network,
no project latexmk configuration and TeX shell escape disabled. The root's
directory and project root are available for relative includes. Save and build
share a single slot per work owner and return `OVERLOADED` when it is occupied.
