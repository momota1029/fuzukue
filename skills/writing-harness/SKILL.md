---
name: writing-harness
description: Help an author develop a mathematical manuscript from Markdown cards, a paper-order preview, a named style exemplar and fingerprinted evidence.
---

# Author-led mathematical writing

Read the author's existing text, outline, linked writing memo and local style rules first. Preserve their decisions and make edits within the requested scope. Use [paper-writing](../paper-writing/SKILL.md) for notation and proof conventions and [paper-structure](../paper-structure/SKILL.md) for the argument and order.

Build a fuzukue manuscript deck through `check_cards` and `build_paper`. For the standalone card layout in [the reference](references/cards.md), use `secretaire research-harness writing`. Run `secretaire research-harness writing --help` for the command list. Use `init` only for a new harness.

1. Arrange cards in `structure.yaml`. Give sections, statements and displays labels and use those labels in cross-references, including headings. Check the reading page against the rendered TeX.
2. Compare like passages against an explicitly chosen exemplar. Save applicable rules in `style.toml`. Use `exemplar` and discuss changes in proof or sentence structure before revising flagged passages.
3. Use `check` for dependencies, reference diagnostics and fingerprints, and `load` for proof-reading indicators. Keep local proof steps in the proof and position reusable lemmas close to their use.
4. For an existing card, use `inspect ID` to get its exact Markdown and revision. Send a draft body with the original front matter to `preview-edit ID --revision SHA256`. Review the diagnostics and affected cards with the author. Use `save-edit` with the same revision once the edit is approved. If the source changed, reopen the card and reconcile the draft before saving. Use `save-comments NAME` to store copied review notes in a new file. See the [editor reference](references/outputs-and-editor.md).
5. For prose tied to a method computation, cite evidence with `evidence: [method:card-id]`. Run `check` for cross-harness evidence. On `STALE`, compare the claim with the changed evidence and use `anchor ID` after rereading.
6. Rebuild the private preview explicitly with `build --no-pdf`. Read the updated argument, references and diagnostics before reporting.

Keep private samples, code outputs and review notes in the workspace with the author's access controls.
