# Remote writing queries

Writing queries require protocol v3. The client and server must both offer
the requested capability in `Hello`. The Dev relay forwards this connection
unchanged. The server resolves the opaque `document` ID under the usual
document and rename rules, then negotiates again with the owning Toryo.
The authenticated agent call replaces `document` with the stored locator's
`workspace` and `relative_path`. A query never selects a host or supplies a
filesystem root.

The default offers include all four capabilities. The editor uses the document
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
| `synctex_navigation` | `locate_pdf {document, manuscript?, pdf_revision, page, x, y}` | `pdf_source_location {file, line, column?, card?: {id, part}, stale}` |
| `synctex_navigation` | `locate_source_in_pdf {document, manuscript?, pdf_revision, file, line, column?}` | `source_pdf_location {page, x, y, width?, height?, stale}` |
| `citations` | `search_citations {document, query, limit}` | `citation_matches {matches: [{key, title, authors, year, bib_file, span, usage?}]}` |
| `citations` | `check_citations {document}` | `citation_diagnostics {undefined: [{key, file, range, line?, column?}], unused: [{key, bib_file, range, line?}]}` |
| `citation_locations` | `list_citation_locations {document, key, bib_file?, offset}` | `citation_locations {root, definitions, locations: [{file, revision, line, column, range, preview, listed}], next_offset?}` |
| `citation_literature` | `list_citation_literature {document, key, bib_file, offset}` | `citation_literature {revision, items, review_needed?, issues, next_offset?}` |

For both navigation directions, `document` identifies the displayed PDF.
The optional `manuscript` identifies the root TeX document when the PDF lives
in a custom subdirectory. Both IDs must resolve to the same host and workspace.
Toryo checks containment and the primary SyncTeX input before using that base.
Project source paths remain workspace-relative. Environment paths in the
query are relative to the manuscript directory, including for split inputs.

Opening a TeX reference works independently of navigation. The Files preview
and the TeX editor share **Show in PDF**. A saved reference wins, then a
matching deck output or build entry. Otherwise the editor checks for an exact
stem beside the manuscript, in `output/`, `out/`, `build/` and under the
mirrored path in `build/entries/`. If no unique match exists, use the reference
picker. Only a manual choice is saved. Native discovery stays inside the
innermost saved folder or, for a directly opened file, its own directory.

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

## Kyogo claims and groups

In **Show citing locations**, choose **Kyogo claims and groups**. The button
requires a registered workspace, a single declared definition and at least
one in-text citation. **Back to citing locations** restores the list. Opening
the picker, typing and saving do not trigger a literature scan. The client
allows up to 50 seconds for a literature reply while the host verifies the
store. The 256 KiB limit (64 KiB with older peers) per saved manuscript input still applies.

Toryo rechecks the project and reconstructs the saved citation index on each
request. In a registered project with a `.kyogo/` directory, a literal
bibliography basename such as `\bibliography{index}` can also refer to
`index.bib` at the project root if the manuscript and included file directories
have no match. The displayed relative name can then be `../../index.bib`.
The supplied `bib_file` is only compared with the resulting definition.
Neither a client path nor a path stored inside a kyogo object selects a file
to open.

The two kinds of result have different meanings.

* **Claim** shows a source candidate and one evidence record used by a claim.
  The reader starts at the registered project root. It reads UTF-8
  `pool/claims/<id>.md` with YAML front matter between `---` lines, matching
  `id`, `kind: claim` and a single `## Statement` or `## 文` section.
  The lists `supports`, `against`, `null` (bare or quoted) and `context`
  name records by ID. `pool/records/*.yaml` contains sequences of records
  with `id`, `src`, optional `loc` and `src_release`. The corresponding
  `src/<src>.md` card has matching `id`, `kind: source` and bibliographic
  fields. The reader skips gap cards, private notes and generated indexes.
  It does not run harness scripts.
* **Correspondence** shows the group and its artifact/unit pairs. Toryo uses
  the pinned kyogo Rust reader (`8d96325`) to verify content addresses,
  references and published history. This experimental profile covers k1–k3,
  logical schema 1, TeX and Lean sides, and tojihimo v3 imports. A TeX
  member must contain the indexed key in the same project-relative file.
  For a confirmation at the current head, the file hash and snapshot span
  must match. Otherwise the imported map fragment must occur verbatim and
  uniquely in the saved text and cover the key. Pending patches, retired
  groups and unpublished objects establish no link. This identifies a citing
  unit without inferring support or agreement between a manuscript and a claim.

The legacy match uses the exact case-sensitive `bibkey`, a normalized DOI
or the base arXiv ID (`archivePrefix = arXiv` and `eprint` in BibTeX,
`arxiv` on the source card). Each match remains a candidate for a person to
identify. The source, evidence record and cited entry retain separate edition
labels (source `release` or `edition`, record `src_release`, BibTeX `edition` or `version`).
A versioned arXiv identifier supplies the fallback label when the corresponding
edition label is absent. A bare arXiv ID can locate a candidate but supplies
no edition.
An optional `pool/reviews.yaml` mapping keyed by claim ID contributes only
historical reviewer, date, result and report ID. A missing reviewer is shown
as unknown. An old `pass` never confirms a group or carries over to another
edition. This view makes no Git changes, creates no index or kyogo objects
and sends no data to models. Git retention and model sharing are independent
decisions for future write and review operations.

## Review needed

Choose **Review needed** in **Kyogo claims and groups** for the saved
definition. Every matching claim still needs a person to identify the edition
and check the current evidence. The pinned kyogo reader has no independent
literature review event. The checklist therefore never clears a row based on
classification, matching labels, a correspondence group or a legacy review.
The old result and attribution remain in the claims view.

