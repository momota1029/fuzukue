# Remote writing queries

Writing queries require protocol v3. The client and server must both offer
the requested capability in `Hello`. The Dev relay forwards this connection
unchanged. The server resolves the opaque `document` ID under the usual
document and rename rules, then negotiates again with the owning Toryo.
The authenticated agent call replaces `document` with the stored locator's
`workspace` and `relative_path`. A query never selects a host or supplies a
filesystem root.

The default offers include all three capabilities. The editor uses the document
watch connection's negotiated capabilities to show commands and checks again
on the sending connection. The server returns `unsupported_capability` before
document resolution for an unnegotiated request. A host missing the capability
also causes `unsupported_capability` before the bridge sends an agent call.
All queries are read-only.

## Messages

One JSON request and one reply per query. The tags are `op` and `type`.
A trailing `?` means the field may be omitted.

| Capability | Request | Success reply |
| --- | --- | --- |
| `synctex_navigation` | `locate_pdf {document, pdf_revision, page, x, y}` | `pdf_source_location {file, line, column?, card?: {id, part}, stale}` |
| `synctex_navigation` | `locate_source_in_pdf {document, pdf_revision, file, line, column?}` | `source_pdf_location {page, x, y, width?, height?, stale}` |
| `citations` | `search_citations {document, query, limit}` | `citation_matches {matches: [{key, title, authors, year, bib_file, span, usage?}]}` |
| `citations` | `check_citations {document}` | `citation_diagnostics {undefined: [{key, file, range, line?, column?}], unused: [{key, bib_file, range, line?}]}` |
| `citation_locations` | `list_citation_locations {document, key, bib_file?, offset}` | `citation_locations {root, definitions, locations: [{file, revision, line, column, range, preview, listed}], next_offset?}` |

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

## Citing locations

Select the count beside a search result or place the caret on a key and choose
**Show citing locations**. Each group shows one saved file, with a preview
and one-based line and Unicode character column for each occurrence. Selecting
a row checks the file revision and selects the exact key in the matching
source editor. For an included file, a typeset view or a different draft, the
editor opens a read-only source view. **Back to manuscript** restores the editor.

The host rebuilds the index from the requested root and its literal inputs.
The optional search field `usage` contains `{count, listed, ambiguous, declared}`
when both connections negotiated `citation_locations`. Search suggestions
outside the declared bibliographies have a zero count. Only a declared
definition can be selected by `bib_file`. A lookup from the editor omits it
and can also show occurrences of an undefined key. The `definitions` array
contains one path per matching definition, including repeated paths for
duplicates in a single file. Duplicate entries show the same ambiguous key
occurrences once each. TeX alone cannot attribute them to a specific entry.

Both `\nocite{key}` and `\nocite{*}` appear separately as listings and
contribute zero to the in-text count. A wildcard applies only to defined
entries. Start at offset zero and use `next_offset` for subsequent pages.
The host returns up to 128 locations in file and byte order, with listings
last. The range covers the key or the wildcard star.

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
keyboard and toolbar insertion, undo, citation counts, and navigation from
both the editor and the picker. Run it from
the repository root with an output directory for the screenshots.

```sh
bash crates/fuzukue/src/client/rich_document/citations/tests/run.sh /tmp/citation-shots
```
