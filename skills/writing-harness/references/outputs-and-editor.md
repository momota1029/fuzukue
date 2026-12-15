# Edit and preview Writing cards

Use the standalone native command from Fuzukue or a local terminal. Set `SECRETAIRE` to the absolute binary path, available in `secretaire-path.txt` alongside an exported skill. Pass the standalone harness directory before the operation.

```sh
"$SECRETAIRE" research-harness writing --root "$harness" inspect toy-result
"$SECRETAIRE" research-harness writing --root "$harness" preview-edit toy-result --revision "$revision" < draft.md
"$SECRETAIRE" research-harness writing --root "$harness" save-edit toy-result --revision "$revision" < draft.md
"$SECRETAIRE" research-harness writing --root "$harness" save-comments reader-round < comments.md
```

- `inspect` returns JSON with `id`, harness-relative `path`, exact UTF-8 `content` and `revision`. The revision is the SHA-256 of the entire source, including line endings and metadata. It is independent of the fact fingerprint used by `anchor`.
- For `preview-edit` and `save-edit`, pass the full draft as UTF-8 on stdin. Keep the original YAML front matter byte for byte and edit the body. `preview-edit` validates the draft in memory and returns JSON with `revision`, `draft_revision`, `valid`, `diagnostics`, `affected_facts` and `affected_prose`. The impact list follows local `requires` and `explains` links conservatively, including the edited prose card when applicable. The preview uses the existing local checker, including stale fact anchors, style, and reference diagnostics. Run `check` separately to resolve cross-harness evidence and dependencies and to check build stamps.
- `save-edit` checks the revision and validates the draft again. Validation errors block the save. Warnings stay available in `preview-edit`. A successful save returns JSON with `id`, `path`, the resulting `revision` and `changed`. Validation errors from the checker return the preview report and exit 1. Malformed input, path errors and revision conflicts return a diagnostic on stderr and exit 1. On `EDIT-CONFLICT`, inspect the current source and merge your draft before retrying.
- Card and review writes use staged file publication. Concurrent `save-edit` calls serialize within a card directory. When working with external editors or commands, coordinate writers since they may publish independently of the editor lock. The revision covers the selected card only. Review files and other cards are preserved. The editor operates on regular files under the selected harness and rejects linked paths and traversal. Use the actual filesystem path when the harness is reached through a symlink.
- `save-comments` takes the copied comment text as UTF-8 and creates `reviews/NAME.md`, using a lowercase ID-style name. It returns the new relative `path`. Use a fresh name for each export. Include the quote, card ID and relevant revision in the notes when useful for later review.

The editor covers body edits to existing standalone cards. Use `new` for scaffolding and `anchor` after rereading evidence. Metadata edits require a separate source edit. Browser comments remain available via session storage and clipboard export. The CLI saves that export on request and runs entirely as a local process.

## Build the writing preview

Use `secretaire research-harness writing build --no-pdf` with an existing author-led harness or create one with `init`. The build checks the cards before writing TeX, a card viewer and the reading page. It records input fingerprints so `check` can report `OUTDATED` after edits. Native fuzukue decks use `build_paper` for manuscript production.

For a standalone PDF, configure a local build command. Install MacTeX on
macOS to supply `latexmk` and its engines. The preview checks PATH, the
standard Homebrew binary directories, and `/Library/TeX/texbin`.

```toml
[build]
tex = ["cards.tex"]
pdf_command = ["latexmk", "-pdf", "{tex}"]
```

Use the engine matching the preamble. The command can substitute `{tex}`, `{harness}` and `{python}`. The last placeholder calls `python3` and requires it only when you configure a Python builder. Review any configured command before running a build. Open the generated `html/read.html` from a private location. Edit the source cards and rebuild when incorporating comments.
