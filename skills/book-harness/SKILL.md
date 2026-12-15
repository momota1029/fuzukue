---
name: book-harness
description: Inspect native Book structure, export source-traceable card excerpts and lecture outlines, and import and verify existing LaTeX books in fuzukue.
---

# Book harness

Guide: `docs/book-harness.md` in the fuzukue repository. This skill follows the migration rules of the upstream `book-harness` skill (labo-skills, PR #18, merge revision `123eb23502ff597222cb3c31bd49e48e84e4c04c`, `skills/book-harness/references/migration.md`). fuzukue does not run that skill's tools. It has its own importer and its own card layout, so read the mapping section of the guide before carrying upstream commands over.

## What fuzukue does

- `import_latex_book {main, out_deck, verify?}` (CLI: `fuzukue-cards import-latex <main.tex> <out-deck> [--no-verify]`) expands the original's `\input`/`\include` files and writes a new deck. `out_deck` must not exist yet; the user approves the import before it starts.
- The deck holds `structure.yaml` (parts, chapters, sections, card order), `preamble.tex`, and one directory per card with `statement.tex`, `proof.tex` when there is a proof, and `card.md` (id, kind, title, source line ranges). Sibling `<deck>.import-report.md` records warnings and the PDF comparison.
- The importer takes everything it can parse, labelled or not. It does not take a label catalogue, a line range or an owner.
- `build-latex <deck>` (or the GUI) assembles `build/paper.pdf` from the cards.

## Structure, excerpts and teaching outlines

Use `fuzukue-cards --root WORKSPACE book` followed by one of these commands.
Deck and output arguments are relative to the workspace.

- `structure BOOK` returns ordered course section keys and card IDs alongside the complete layout. Heading and proof entries stay in their original order in the layout.
- `excerpt BOOK --section KEY` or `excerpt BOOK --card ID` exports JSON with the selected card text, its file and line range, and the hash of the exported text. Read each manuscript range's status before citing it. A matching manuscript hash verifies the recorded original range. The current card may have been edited independently.
- `course-structure LECTURE` produces a `structure.yaml` draft from written and done sections, in the order recorded in `course.toml`. Keep the lecture deck separate from the book. Review the draft before applying it to an existing outline.
- `sync BOOK` emits the source drift and theorem coverage report. An outstanding finding or lack of tracked sources produces exit status 1.

Excerpt and outline output goes to stdout by default. Use `--out FILE` to save to a fresh file in an existing workspace directory. Keep excerpts local when they contain private material. These commands require no Python, Pandoc or TeX subprocesses.

## Rules

1. **Mirror first.** Treat the first import as a read-only mirror. The original manuscript stays the authoritative text. Do not edit cards while people still edit the original, or the two drift apart.
2. **Verify before relying on it.** Read `<deck>.import-report.md`: warnings, unresolved references, and the PDF text and AUX comparison. Run `reading_sync_check` on the deck; read `stale_cards`, `uncovered_theorems`, `untracked_cards` and `stale_files`. It changes nothing. Without `pdftotext` the text comparison is skipped; say so rather than reporting a match.
3. **Cut over only with the writers stopped.** Switch to editing cards when nobody edits the original and the checks are clean. Re-import is not a merge: it needs a new `out_deck`, and card edits made in the old deck are not carried over. Keep the original files (the upstream skill moves them to `retired/`; fuzukue has no command for it, so do it by hand and record it).
4. **Keep old names.** Card ids come from the original LaTeX labels where there are any. Do not rename them without checking the references.
5. **Report what is true.** Imported, verified, and cut over are different states. A report that is missing or a comparison that was skipped means "not verified".

## Differences from upstream

fuzukue has no `--lines`, `--map` or `--owner`, no `pool/` and `route/` layout, no A1-A6 classification, no `labo book` commands and no `verify_import` coverage report. Do not describe them as available. The guide lists each difference and the migration stages in fuzukue's terms.
