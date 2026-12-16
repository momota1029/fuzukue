# Offline literature in Fuzukue Dev

See [reusable local reading workflows](literature-workflows.md) for named selections, cross-library plans, review and version comparisons.

Run the bundled Rust exporter on the Toryo host that can read the corpus. Give
the corpus a directory of its own, such as `Lantern`. Select it with a path
relative to the working directory or an absolute path without symlinks.

```sh
fuzukue-cards --root Lantern literature export
fuzukue-cards --root Lantern literature export --watch
```

The one-shot command prints a JSON report with the manifest name, generation,
elapsed time and file counts. `changed_files` counts changed payloads,
excluding generation-only updates. `written_files` includes files whose
generation field had to change. The second command opts the selected corpus into
foreground refresh. It checks the selected inputs every two seconds, batches
stable changes into one edition, and keeps running after a failed refresh.
Stop it with Ctrl+C. Both commands use the native Harness with bounded local
file reads. The application reads the generated JSON through Toryo.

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

After changing authoritative Markdown, YAML or TOML, run the export command
again or let the watcher publish. Press **Refresh** or reopen the tab to load
the published generation. An unchanged projection keeps its generation and
writes zero files. A changed projection reuses byte-identical, read-only native
entry details on Unix when hard links are available. Each map, route and
evidence sidecar carries its generation and is written for the new edition.

The exporter checks the inputs again before publishing and switches editions
with an atomic manifest replacement. An invalid input, limit violation or
interrupted staging leaves the last published edition readable. Older
generation directories stay available to open tabs. Treat the generated files
as immutable. They live beside the corpus and can be pruned by the operator
when no tabs use them. Keep generated files out of synchronization and
publication.

## Index format

Version 1 uses `<directory>.fuzukue-literature.json` for the manifest and searchable
summaries. The manifest contains the format marker, version, generation,
project title and up to 20,000 ordered entry, map and route summaries. The
entire manifest, including facets and evidence summaries, is limited to 4 MiB.
IDs are stable
within each entry kind and project. A selection reads one detail file, bounded
at 512 KiB, from `<directory>.literature-<generation>/<ordinal / 100>/<ordinal>.json`.
Ordinals are zero-based within a generation. Refresh loads the new generation.
An oversized manifest identifies the v1 manifest limit in the export error.
An oversized manifest or detail aborts export before switching generations.
Optional v1 fields list map and route summaries and facet labels. Each map and
route loads from its own 512 KiB `maps-<ordinal>.json` or
`routes-<ordinal>.json` in the same generation directory. The sidecar repeats its
document ID and generation. The exporter omits source-only diagrams and keeps
route section order when composing a selection. V1 indexes without these fields still open.

The detail includes claim Markdown, its four independent evidence groups
(supporting, opposing, null and context), source metadata and search history.
Search matches the entry title and ID as well as the summary's search text.
The exporter builds that text in field order, removes NULs, and keeps the
first occurrence of each nonempty value after taking its 512-byte UTF-8
prefix. It joins the values with spaces and takes a final 192-byte UTF-8
prefix. Records use source ID, locator, direction and conditions. Sources
use the first populated field among tags, keywords and author. Claims use
conditions (falling back to scope), tags (falling back to keywords), then
evidence record IDs followed by source IDs, each in supports, against, null
and context order. The search budget applies only to the summary search text.
Classification and review are independent fields. Source and record entries
also work in a corpus without claims. The exporter accepts group IDs or
`{record, condition}` entries. For local originals, use project-relative filenames in the
source card's `originals` field. Supported formats are PDF, Markdown, text,
PNG, JPEG, GIF and WebP. For an indexed card or original, the exporter checks
the file's location without copying the original into the export. The UI
displays license and terms information as text.

### Native inputs

The Rust Harness reads `harness.toml`, `src/*.md`, `pool/claims/*.md`,
`pool/records/*.{yaml,yml}`, `search/*.{yaml,yml}`, referenced search ID files
and `pool/reviews.yaml`. Use `[project].title` for the index title and
`[schema].subject` for the subject field used by item facets. Cards carry
front matter with IDs that match their filenames. Source metadata supplies
depth, license and terms. Source depth uses a nonempty `depth` value first,
then `records` for type `database`, `list` or `own` or nonempty `coverage`,
and `bib` otherwise. The same depth appears in source and nested record details.
Claim search histories use explicit `searches` and local search references.
When `ids_file` is present, trimmed nonempty lines determine `hits`. A line is
`screened` when it carries a JSON `decisions` key or its ID is a key in the
search YAML's top-level `decisions` mapping. Each search is counted once per
projection, even when several claims cite it. Other search
layouts use explicit metadata counts. A corpus containing only sources or records opens
as an atlas.

