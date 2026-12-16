---
name: writing-harness
description: Help an author develop a mathematical manuscript from Markdown cards, a paper-order preview, a named style exemplar and fingerprinted evidence.
---

# Author-led mathematical writing

Read the author's existing text, outline, linked writing memo and local style rules first. Preserve their decisions and make edits within the requested scope. Use [paper-writing](../paper-writing/SKILL.md) for notation and proof conventions and [paper-structure](../paper-structure/SKILL.md) for the argument and order.

Build a fuzukue manuscript deck through `check_cards` and `build_paper`. For the standalone card layout in [the reference](references/cards.md), use `fuzukue-server research-harness writing --root DIR` followed by the operation. An exported skill can use the executable in `fuzukue-server-path.txt`. Run `fuzukue-server research-harness writing --help` for the command list. Use `init DIR` only for a new harness. The Rust commands cover the bundled cards, reader, exemplar, reference and build helpers without a Python runtime.

1. Arrange cards in `structure.yaml`. Give sections, statements and displays labels and use those labels in cross-references, including headings. Check the reading page against the rendered TeX.
2. Compare like passages against an explicitly chosen exemplar. Save applicable rules in `style.toml`. Use `exemplar` and discuss changes in proof or sentence structure before revising flagged passages.
3. Use `check` for dependencies, reference diagnostics and fingerprints, and `load` for proof-reading indicators. Keep local proof steps in the proof and position reusable lemmas close to their use.
4. For an existing card, use `inspect ID` to get its exact Markdown and revision. Send a draft body with the original front matter to `preview-edit ID --revision SHA256`. Review the diagnostics and affected cards with the author. Add `--review` for an exact line change and the numbered HTML fragment of a valid draft. Keep the compact response for routine checks. Use `save-edit` with the same revision once the edit is approved. If the source changed, reopen the card and reconcile the draft before saving. Use `save-comments NAME` to store copied review notes in a new file. See the [editor reference](references/outputs-and-editor.md).
5. For prose tied to a method computation, cite evidence with `evidence: [method:card-id]`. Run `check` for cross-harness evidence. On `STALE`, inspect the citing card, compare the claim with the changed evidence and use `anchor ID --revision SHA256` with that card's inspected revision after rereading. Reopen the card before subsequent edits.
6. Refresh the private preview with `watch --no-pdf --once` or send one batch to the hook. Reserve `build --no-pdf` for a reviewed manual rebuild. Read the updated argument, references and diagnostics before reporting.

Keep private samples, code outputs and review notes in the workspace with the author's access controls.

When the author asks for an interactive local editor, use `fuzukue-server research-harness studio writing --root DIR ID...` with the requested cards. Omit the IDs to browse all cards in that harness. Keep the printed URL private and open it locally. The editor previews the numbered draft, impact and changes after a short pause. Only the save button publishes a validated edit against the inspected revision. Comments are separate new files. Stop the foreground session with Ctrl+C. See the [editor reference](references/outputs-and-editor.md) for conflict recovery.

For one batch of edits on a trusted local deck, pipe a JSON event to `fuzukue-server research-harness writing --root DIR hook --no-pdf`. Example when run from the deck directory.

```sh
printf '%s\n' '{"paths":["structure.yaml","cards/def/sample.md"]}' | fuzukue-server research-harness writing --root . hook --no-pdf
```

The hook also accepts the successful `save-edit` JSON directly. It checks the saved revision before refreshing. Ordinary event paths are relative to the caller or the event's `cwd`. Only the explicit deck can be rebuilt. A repeated event for current outputs does no writing. Review any changed configuration, edited output, shared HTML index or older unstamped output before a manual build. Never schedule a background process without a request.

For a trusted local deck, use an explicit `--root DIR` and `watch --no-pdf` for foreground TeX and HTML refresh. It groups rapid edits, protects hand-edited outputs, runs no PDF builder and exits on harness configuration changes. One active watcher per deck is enough. Check the changed settings before restarting. Stop it with Ctrl+C. Keep PDF builds explicit.

For a requested PDF of a trusted manuscript, use `build --typeset pdflatex` for the included English preamble or `build --typeset uplatex` for Japanese. This path ignores custom builder commands. With pdfLaTeX or simple upLaTeX and pLaTeX documents add `--incremental` for repeat builds with stable fonts, packages and external inputs. Use `build --verify-pdf` for read-only checks without TeX. See [checked PDF builds](references/outputs-and-editor.md#checked-pdf-builds).

`fingerprints` returns a JSON mapping of fact card IDs to statement and proof digests. Save it to a new local file and supply it explicitly to the Literature export when checking authored anchors. Refresh this file after editing the cited facts.
