---
name: book-harness
description: Inspect Book routes, plan prerequisite-aware lessons, compare and split readers, check truth tables and Fitch proofs, extract cited cards, and import and verify LaTeX books in fuzukue.
---

# Book harness

Guide: `docs/book-harness.md` in the fuzukue repository. This skill follows the migration rules of the upstream `book-harness` skill (labo-skills, PR #18, merge revision `123eb23502ff597222cb3c31bd49e48e84e4c04c`, `skills/book-harness/references/migration.md`). fuzukue does not run that skill's tools. It has its own importer and its own card layout, so read the mapping section of the guide before carrying upstream commands over.

## What fuzukue does

- `import_latex_book {main, out_deck, verify?}` (CLI: `fuzukue-cards import-latex <main.tex> <out-deck> [--no-verify]`) expands the original's `\input`/`\include` files and writes a new deck. `out_deck` must not exist yet; the user approves the import before it starts.
- The deck holds `structure.yaml` (parts, chapters, sections, card order), `preamble.tex`, and one directory per card with `statement.tex`, `proof.tex` when there is a proof, and `card.md` (id, kind, title, source line ranges). Sibling `<deck>.import-report.md` records warnings and the PDF comparison.
- The importer takes everything it can parse, labelled or not. It does not take a label catalogue, a line range or an owner.
- `build-latex <deck>` (or the GUI) assembles `build/paper.pdf` from the cards.

## Structure, excerpts and teaching outlines

Use `fuzukue-server research-harness book --root WORKSPACE` followed by one of these commands. Use the executable from `fuzukue-server-path.txt` in an exported skill. The standalone prefix `fuzukue-cards --root WORKSPACE book` uses the same implementation.
Deck and output arguments are relative to the workspace.

- `structure BOOK` returns ordered course section keys and card IDs alongside the complete layout. Heading and proof entries stay in their original order in the layout.
- For a legacy pool, use `structure BOOK --route SLUG`, then `excerpt BOOK --route SLUG --section KEY` or `--card ID`. These read `route/SLUG/route.yaml`, `pool/` and the reachable routes' `card/` or `cards/` directories without conversion. `includes` lists route slugs in reading order. Each dependency appears once before its parent in `route_order`. Use the combined `sections` for selection and `layout` for the selected route’s original spellings. Card `aliases` lists resolve to a single ID. Ambiguous names and cyclic includes stop the export. Inspect `sources` and `proves` on individual cards. Use the listed proof card ID to read a separate proof. A catalogue entry alone does not verify the original.
- `excerpt BOOK --section KEY` or `excerpt BOOK --card ID` exports JSON with the selected card text, its file and line range, and the hash of the exported text. Read each manuscript range's status before citing it. A matching manuscript hash verifies the recorded original range. The current card may have been edited independently.
- `course-structure LECTURE` produces a `structure.yaml` draft from written and done sections, in the order recorded in `course.toml`. Keep the lecture deck separate from the book. Review the draft before applying it to an existing outline.
- `sync BOOK` emits the source drift and theorem coverage report. An outstanding finding or lack of tracked sources produces exit status 1.

Structure, excerpt and outline output goes to stdout by default. Use `--out FILE` to save to a fresh file in an existing workspace directory. Keep excerpts local when they contain private material. These commands require no Python, Pandoc or TeX subprocesses.

## Prepare a lesson or reread

Insert `--route SLUG` immediately after BOOK for existing pool routes. Keep these reports local. They grant no review credit.

1. Use `preflight BOOK --out before.json` to check placement, prerequisites, proof links and reading text. Resolve findings before splitting or comparing. Use `sync` independently for manuscript drift.
2. Use `plan-lesson BOOK --goal ID` before exporting full text. Repeat `--goal ID` or add related material with `--include ID`. Read `core` first. `order` lists all dependencies in prerequisite order. Review each omitted prerequisite in `boundary` with its referring cards. For old A/B cards, excerpts retain the named reading sections, omitting separate review and proof-technique headings.
3. To record a decision, add `--decisions FILE --out lesson.json`. Supply JSON such as `{"outcome":"Apply the rule","level":"standalone","bridges":{"def":{"mode":"teach","text":"State the definition","check":"Classify an example"}}}`. Give each boundary ID one bridge. Use `teach`, `given` or `assume`. Choose level `assumed` exactly when any bridge uses `assume`. Repeat the same command with `--verify lesson.json` in place of `--out lesson.json` before reuse. Reassess changed plans.
4. For a revised reader use `compare-readers BOOK --prior before.json` to focus on added, removed, moved or changed cards. Use `split-reader BOOK --out DIR` only when separate JSON excerpts are needed. Choose a fresh path and check for the final `manifest.json`, also accepted by `--prior`. These commands use Fuzukue decks and manifests. For a local standalone HTML reader see the pinned copy procedure below. Review receipts need separate checks.
5. For explicit two-valued TeX arrays use `check-truth-tables BOOK --card ID --count N`. Only for a declared single valuation add `--witness 2=F` (table 2, final output F). Optional `--aliases FILE` maps table numbers to formula aliases, e.g. `{"2":{"A":"¬p"}}`. This checks truth values and coverage, and leaves proof validity to the reviewer.

## Verify Fitch proofs

Use `check-fitch BOOK --card ID` with the same optional `--route SLUG` as an excerpt. Repeat `--card ID` to batch checks. For a directory of canonical Markdown cards, `check-fitch DIR --ids FILE` reads a workspace-relative whitespace-separated list of IDs for `DIR/ID.md`. Inspect the JSON group, line, rule and excluded-candidate counts.

- Start with the basic propositional rules. Use `--additional` only where DS, MT, DNE, LEM and DeM are permitted. Use `--fol` for closed function-free formulas. Names use a–r, variables s–z. Group binary operators explicitly. Check scope and freshness before generalizing.
- Identify unfinished examples with `--partial ID`. Exclude explicitly marked erroneous exercise rows only with `--candidate ID`. Never grant review credit from these checks alone. Match the final statement against the exercise separately.
- To edit a derivation, run `fitch-labels freeze CARD.md --out draft.md` and `fitch-labels expand draft.md --out copy.md`. Check the first round trip byte for byte. Edit stable names and references in the draft, then expand to a fresh file and check the numbered proof. A label conversion never validates an inference.

## Pinned coverage and offline distribution

- `reader-progress BOOK --route SLUG --expected PREFLIGHT_SHA256 --works works.json` measures distinct physical pages cited by A cards. Supply the current successful preflight digest. Map each cited source to an independently verified workspace-relative file, e.g. `{"work":{"path":"source.pdf","sha256":"…","roman_sections":["A"]}}`. The card locator must contain printed and PDF page ranges. Use `--prior REPORT SHA256` with the hash of a previous report file for each prior reader. A citation counts only once per PDF hash and physical page. This does not assess reading, edition completeness or review status.
- `split-html FILE --expected SHA256 --out DIR` creates an offline browsing copy of a trusted, locally generated Japanese reader. Confirm the source file digest independently. Use a fresh directory. Retain the original as the edition record. The copy preserves the embedded JavaScript and shares the local math runtime between pages. Never use it to sanitize untrusted HTML. Check the final manifest, links and missing assets before sharing.

## Rules

1. **Mirror first.** Treat the first import as a read-only mirror. The original manuscript stays the authoritative text. Do not edit cards while people still edit the original, or the two drift apart.
2. **Verify before relying on it.** Read `<deck>.import-report.md`: warnings, unresolved references, and the PDF text and AUX comparison. Run `reading_sync_check` on the deck; read `stale_cards`, `uncovered_theorems`, `untracked_cards` and `stale_files`. It changes nothing. Without `pdftotext` the text comparison is skipped; say so rather than reporting a match.
3. **Cut over only with the writers stopped.** Switch to editing cards when nobody edits the original and the checks are clean. Re-import is not a merge: it needs a new `out_deck`, and card edits made in the old deck are not carried over. Keep the original files (the upstream skill moves them to `retired/`; fuzukue has no command for it, so do it by hand and record it).
4. **Keep old names.** Card ids come from the original LaTeX labels where there are any. Do not rename them without checking the references.
5. **Report what is true.** Imported, verified, and cut over are different states. A report that is missing or a comparison that was skipped means "not verified".

## Differences from upstream

For a legacy outline, `save BOOK --route SLUG --out COPY.yaml` copies the unexpanded YAML byte for byte to a fresh file. Use `sync BOOK --route SLUG` for a read-only comparison of imported Body fingerprints against anchors and recorded manuscript hashes. Look at `findings` and `checked`. Do not refresh an anchor as a side effect.

Only with explicit approval, edit one imported `legacy: true` Markdown pool card by its canonical ID. Obtain the whole-file `revision` from a fresh excerpt before **each** operation.

- `set-owner BOOK --route SLUG --card ID --revision SHA256 --owner NEW_ROUTE` updates only `owner_route`. The destination must already list this card. A3 proof selection (`owner`) and borrowing records remain separate.
- `save BOOK --route SLUG --card ID --revision SHA256 --from FILE` replaces the imported Body section from a workspace-relative text file. Supply no headings, front matter or reviews. Keep inline comments for manual reconciliation. Reinspect and sync after the edit.

Choose a new output file for excerpts.

## Mirror a labelled TeX range into a new pool

1. Run `import-tex SOURCE.tex --route SLUG --area AREA --lines 20-90 --lines 130-170` to plan a read-only import. Omit the ranges for the whole file. Each inclusive range selects environments by their opening line. An attached proof follows the statement even when it crosses the range boundary. This path reads one file without expanding macros or following includes.
2. A JSON `--map FILE` can assign each original label an `id`, `aliases`, `title`, `sources` and `requires`. Use `--owner ROUTE` for imported ownership. Inspect dangling dependencies and unlabelled blocks. Resolve ID conflicts explicitly.
3. Append `--out NEW_BOOK` to write a fresh route and A1–A6 Markdown pool with draft status. Keep the manuscript unchanged. Existing books are never merged. Label solutions `sol:KEY` to match a selected exercise such as `exer:KEY`. Prose and unlabelled statements remain in the source.
4. Run `verify-import NEW_BOOK --route SLUG --tex SOURCE.tex --lines 20-90 --lines 130-170` with the same ranges. This also works with existing labelled legacy pools. Check `missing_cards`, `changed_text`, `checked`, `lines_not_in_any_card` and `share_not_covered`. It ignores comments and whitespace differences. Missing or changed items and empty selections fail verification. Prose coverage is informational. Review draft proofs separately before promoting them.

## Reconcile local reviews

Use the same `fuzukue-server research-harness book --root WORKSPACE` prefix. Reviews, PDF checks and editing estimates are independent. A clean comparison never approves a card, changes review history or dispatches work.

- `plan-review-batches BOOK --route SLUG --cards-file FILE --role math --limits 12000 20000 30000 --dispatch-limit 30000` compares contiguous cuts with all prerequisite text included. Use `--role source` for C2 rows. FILE lists distinct IDs, separated by whitespace. Inspect repeated context, linked source packets and the maximum size. If no plan fits, no packets are written. Append `--out NEW_DIR` outside the book only to prepare a new local input. Markdown formatting and packet sizes can differ from older exports.
- For source reviews, read `anchors.md` alongside `cards.md`. When every selected C2 row has the same nonempty text for `job_scope`, `edition` or `source_sha256`, each packet records that field once in its pinned `anchors.md`. Different editions stay on their individual rows.
- `review-ledger BOOK --route SLUG --input INPUT --cards-file FILE` checks all numbered packets against the selected IDs, hashes, blind REVIEW markers, current fingerprints, context versions, owner proofs, anchors and source editions. Review history counts use the card fingerprint and do not establish independent approval. Investigate a file-only change separately from mathematical drift. Old A5 exercise cards may list source records in `from`. The ledger uses the last matching heading for the legacy fingerprint. Inspect every target listed in `repeated_sections` against the full text, including earlier headings. Retain the original reports. Never copy a past verdict onto a draft.
- `review-exposure INPUT --changed ID...` reports affected rows and other packets relying on a changed math card, context or proof. `view-truth-rows PACKET` shows a complete frozen packet with reversible T/F abbreviation after byte-for-byte verification. Use a single `packet-01` folder for PACKET and its parent for INPUT.
- `omission-evidence PACKET --share SHARE --pairs PAIRS.txt --plan PLAN.json --out NEW_DIR` copies pinned substitutes for exactly the OUT rows. Provide one ID and SHA-256 per line in PAIRS and a JSON object mapping each omitted ID to distinct substitute IDs. Keep the supplement outside the packet and share directories.
- `trial-check BOOK --route SLUG --source-id ID --source-text DIR [--review-input INPUT]` checks C1 records, C2 locators and scope, search history, proof citations and optional frozen inputs. In each A3 proof, the IDs cited in the Steps section (e.g. `[by: even, closure]`) must exist and together match `requires`. Repeat `--source-text` for additional text files or folders. The overlap check detects long English word runs only. Read the manual items and independently verify claims and boundary cases.

## Inspect or extract a reading edition

- `locator-audit BOOK --route SLUG [--source-plan FILE] [--out FILE]` separates explicit printed/PDF pairs from unresolved locators. Optional JSON `sources` entries bind a workspace path and SHA-256 to the C1 edition. Explicit page labels require local qpdf JSON support. Missing labels and tentative annotations never establish a match. Keep raw locators private. Keep file_sha256 (private file) separate from public_sha256 (reader-facing Markdown with canonical headings and links). Neither is a review receipt.
- `audit-density BOOK --route SLUG --edition DIR --aux FILE` compares the reading plan in `checks.json` against TeX AUX labels. Inspect unusual spans and repeated exercise forms, openings and adaptations before editing.
- `estimate-walk PREVIEW.json A.json B.json [C.json ...] [--deadline RFC3339]` estimates the seven-width internal-link walk from distinct checked receipts of comparable size. Use the same host and settings. Supply a time zone. This estimate measures automated link traversal, not human reading time.
- `check-lesson-links LESSON PARENT PROOF.json TARGETS.json` uses local qpdf JSON to verify a checked sibling parent, unique HTML anchors, PDF destinations, pages and the count and order of remote annotations including repeats. Run it on static handouts.
- `extract-reader PARENT --bundle DIR --expected SHA256 --catalog [--exercise-costs]` inspects a checked parent and original join bundle. Replace the catalog option with `--section ID [--focus-only] [--exercise ID] --out NEW_DIR` or `--plan FILE --out NEW_DIR`. A JSON plan has a `name` and a `select` object listing `cards`, `sections` or `focus`. Use `--max-cards` to change the default 250-card bound. The output is a private independent draft with dependencies, explicit proofs, a projected reference plan, and changed boundaries. Keep the source and output directories separate. Check all transitions, source maps and step references before reuse.
- For a checked excerpt, use `extract-reader CHILD --bundle SELECTION --expected CHILD_SHA --origin ORIGINAL JOIN ORIGINAL_SHA --catalog`. Repeat `--origin CHECKED BUNDLE SHA256` from the original through the immediate source. Supply independently recorded edition hashes. Each link rechecks selected dependencies, order, public cards, source material, reference layout, mappings and boundaries. The original join and source editions must be accessible inside the workspace. An unreviewed draft cannot substitute for a checked parent.
- If the original checked `references.json` lists `inherited_maps`, keep each donor join at its recorded absolute `bundle` path inside the workspace, including its `book/route/*/share/*.json` receipts. Each entry pins the donor `sha256` and a nonempty list of distinct A-card IDs in `cards`. The catalog and every replay recheck those inputs. A source must have `verify_maps` enabled in `works`. A local C2 decision takes precedence for the same source, card and section. Conflicts, missing ranges or mismatched PDF offsets stop extraction.
- Keep the new output outside all donors. In the draft, inspect `selection.json` → `mappings` for the donor digest and the projected C2 files for the selected source ranges. The draft carries no donor receipts or further inheritance request. Retain the original chain for future verification.
- Use `--verify-edition` immediately before the catalog or selection option to require full digest verification even for a flat legacy report. Reports with a card count, chapter plans, inherited maps and all chains already require this. A result with `edition_verified: false` has only file and inventory checks. A differing historical YAML serialization can block replay. Never bypass a mismatch. Preserve the original and compare the source exports. The command creates no approvals, checked editions or PDFs.
