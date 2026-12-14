# Remote writing queries

Both capabilities require protocol v3. The client and server must both offer
the requested capability in `Hello`. The Dev relay forwards this connection
unchanged. The server resolves the opaque `document` ID under the usual
document and rename rules, then negotiates again with the owning Toryo.
The authenticated agent call replaces `document` with the stored locator's
`workspace` and `relative_path`. A query never selects a host or supplies a
filesystem root.

The default offers include both capabilities. The editor uses the document
watch connection's negotiated capabilities to show commands and checks again
on the sending connection. The server returns `unsupported_capability` before
document resolution for an unnegotiated request. A host missing the capability
also causes `unsupported_capability` before the bridge sends an agent call.
All four queries are read-only.

## Messages

One JSON request and one reply per query. The tags are `op` and `type`.
A trailing `?` means the field may be omitted.

| Capability | Request | Success reply |
| --- | --- | --- |
| `synctex_navigation` | `locate_pdf {document, pdf_revision, page, x, y}` | `pdf_source_location {file, line, column?, card?: {id, part}, stale}` |
| `synctex_navigation` | `locate_source_in_pdf {document, pdf_revision, file, line, column?}` | `source_pdf_location {page, x, y, width?, height?, stale}` |
| `citations` | `search_citations {document, query, limit}` | `citation_matches {matches: [{key, title, authors, year, bib_file, span}]}` |
| `citations` | `check_citations {document}` | `citation_diagnostics {undefined: [{key, file, range, line?, column?}], unused: [{key, bib_file, range, line?}]}` |

For both navigation directions, `document` identifies the displayed PDF.
Ctrl-click (Command-click on macOS) prepares a reverse lookup. **Show in PDF**
is the forward command for raw TeX, raw Markdown and the SudaRe manuscript.
Pages start at zero. Coordinates and extents are fractions of page width and
height from the top left. Lines and UTF-8 byte columns start at one.
Card IDs include any deck namespace. A part names the original source section.

**Insert citation…** is shared by raw TeX, raw Markdown and SudaRe.
Ctrl+Shift+K (Command+Shift+K on macOS) opens the picker as soon as the
editor is ready. The editor checks the saved manuscript automatically and
hides diagnostics while the manuscript has unsaved edits.
For citations, `document` identifies the saved root manuscript, including when
editing an included source. Search returns at most `limit` entries in relevance
order. An empty query matches all and a zero limit returns none.
Authors are an ordered string array.
Title and year are nullable strings. All source and bibliography paths are
relative to the manuscript root resolved and checked by Toryo. Ranges use
zero-based half-open UTF-8 byte offsets `{start, end}` in that saved file.
A match spans the whole entry. Diagnostics span just the key. Toryo also
reports the one-based line of each key and the one-based Unicode character
column of each undefined citation. The editor shows `reading.bib:2` or
`chapter.tex:8:30`. When an older host sends only spans, the editor can
derive positions for matching keys in the open root and shows the file name
alone for other files.

## Build identity

`FileChunk.revision` stays the PDF content hash. A navigable PDF additionally
carries the same `pdf_revision: {pdf_sha256, synctex_sha256}` on every chunk.
Both hashes are lowercase hex SHA-256 of the exact bytes from one completed
build, including compression for a gzip sidecar. The host must establish that
the artifacts belong together before publishing the pair. Omit it when
unavailable.

Send the displayed pair unchanged. Check both components before and after
lookup, including when only the sidecar changed. On mismatch return
`stale: true` or an error if no hit is available. Discard a stale hit and any
reply whose captured document or build no longer matches the view. The current
`WatchFile` revision covers only the file bytes. Revalidate the pair even when no PDF change notification
arrived.

## Verification

The Linux citation fixture exercises relay queries, automatic diagnostics,
keyboard and toolbar insertion, and undo in a disposable checkout. Run it from
the repository root with an output directory for the screenshots.

```sh
bash crates/fuzukue/src/client/rich_document/citations/tests/run.sh /tmp/citation-shots
```
