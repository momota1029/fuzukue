# Offline literature in Fuzukue Dev

Run the exporter on the Toryo host with an operator-selected, trusted local
Python module. Both the corpus and the generated files need to be visible on
that Toryo host. Give the corpus a directory of its own, such as `Lantern`.

```sh
/usr/bin/python3 -I -B scripts/export-literature-index.py \
  --trusted-lit "$TRUSTED_LIT_PY" --project-root "$CORPUS_DIRECTORY"
```

The supplied module runs with the operator's Python permissions. Use a version
you have audited for local reads and offline operation. The exporter calls
`Project`, `classify`, `review_state` and `closure` from that file.
The application reads the resulting JSON through Toryo.

On Mac, open **File → Files**, select the Mac Toryo **Environment**, and enter
the absolute path to the corpus's parent directory in **Folder path**.
Press Enter or click **Go**, then open the entry marked **Literature** (the
`.fuzukue-literature.json` file) with a double-click or Enter. The parent may
be outside the configured Git project. Use the actual directory path on the
Mac, with each component spelled as it appears on disk. Directory names can
contain spaces and Japanese characters. The manifest, generation and
references need ordinary paths without symlinks.
An index inside the configured project can also be opened via **Workspace**
using its relative location.

The index opens in a document tab. Search with space-separated words, including Japanese substrings.
Choose Claims, Gaps, Sources or Records. Click a classification or review
status to filter, and click it again to clear that filter. Select a claim to
compare its four evidence groups. The open buttons use the right-hand pane to
display the card, the record's YAML file or a supported local original. Location text is shown with
its record so you can locate the passage in the original.

Open **Maps and routes** for the coordinate graph, region links, and authored
reading routes. Node selection narrows the displayed links. **Filter by linked
entries** intersects explicit claim and record links with the search and review
filters. **Tag filters** lets you choose one value per facet. Facets combine
with each other and with the other filters. Tag assignments use item and source
IDs and explicit claim relationships.

Add selected route sections, an entry, or a text selection to the **Reading** tab. Route
claims follow the authored order and respect the active search, map, tag, class,
and review filters. The reading tab retains the index generation, citations,
source locations, and evidence groups for each addition. Closing it discards
the session. **Export text** asks for a local destination and creates a new
file only.

After changing authoritative Markdown, YAML or TOML, run the same export
command and press **Refresh** in the literature tab. The exporter checks the
authoritative text inputs before replacing the manifest. The output lives beside
the corpus. Keep the manifest and its generation beside the corpus on the
selected host. Older generation directories can be removed once no open tabs still
use them. Keep generated files out of synchronization and publication.

## Index format

Version 1 uses `<directory>.fuzukue-literature.json` for the manifest and searchable
summaries. The manifest contains the format marker, version, generation,
project title and up to 20,000 ordered summaries (4 MiB total). IDs are stable
within each entry kind and project. A selection reads one detail file, bounded
at 512 KiB, from `<directory>.literature-<generation>/<ordinal / 100>/<ordinal>.json`.
Ordinals are zero-based within a generation. Refresh loads the new generation.
An oversized manifest or detail aborts export before switching generations.
Optional v1 fields list map and route summaries and facet labels. Each map and
route loads from its own 512 KiB `maps-<ordinal>.json` or
`routes-<ordinal>.json` in the same generation directory. The sidecar repeats its
document ID and generation. The exporter omits source-only diagrams and keeps
route section order when composing a selection. V1 indexes without these fields still open.

The detail includes claim Markdown, its four independent evidence groups
(supporting, opposing, null and context), source metadata and search history.
Classification and review are independent fields. Source and record entries
also work in a corpus without claims. The exporter accepts group IDs or
`{record, condition}` entries, and closure metadata keyed by ID or in lists
with `id` fields. For local originals, use project-relative filenames in the
source card's `originals` field. Supported formats are PDF, Markdown, text,
PNG, JPEG, GIF and WebP. For an indexed card or original, the exporter checks
the file's location without copying the original into the export. The UI
displays license and terms information as text.

## Manuscript and method evidence

Supply the namespace-to-directory bindings and any fingerprint files
explicitly. Paths in these options are relative to the literature project's
parent directory in the authorized workspace. Corpus roots can be siblings
of the project or nested below its parent, such as `Books/Demo/Manuscript`.
Roots must be distinct and outside the literature project, and reachable
without hidden components, traversal or symlinks. One narrow nesting is
allowed: a Writing root may be an immediate child of its declared Method root,
such as `--method method=Books/Demo --writing writing=Books/Demo/Manuscript`.
The Writing child cannot be named `pool`, `src`, `route` or `runs`, regardless
of case. All other overlapping roots are rejected. The exporter scans only
the declared roots and their supported card layouts; it does not scan other
children of the Method root.

