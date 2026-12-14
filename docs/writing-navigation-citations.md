# Remote writing queries

Both capabilities require protocol v3. The client and server must both offer
the requested capability in `Hello`. The Dev relay forwards this connection
unchanged. The server resolves the opaque `document` ID under the usual
document and rename rules, then negotiates again with the owning Toryo.
The authenticated agent call replaces `document` with the stored locator's
`workspace` and `relative_path`. A query never selects a host or supplies a
filesystem root.

Both `IMPLEMENTED` flags are initially false, so both names are absent from
the default offers. The editor uses the document watch connection's negotiated
capabilities to show commands and checks again on the sending connection.
The hooks currently send nothing and leave selections and drafts untouched.
The server returns `unsupported_capability` before document resolution for an
unnegotiated request. A host missing the capability also causes
`unsupported_capability` before the bridge sends an agent call.
The host stubs return `NotImplemented`, mapped to
`not_implemented` if reached through a negotiated connection. Other failures use
the ordinary `error` reply. No query edits a file.

## Messages

One JSON request and one reply per query. The tags are `op` and `type`.
A trailing `?` means the field may be omitted.

| Capability | Request | Success reply |
| --- | --- | --- |
| `synctex_navigation` | `locate_pdf {document, pdf_revision, page, x, y}` | `pdf_source_location {file, line, column?, card?: {id, part}, stale}` |
| `synctex_navigation` | `locate_source_in_pdf {document, pdf_revision, file, line, column?}` | `source_pdf_location {page, x, y, width?, height?, stale}` |
| `citations` | `search_citations {document, query, limit}` | `citation_matches {matches: [{key, title, authors, year, bib_file, span}]}` |
| `citations` | `check_citations {document}` | `citation_diagnostics {undefined: [{key, file, range}], unused: [{key, bib_file, range}]}` |

For both navigation directions, `document` identifies the displayed PDF.
Ctrl-click (Command-click on macOS) prepares a reverse lookup. **Show in PDF**
is the forward command for raw TeX, raw Markdown and the SudaRe manuscript.
Pages start at zero. Coordinates and extents are fractions of page width and
height from the top left. Lines and UTF-8 byte columns start at one.
Card IDs include any deck namespace. A part names the original source section.

**Insert citation…** is shared by raw TeX, raw Markdown and SudaRe.
For citations, `document` identifies the saved root manuscript, including when
editing an included source. Search returns at most `limit` entries in relevance
order. An empty query matches all and a zero limit returns none.
Authors are an ordered string array.
Title and year are nullable strings. All source and bibliography paths are
relative to the manuscript root resolved and checked by Toryo. Ranges use
zero-based half-open UTF-8 byte offsets `{start, end}` in that saved file.
A match spans the whole entry. Diagnostics span just the key.

## Build identity

`FileChunk.revision` stays the PDF content hash. A navigable PDF additionally
carries the same `pdf_revision: {pdf_sha256, synctex_sha256}` on every chunk.
Both hashes are lowercase hex SHA-256 of the exact bytes from one completed
build, including compression for a gzip sidecar. The host must establish that
the artifacts belong together before publishing the pair. Omit it when
unavailable. The scaffold publishes no pairs.

Send the displayed pair unchanged. Check both components before and after
lookup, including when only the sidecar changed. On mismatch return
`stale: true` or an error if no hit is available. Discard a stale hit and any
reply whose captured document or build no longer matches the view. The current
`WatchFile` revision covers only the file bytes. Job A must revalidate the
pair even when no PDF change notification arrived.

## Parallel ownership

Paths below are relative to `crates/`. Each job owns its feature files and
tests alongside them. Flip only its own flag when the whole path works.

| Job | Protocol types and flag | Toryo handlers and shared lookup | Client under `fuzukue/src/client/rich_document/` |
| --- | --- | --- | --- |
| A · SyncTeX and cards | `fuzukue-server-protocol/src/synctex_navigation.rs` | `toryo-core/src/documents/synctex_navigation.rs`, `toryo-core/src/synctex.rs`, PDF build metadata in `toryo-core/src/documents.rs` | `synctex_navigation.rs`, PDF state in `remote.rs` and `../document_content.rs` |
| B · Citations | `fuzukue-server-protocol/src/citations.rs` | `toryo-core/src/documents/citations.rs`, `toryo-core/src/bibtex.rs` | `citations.rs` and its picker, diagnostics and insertion helpers |

The protocol enums, negotiation, relay, server routes, agent dispatch, client
wire, workspace toolbar and SudaRe adapter are shared wiring. Both jobs can
add methods on `Viewer` in their own modules and send requests through
`wire::command`. The raw editor is available via `Workspace::source_input()`,
the loaded manuscript via `Viewer::manuscript_input()` and the reference pane via
`Workspace::reference`.

The legacy editor in `secretaire` uses the same SyncTeX command helpers and
BibTeX parser. Its workspace checks and card mapping stay in
`secretaire/src/synctex.rs`. Job A must validate paths returned by SyncTeX
against the actor's document root before reading or returning them.
Job B can extend the parser with entry and key offsets while preserving the
existing `parse` result for the bibliography checker.
