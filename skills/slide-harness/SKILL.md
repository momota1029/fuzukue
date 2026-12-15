---
name: slide-harness
description: Anchor and export ordered, source-aware slide decks with the Rust fuzukue-cards CLI.
---

# Slide harness

Use `fuzukue-cards --root WORKSPACE slide check DECK` to inspect references and anchors. A nonzero exit means a missing, changed, or unanchored input.

After reviewing sources, run `slide anchor DECK ID...` for selected card IDs, or `slide anchor DECK --all` for the entire structure. Anchors are stored in `slide-anchors.json`; keep that file with the deck. Anchor never executes source code.

Run `slide export DECK --out OUTPUT.tex` for an ordered Beamer source. The output must be a new path. Compile it separately if a PDF is needed. This command does not run TeX or Python.

`structure.yaml` supports ordered `sections` and `frames`. A frame can be a card ID, `{frame: Title, cards: [id, ...]}`, or `{frame: Title, tex: fragment.tex}`. Cards can use namespaced IDs from `[external]`. A card's `slide.tex` takes precedence over `statement.tex`; without either, the card body is included. The exporter records card IDs, anchor revisions, and source ranges in TeX comments.

Current gaps: the command exports Beamer source only; PDF compilation and SyncTeX review remain separate. Markdown only cards may need a `slide.tex` fragment for TeX quality. The command does not migrate legacy slide scripts or copy their comments into new sources.
