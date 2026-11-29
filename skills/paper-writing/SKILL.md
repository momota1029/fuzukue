---
name: paper-writing
description: Draft or revise mathematical manuscripts with the author's scope, source citations, proof evidence and writing preferences.
---

# Mathematical paper writing

Read the manuscript, the linked paper writing memo and applicable workspace rules. Keep edits in the actual manuscript sources. Use [paper-structure](../paper-structure/SKILL.md) for outline changes and [manuscript conventions](references/manuscript-conventions.md) for notation, statements and proofs. Introduce statement data with “Let”, put dependent quantifiers in their logical order, and name each proof step by what it establishes.

Before drafting, identify the central question, the exact contribution, and the proof mechanism. Ground related-work and originality claims in verified sources. Use `search_library`, `list_ledger`, `read_ledger_attempts` and `read_reference` to check what was acquired and what the source says. Preserve unknowns and record precise locators. Where proofs depend on other cards, use `card_context`; for imported books apply the native book-harness workflow.

Use [the style-corpus workflow](references/style-corpus.md) for a named exemplar. Compare passages doing the same work, such as a definition, hypothesis list, reduction or proof transition. Make rules explicit when the author wants them enforced. Report the scope of the sample and keep the author's wording and mathematical commitments in view. Store private exemplars locally.

For fuzukue decks, use `check_cards` and `build_paper` with the selected deck. Use [writing-harness](../writing-harness/SKILL.md) for the author-led Markdown card preview, phrase comparison, proof-load report and evidence anchors. On a changed fingerprint, reread the dependent prose and its current evidence before renewing the anchor.

Read revised statements against their proofs, citations, and any linked Lean declarations. Preserve the scope of the formal statement and review. Check the affected output and report unsettled assumptions or support gaps.