```sh
/usr/bin/python3 -I -B scripts/export-literature-index.py \
  --trusted-lit "$TRUSTED_LIT_PY" --project-root "$CORPUS_DIRECTORY" \
  --literature-namespace lit --writing writing=Books/Demo/Manuscript --method method=Method \
  --fingerprints method=Method/fingerprints.json \
  --fingerprints writing=Books/Demo/Manuscript/fingerprints.json
```

Each fingerprint file is optional. Supply previously prepared JSON such as
`{"estimate":"revision-2"}`, with bare IDs as keys and fingerprints as strings.
Use the same fingerprint scheme as the authored anchors. No corpus command is
needed to import. The exporter intercepts qualified fingerprint calls, including
calls made by the trusted adapter's review or closure functions. It resolves
those calls from the supplied JSON and returns an unknown value for absent keys.
It uses the adapter's local fingerprint API for literature entries and blocks
Python process and socket audit events in the CLI. The trusted adapter still
runs with the operator's file permissions.

- Writing reads only front matter in `cards/*/*.md`. Set `id`, optionally
  `title`, and list qualified IDs under `evidence`. For example, list
  `method:estimate` and set `evidence_anchors: {"method:estimate":"revision-1"}`.
- Method reads `pool/**/*.md`, `src/*.md` and
  `route/*/{card,map,finding}/*.md`. Set `id` and optionally `title`.
  Dependencies come from `requires`, `evidence`, `realizes`, `shows` and
  `produced_by` and `references`. These fields accept IDs and `{card: id}`
  relations. A bare method ID refers to the card's own namespace.
  Use `anchors` keyed by the referenced ID. Qualify IDs for cross-corpus links.
- Literature uses claim and record `ext`, local dependencies, source and record
  relationships, project sections and points, and the authored items in route
  sections. Route section IDs appear as `lit:route.section`. Local literature
  anchors come from the adapter's citer-to-target mapping, with route sections
  keyed as `route/section`. Referenced search records use the adapter's local
  fingerprint API and appear by ID, with no query body in the index.

Cards support JSON objects between the Markdown front matter delimiters.
YAML requires a trusted adapter that exposes PyYAML. The exporter rejects duplicate
metadata keys. Exported locations are scoped relative card paths or IDs. An
explicit ID listed only in a fingerprint file has a fingerprint but no card
location. Missing targets, unknown fingerprints, unsupported references,
unanchored links and duplicate IDs remain visible. IDs are case-sensitive.
The exporter skips symlinked card paths. The synthetic inputs used by the
verification command are prepared by `scripts/test-literature-index.py --shot-fixture`.

Open **Trace evidence** and search by title or qualified ID. Open a manuscript
card from its scoped location, or follow its outgoing links to literature and
method evidence. Follow **Referenced by** from an evidence entry to see direct
consumers and repeat to inspect longer paths. Fingerprint change propagates to
known consumers as a review candidate, including through cycles. A match
confirms fingerprint equality. Review status still comes from the literature
adapter. The exporter does not rewrite anchors, resolve offsets into manuscript
prose, or infer links from names. The optional v1 evidence catalogue has up to
20,000 summaries within the same 4 MiB manifest. A local entry node may omit a
title that duplicates the catalogue title. The client uses the entry ordinal
after checking the node kind and ID. V1 nodes with explicit titles still open.
Each node loads one generation-bound 512 KiB evidence file.

Select review candidates for unread claims, stale reviews, findings or changed
dependencies. The panel shows the selected TODO text and the destination
conversation title and ID. Choose the conversation and confirm to add the
selected work items to its TODO list. Confirmation checks the index generation.
Repeated confirmation of the same entry and reason in the same conversation
does not create a second TODO, even if the index was refreshed or the prior TODO
was edited or removed. Creating TODOs sends no chat message.

## Verification

```sh
/usr/bin/python3 -B scripts/test-literature-index.py
cargo test --offline --locked --manifest-path crates/fuzukue/Cargo.toml \
  --features fuzukue-client --bin fuzukue-client literature
CARGO_NET_OFFLINE=true FUZUKUE_SHOT_LITERATURE=1 FUZUKUE_HARNESS_LANG=ja \
  bash scripts/shot.sh --fuzukue-client /tmp/fuzukue-literature-shots
```

The Linux scenario uses the fictional Lantern Library, compares evidence and
opens an original. Its PNGs are `literature-compare.png`, `literature-original.png`
and `literature-gaps.png`. Map and reading views add `literature-map.png` and
`literature-reading.png`. Evidence tracing and the TODO confirmation screen
add `literature-evidence-trace.png` and `literature-review-todos.png`. Use `FUZUKUE_HARNESS_LANG=en` for the English labels.
