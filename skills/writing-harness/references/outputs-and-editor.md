# Edit and preview Writing cards

Use the standalone native command from Fuzukue or a local terminal. Set `SECRETAIRE` to the absolute binary path, available in `fuzukue-server-path.txt` alongside an exported skill. Pass the standalone harness directory before the operation.

```sh
"$SECRETAIRE" research-harness writing --root "$harness" inspect toy-result
"$SECRETAIRE" research-harness writing --root "$harness" preview-edit toy-result --revision "$revision" --review < draft.md
"$SECRETAIRE" research-harness writing --root "$harness" save-edit toy-result --revision "$revision" < draft.md
"$SECRETAIRE" research-harness writing --root "$harness" save-comments reader-round < comments.md
```

- `inspect` returns JSON with `id`, harness-relative `path`, exact UTF-8 `content` and `revision`. The revision is the SHA-256 of the entire source, including line endings and metadata. It is independent of the fact fingerprint used by `anchor`.
- For `preview-edit` and `save-edit`, pass the full draft as UTF-8 on stdin. Keep the original YAML front matter byte for byte and edit the body. `preview-edit` validates the draft in memory and returns JSON with `revision`, `draft_revision`, `valid`, `diagnostics`, `affected_facts` and `affected_prose`. The impact list follows local `requires` and `explains` links conservatively, including the edited prose card when applicable. The preview uses the existing local checker, including stale fact anchors, style, and reference diagnostics. Run `check` separately to resolve cross-harness evidence and dependencies and to check build stamps.
- Add `--review` to `preview-edit` to get `change`, a single replacement span with a one-based starting `line` and exact `before` and `after` strings including line endings. Unchanged drafts return `null`. A valid draft also includes `html`, a fragment with reader numbering, statement, proof, additional sections and reference links where applicable. The command publishes no files and starts no server. Omit the flag to keep the response small.
- `save-edit` checks the revision and validates the draft again. Validation errors block the save. Warnings stay available in `preview-edit`. A successful save returns JSON with `id`, `path`, the resulting `revision` and `changed`. Validation errors from the checker return the preview report and exit 1. Malformed input, path errors and revision conflicts return a diagnostic on stderr and exit 1. On `EDIT-CONFLICT`, inspect the current source and merge your draft before retrying.
- Card and review writes use staged file publication. Concurrent `save-edit` calls serialize within a card directory. When working with external editors or commands, coordinate writers since they may publish independently of the editor lock. The revision covers the selected card only. Review files and other cards are preserved. The editor operates on regular files under the selected harness and rejects linked paths and traversal. Use the actual filesystem path when the harness is reached through a symlink.
- `save-comments` takes the copied comment text as UTF-8 and creates `reviews/NAME.md`, using a lowercase ID-style name. It returns the new relative `path`. Use a fresh name for each export. Include the quote, card ID and relevant revision in the notes when useful for later review.

The editor covers body edits to existing standalone cards. Use `new` for scaffolding. Browser comments remain available via session storage and clipboard export. The CLI saves that export on request and runs entirely as a local process.

After reviewing changed facts or evidence, run `anchor ID --revision SHA256` with the citing card's latest inspected revision. The command shares the save lock, updates the fingerprint fields and leaves the Markdown body intact. The legacy `anchor ID` form has no precondition from a previous inspection. Run `check` again because dependencies are separate files. Inspect the card again before editing it. Other metadata edits require a separate source edit.

If refreshing a mapping would discard a YAML comment between entries, the command stops without saving. Keep the note with the review and reconcile that field explicitly. New explanation cards quote numeric fingerprints so legacy YAML readers keep them as strings.

To prepare a separate review copy of an existing HTML page, use `fuzukue-server research-harness comment-layer PAGE --out COPY.html` with a fresh destination. The command rejects an existing destination. Omitting `--out` modifies the input page in place. Export any open comments before replacing a generated page.

## Optional local browser editor

Run the editor only when the author requests it. The command stays in the foreground.

```sh
"$SECRETAIRE" research-harness studio writing --root "$harness" toy-result introduction
```

Only the listed card IDs can be opened or edited. Omit them to offer all current cards. The checker still reads the harness to report dependencies and diagnostics. To select a port, append `--port N`. The default uses an available port on 127.0.0.1. The printed URL contains a private session key after `#`. Open it locally and keep it out of logs, screenshots and chat. The page removes the key from the address bar. Use the in-page reload button or reopen the full URL after a browser refresh.

1. Choose a card. The body is editable and the original YAML is kept separately. Pause typing for 750 ms or select **下書きを検査** to run the native draft checker. Compare the reported change, warnings, affected cards and rendered fragment. A draft stays unsaved until **本文を保存** succeeds. Requests, including the JSON wrapper, are limited to 2 MiB.
2. On `EDIT-CONFLICT`, copy the draft to a private location before choosing **読み直す**. Merge the edit into the current card and inspect the new preview. Opening another tab does not grant a fresh revision to an older draft.
3. For a saved version, use **コメントを書く**. Select preview text and choose **選択箇所を引用** or enter a quote. **新規コメントを保存** creates a new `reviews/review-*.md` with the card ID and revision. Keep earlier files.
4. Stop with Ctrl+C. The session starts no PDF builder, hook or watcher. Review changed sources before regenerating outputs. Use the CLI for new cards, metadata, evidence checks and anchors.

## Refresh a trusted local manuscript

Use the Fuzukue editor or the revisioned operations above for the card. For the manuscript and browser comments, open the private generated `html/read.html` and `html/index.html`. No separate web editor process is needed.

For one approved edit, the hook accepts the exact JSON returned by a successful save. Keep the save result even if the refresh fails. The card and the generated outputs are separate operations.

