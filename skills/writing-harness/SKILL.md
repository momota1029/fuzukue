---
name: writing-harness
description: Help an author develop a mathematical manuscript from Markdown cards, a paper-order preview, a named style exemplar and fingerprinted evidence.
---

# Author-led mathematical writing

Read the author's existing text, outline, linked writing memo and local style rules first. Preserve their decisions and make edits within the requested scope. Use [paper-writing](../paper-writing/SKILL.md) for notation and proof conventions and [paper-structure](../paper-structure/SKILL.md) for the argument and order.

Build a fuzukue manuscript deck through `check_cards` and `build_paper`. For the standalone author-led preview, use `scripts/cards.py` beside this skill. It reads the card layout in [the reference](references/cards.md) and preserves each authored statement, proof and piece of narrative in its card. Use `init` only for a new harness. Python 3.11+ and PyYAML are required for the preview.

1. Arrange cards in `structure.yaml`. Give sections, statements and displays labels and use those labels in cross-references, including headings. Check the reading page against the rendered TeX.
2. Compare like passages against an explicitly chosen exemplar. Save applicable rules in `style.toml`. Use `exemplar` and discuss changes in proof or sentence structure before revising flagged passages.
3. Use `check` for dependencies, reference diagnostics and fingerprints, and `load` for proof-reading indicators. Keep local proof steps in the proof and position reusable lemmas close to their use.
4. For prose tied to a method computation, cite evidence with `evidence: [method:card-id]`. On `STALE`, compare the claim with the changed evidence and use `anchor ID` after rereading.
5. Rebuild the private preview with `build --no-pdf`. Use [the output reference](references/outputs-and-editor.md) for TeX/PDF configuration. Read the updated argument, references and diagnostics before reporting.

Keep private samples, code outputs and review notes in the workspace with the author's access controls.