The optional `review_needed` rows form a list grouped by claim. Each claim
starts with its statement location, followed by all its evidence, including
counterevidence from other sources. Only citation candidates carry
`matched_by` and the cited version. The client compares the existing evidence
fields on each row, without a new protocol field.

* **Edition labels match** requires equal nonblank record and source labels,
  plus the cited label for a candidate. The comparison trims outer whitespace
  and preserves case.
* **Edition labels differ** flags any known difference, even if another label
  is missing.
* **Missing edition information** means at least one required label is absent
  and no known pair differs. A dash marks the missing value. A historical
  review, a matching work identifier or a saved anchor cannot fill it in.

Corrected, withdrawn and superseded sources remain visible independently of
label agreement. A counterexample takes precedence over the count of distinct
supporting sources. Background, null results and records marked `same_data_as`
do not increase that count. This descriptive count makes no judgment about
the validity of the research.

The reader follows explicit references in these project-relative directories.
It checks Markdown cards directly inside each directory and in one area
subdirectory. Each file has matching `id` and filename, and a `kind`.

| Reference prefix | Directory |
| --- | --- |
| `lit:` | Existing literature claim, record, source or search ID |
| `method:` | `method/pool` |
| `writing:` | `writing/cards` or `cards` |
| `book:` | `book/pool` or `book/cards` |
| `slide:`, `teaching:` | `slides/cards`, `teaching/cards` respectively |

For example, a Method step with `requires: [lit:recall]`, an explanation
with `evidence: [method:compare]` and a lesson with
`references: [writing:summary]` appear in dependency order. Local IDs refer
to the same namespace. The other link fields are `realizes`, `shows`,
`produced_by` and `explains`. Breadth-first traversal shows one path per
consumer per claim, stops at cycles and excludes duplicate card identities.
Literature claims can also use these link fields. A local reference on a
claim uses `lit:`. A name shared by multiple literature types is ambiguous
and cannot establish a reverse link. Identical local names in different
namespaces remain distinct. When multiple record files define the same ID,
the list flags the affected claim and omits that ambiguous record. Other
evidence remains available.

The list also follows shared records and sources, including a source used
as counterevidence. A dependent claim links to its saved statement and shows
its own evidence. This link does not make the claim a direct citation match.
The walk continues through explicit consumers of that claim. It does not
expand every other user of the dependent claim's prerequisites.
Saved `anchors` and `evidence_anchors` are historical fingerprints. No
external fingerprint producer is invoked.

Related citation links use explicit source `bibkey` values from this evidence
and existing in-text sites in the same manuscript. They omit ambiguous or
undeclared definitions and `\nocite` entries. Each site appears once per
claim group. A citation alone implies no support. The selected key retains
its own list of loaded citing locations. Return to that list to load more sites.

An optional card `excerpt` contains project-relative `path`, one-based
inclusive `first_line` and `last_line`, `sha256` and `citation`. Only an
already loaded manuscript file can supply an excerpt. The digest covers the
selected UTF-8 bytes, excluding the final line ending. Only an exact digest
allows navigation. Selecting an evidence row opens the source card at its
edition or identifier. Selecting a claim, source, card or excerpt checks the checklist
revision, resolves the file under the same registered root, and compares its
saved revision before selecting the range. A changed source requires a refresh.

For each referenced Method run, `method/runs/<id>.json` supplies the date,
exit code, output fingerprint and saved input filenames and fingerprints.
Missing and invalid records are distinguished. Changes to the card command,
working directory or file list are flagged. Input contents are not opened.
The preview never returns the command or logs. It cannot approve, queue or
start a run. Any future rerun needs explicit selection and separate approval.

For claim `searches`, the reader counts nonblank trimmed lines in
`search/*.txt` named by `search/<id>.yaml` under `ids_file`. Each external
ID is looked up in the `decisions` mapping. Repeated lines count individually.
Out-of-range keys, repeats and incomplete decisions are displayed separately.
A null or shorthand entry counts toward historical key coverage only.
The include and exclude totals require structured decisions, with a reason
for exclusion. The reader checks `count` and the first eight hex digits of
SHA-256 over the trimmed lines joined with LF when `ids_fp` is present.

Start at offset zero. Follow `next_offset` only while the reply revision
matches. Offsets count `items` followed by `review_needed` across the same
stream. A later page may contain just checklist rows. Append both fields.
An evidence row's opaque revision covers the record, source release, edition,
versioned arXiv ID, source state, matching method and applicable cited label.
Editing a source edition or state alone therefore changes the review identity.
The digest covers the selected entry, saved citing versions, ordered rows
and issues. A page has at most 24 rows and 28 KiB of encoded row data.
The verified store budget is 10,000 objects and 128 MiB. The legacy reader
limits each file to 2 MiB and all files to 32 MiB. Each input can yield up
to 20,000 rows and 8 MiB of results. Missing inputs produce no rows.
Unsupported generations, invalid objects, conflicting heads, input limits
and malformed pool files appear in `issues`. A failure in one input leaves
the other available. No branch is chosen automatically.

See [Research connections and remaining proposals](research-connections.md)
for the boundaries of this reader and the decisions still needed.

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
keyboard and toolbar insertion, undo, citation counts, the read-only
literature view and navigation from both the editor and the picker. Run it from
the repository root with an output directory for the screenshots.

```sh
FUZUKUE_HARNESS_LANG=ja bash crates/fuzukue/src/client/rich_document/citations/tests/run.sh /tmp/citation-shots/ja
FUZUKUE_SHOT_CITATIONS=1 FUZUKUE_HARNESS_LANG=en bash scripts/shot.sh --fuzukue-client-editor /tmp/citation-shots/en
```