```sh
receipt=$("$SECRETAIRE" research-harness writing --root "$harness" save-edit toy-result --revision "$revision" < draft.md) &&
  printf '%s\n' "$receipt" | "$SECRETAIRE" research-harness writing --root "$harness" hook --no-pdf
```

An unchanged save needs no refresh. A stale receipt fails with `EDIT-CONFLICT`. For several edits or a metadata refresh, run `watch --no-pdf --once` once after the batch. Both paths use the same output lock and compare the hashes of generated TeX and HTML before writing. They preserve hand-edited files and refuse shared HTML indexes or outputs without matching stamps. Inspect those files before choosing a manual build.

For a foreground session, run `watch --no-pdf` with the same explicit root. It listens for changes to the cards, structure, style rules and configured manuscript inputs. It groups writes after 350 ms of quiet and checks again every 30 seconds for missed changes. If native filesystem notifications cannot start, it reports the fallback and checks manuscript file names, sizes and timestamps once per second. Recheck the settings before restarting after `harness.toml` changes. Stop with Ctrl+C. Hooks and watches do not start external builders. Run a full `check` after changes to evidence in another deck.

## Checked PDF builds

Use these commands for trusted sources after the author requests a PDF. A build runs local TeX programs. The second command verifies the saved edition without calling external tools. Prefer it for repeated checks.

```sh
"$SECRETAIRE" research-harness writing --root "$harness" build --typeset pdflatex
"$SECRETAIRE" research-harness writing --root "$harness" build --verify-pdf
```

- Install TeX Live or MacTeX with the manuscript's packages. Use `pdflatex` for the included English preamble, `uplatex` for the Japanese one, or a matching `lualatex`, `xelatex` or `platex` for a custom preamble. Japanese DVI builds also require `dvipdfmx`. Use the explicit engine even when a custom `pdf_command` is configured. This path ignores custom commands and respects `pdf = false`.
- The build checks the cards, renders up to 32 configured TeX targets, and stages each PDF separately. It uses the harness as the working directory, disables shell escape, runs bibliography and conversion tools when needed and allows up to six TeX passes. A subprocess has a 120-second limit. Use deck-relative paths for local inputs. Review the source before building. This is not a TeX sandbox.
- Unresolved references, engine failures and invalid PDFs prevent publication. After all targets pass, the command publishes TeX and HTML when needed, then PDFs alongside their TeX targets. Each file has an individual revision check. Concurrent external writes or an interrupted publication may require recovery. Resolve any conflict with the author before rebuilding. Keep earlier unstamped PDFs, annotated copies and shared HTML indexes separate.
- Verification compares the current cards, configuration, TeX and HTML output stamps, regenerated TeX, recorded local TeX inputs, PDF SHA-256 and page counts. It reports each PDF and card warnings as JSON. A mismatch returns failure. This check does not attest to system packages, fonts, unrecorded external dependencies, typography, mathematical correctness or reviewer approval. Inspect the final pages separately.

### Repeat PDF builds

When the author needs updated PDFs and the external inputs are stable, choose the engine matching the manuscript.

```sh
"$SECRETAIRE" research-harness writing --root "$harness" build --typeset pdflatex --incremental
# For the included Japanese preamble
"$SECRETAIRE" research-harness writing --root "$harness" build --typeset uplatex --incremental
```

The command checks all targets before publishing. It leaves a verified target and its stamp untouched and prints `reused, 0 passes`. A change to a recorded local input rebuilds only the targets that read it. A change to a card or another shared source invalidates the entire deck. An edited or untracked PDF blocks the batch. No auxiliary files or duplicate PDFs are kept between builds.

Reuse requires current TeX and HTML outputs, a matching PDF fingerprint and page count, and a stamp covering the source, rendered TeX, local inputs, selected engine executable and search paths.

- pdfLaTeX, upLaTeX and pLaTeX support reuse. The Japanese engines also check the `dvipdfmx` executable. Plain DVI pages and the standard Japanese template's links and metadata qualify when the converter records only the staged DVI and installed TeX resources. Image specials, unfamiliar DVI commands, local font maps or missing converter traces trigger fresh typesetting. The DVI and trace are temporary.
- LuaLaTeX, XeLaTeX, separate bibliography tools and manuscript inputs recorded outside the deck require fresh typesetting. An older receipt triggers a rebuild on the first run under these checks.
- For changed system fonts, packages, external data, newly added optional files, newly shadowed files or time-dependent content, omit `--incremental` to force a full rebuild. The option requires `--typeset ENGINE`. It never starts the configured `pdf_command`.

## Build the writing preview

Use `fuzukue-server research-harness writing build --no-pdf` with an existing author-led harness or create one with `init`. The build checks the cards before writing TeX, a card viewer and the reading page. It records input fingerprints so `check` can report `OUTDATED` after edits. Native fuzukue decks use `build_paper` for manuscript production.

Keep hand-written sources separate from generated outputs. Use a relative `.tex` name under `paper_dir` for `render --out` and build targets. The renderer refuses `main.tex`, traversal and direct collisions with the configured preamble, macros or bibliography. Generated files can be replaced on subsequent builds.

For compatibility, a plain `build` supports a configured local command and records its exit status. Use the checked workflow above when a PDF and its fingerprint must be verified. Install MacTeX on
macOS to supply `latexmk` and its engines. The preview checks PATH, the
standard Homebrew binary directories, and `/Library/TeX/texbin`.

```toml
[build]
tex = ["cards.tex"]
pdf_command = ["latexmk", "-pdf", "{tex}"]
```

Use the engine matching the preamble. The command can substitute `{tex}`, `{harness}` and `{python}`. The last placeholder calls `python3` and requires it only when you configure a Python builder. Review any configured command before running a build. Open the generated `html/read.html` from a private location. Edit the source cards and rebuild when incorporating comments.
