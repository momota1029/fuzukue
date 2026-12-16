# Research connections and remaining proposals

The [review checklist](writing-navigation-citations.md#review-needed) covers
the read-only part of [issue #24](https://github.com/momota1029/fuzukue/issues/24).
It starts at a unique saved citation in a registered project. A user can
trace evidence in both directions, inspect the recorded versions, and visit
known consumers. No operation records acceptance or changes a review.

## Scope of the comparison

The public issue list identified #24. The issue body and draft #36 diff were
unavailable during implementation. This assessment covers the supplied brief,
the kyogo literature design, main's pinned reader and the native Method and
Writing formats. The fixed directory names and the optional card-level
`excerpt` mapping are a bounded input profile for this reader. Compatibility
with other draft layouts and real collections remains unverified. Synthetic
examples are in [the shared fixture](../tests/fixtures/citation-review.rs).

## Decisions for the remaining work

| Proposal | Assessment and next boundary |
| --- | --- |
| Canonical literature index, export watcher or live database conversion | Keep the existing pool, manuscript, bibliography and kyogo history authoritative. The query rebuilds its reverse links in memory. A second store would need its own conflict, upgrade and freshness rules. |
| Literature sides, persistent review and selective rechecking | The current kyogo dependency verifies TeX and Lean groups. Adding a literature side needs a compatible schema and version-pinned evidence closure. Record independent reviewer identity, independence and findings separately from group agreement. Never transfer an old pass. |
| Edition reconciliation | Present candidate keys, labels and discrepancies. A person must identify a specific edition. Corrections, retractions and new evidence need a new review basis. |
| Search and reading workflow | External-ID line counts work for referenced ledgers. JSON-line variants, gap expiry, provider retrieval, full decision validation, reading queues and context-sensitive classification require separate adapters and fixtures. |
| Method verification and reruns | Show saved metadata and definition drift. Code roots and current input contents are outside the preview. A separate action would have to show selected runs, arguments, working directory and input versions, revalidate them and consume explicit approval once. Opening this list grants no authority to run code. |
| Writing, Book and Slide | The reader traverses known links and checks saved excerpt spans. It does not regenerate manuscripts, course structures, slides or PDFs. Custom harness namespaces, route maps, full anchor recomputation and slide-to-source round trips need their own fixtures. |
| Comments, TODOs and model review | Proposal only. A handoff would need explicit item and conversation selection, deduplication, separate Git retention and model disclosure choices, and a check that the selected version is still current. No request is created here. |

The list reports one known route per consumer per claim. Absence from the
list cannot establish that an artifact is unaffected. For example, a bare
TeX citation identifies a place to read, without saying whether the author
agrees with the source. Independent review remains open even when all visible
edition labels agree.