Native navigation reads the map dictionary in `diagram/maps.yaml`, each
authored route in `route/<id>/route.yaml`, and the facets in `pool/tags.yaml`.
`pool/items.yaml` associates source IDs with item IDs. Optional
`pool/sections.yaml` and `pool/points.yaml` contain evidence nodes. The split
layout also reads `pool/diagrams/*.yaml` (IDs from file stems) and front matter
in `pool/sections/*.md` and `pool/points/*.md`. Both layouts may coexist;
duplicate evidence IDs are marked ambiguous, while duplicate diagram IDs
reject the refresh. Diagram ordering is overview, region, then topic, with
`source_only` diagrams omitted. Section `main` and `also` cite claims. Points
cite `sections`, nested `claims.main` and `claims.also`, and flat `says` and
`against`; inline section claim references are included. A failed refresh
keeps the last published edition.
Items, sections and points accept lists with `id` fields or dictionaries
keyed by ID. `pool/anchors.yaml` maps citer IDs to target fingerprints.
Use `route-id/section-id` as a citer key for an authored route section.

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
fuzukue-cards --root Lantern literature export \
  --literature-namespace lit --writing writing=Books/Demo/Manuscript --method method=Method \
  --fingerprints method=Method/fingerprints.json \
  --fingerprints writing=Books/Demo/Manuscript/fingerprints.json
```

Each fingerprint file is optional. Supply previously prepared JSON such as
`{"estimate":"revision-2"}`, with bare IDs as keys and fingerprints as strings.
Use the same fingerprint scheme as the authored anchors. For native decks, run
`fuzukue-server research-harness method --root Method fingerprints` and
`fuzukue-server research-harness writing --root Books/Demo/Manuscript fingerprints`.
Save each JSON result to a new local file under its respective root and pass
the file explicitly with the matching namespace. Regenerate it after source
changes. A file exported from a different revision cannot prove freshness.
 The native exporter
uses the Harness's record, search and claim fingerprints and the explicitly
supplied JSON for approved qualified dependencies. The lookup is offline, and
a missing fingerprint stays unknown. Source fingerprints and other declared
IDs can be supplied in a fingerprint file for use in the evidence graph.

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
  sections. Route section IDs appear as `lit:route.section`. Referenced search
  records use the Harness fingerprint and appear by ID, with no query body.

Cards support JSON objects and YAML mappings between the Markdown front
matter delimiters. The exporter rejects duplicate
metadata keys. Exported locations are scoped relative card paths or IDs. An
explicit ID listed only in a fingerprint file has a fingerprint but no card
location. Missing targets, unknown fingerprints, unsupported references,
unanchored links and duplicate IDs remain visible. IDs are case-sensitive.
The exporter skips symlinked external card entries and reads only external
card front matter.

Open **Trace evidence** and search by title or qualified ID. Open a manuscript
card from its scoped location, or follow its outgoing links to literature and
method evidence. Follow **Referenced by** from an evidence entry to see direct
consumers and repeat to inspect longer paths. Fingerprint change propagates to
known consumers as a review candidate, including through cycles. A match
confirms fingerprint equality. Review status comes from the native Harness.
The optional v1 evidence catalogue has up to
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

## Legacy comparison

The Python exporter and its tests remain available for comparing a v1 edition
from an explicitly trusted local adapter. The adapter runs with the operator's
permissions. Use a separate comparison output or retain both generations.

```sh
/usr/bin/python3 -I -B scripts/export-literature-index.py \
  --trusted-lit "$TRUSTED_LIT_PY" --project-root "$CORPUS_DIRECTORY"
```

The native exporter projects declared on-disk fields. Custom adapters may
compute extra closure metadata, source depth, dependencies or alternate
layouts. Those adapter-only projections need explicit data in the native
layout. Private corpus parity is still pending.

## Verification

```sh
cargo test --offline --locked -p fuzukue-cards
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
