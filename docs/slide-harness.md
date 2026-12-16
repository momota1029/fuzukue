# Slide harness

Work on a copy of the sample workspace with the [Slide skill](../skills/slide-harness/SKILL.md). The initial check reports unanchored inputs. Review them before the anchor step. The export destination must be unused and its parent directory must exist.

```sh
fuzukue-cards --root examples/lab slide check slides/levy-talk
fuzukue-cards --root examples/lab slide anchor slides/levy-talk --all
fuzukue-cards --root examples/lab slide check slides/levy-talk
fuzukue-cards --root examples/lab slide export slides/levy-talk --out talk.tex
fuzukue-cards --root examples/lab slide map slides/levy-talk --tex talk.tex
```

The commands above require only the Rust binary. To refresh selected inputs, replace `--all` with IDs such as `lf:def-mm-space tex:motivation.tex`. The CLI reads local and namespaced cards through `Graph::load_deck` and checks manuscript ranges through `reading_sync`. It preserves extra top-level fields in the anchor JSON, including review notes. Changes to a tracked manuscript hash need reconciliation at the source before anchoring. An anchor covers one input. Layout and title changes require review and a fresh export.

## Locate fragile frames

Beamer collects a fragile frame and reads its content back when it reaches `\end{frame}`. The opening line can resolve to the preceding page. The exporter records line positions while emitting each frame, including multi-line content, provenance comments and fragments. `map` checks current revisions and compares the TeX bytes with a fresh in-memory rendering before returning the map. It never edits the export.

Each JSON entry includes `ids` in source order, `title`, `first_line` for source inspection and `synctex_line` for forward lookup. The title page has no entry. A group shares one lookup and repeated cards get a separate position on each occurrence. All lines and PDF pages are one-based.

With a matching compiled PDF and SyncTeX sidecar, run the following command.

```sh
fuzukue-cards --root examples/lab slide map slides/levy-talk --tex talk.tex --pdf talk.pdf
```

This calls `synctex view` on each closing line and returns sorted, distinct `pages` from the hits. A missing tool, failed query, empty result or invalid page fails the command. Without `--pdf`, pages are omitted. Never infer a page from frame order because overlays can change the page count. A lookup cannot establish that the PDF and sidecar are current. Retain the original review files when regenerating a deck.

## Existing Markdown talks and HTML reviews

For the Markdown PLAN format, pass the talk's configuration file in place of a deck directory. The packaged executable also accepts the prefix `fuzukue-server research-harness slide --root WORKSPACE`. Each check runs locally. Pass `--pdf FILE` to a PLAN check only when the Beamer PDF carries slide labels and `pdfinfo` is available.

```sh
fuzukue-cards --root WORKSPACE slide check TALK/slide-harness.toml --html
fuzukue-cards --root WORKSPACE slide anchor TALK/slide-harness.toml intro result --html
fuzukue-cards --root WORKSPACE slide check TALK/slide-harness.toml --html --pdf TALK/talk.pdf
fuzukue-cards --root WORKSPACE slide preview TALK/slide-harness.toml --out TALK/review.html
```

Inspect changes before updating named slide IDs. Use `--all` only after reviewing the whole PLAN. It removes obsolete entries, stopping if a removed frame has extra metadata. Unknown IDs, missing sources and unsupported versions fail without replacing the anchor file. The HTML comments under `reviews/html-comments/` remain separate.

The PLAN uses consecutive numbered entries with a backticked Slide ID and either a Structural reason or comma-separated, backticked Evidence references. The configuration paths below resolve relative to the TOML file, within the workspace.

```toml
plan = "PLAN.md"
[sources.paper]
kind = "writing"
path = "../Manuscript"
[sources.demo]
kind = "method"
path = "../Algorithm"
[sources.math]
kind = "book"
path = "../local/Book"
route = "course"
[sources.survey]
kind = "literature"
path = "../Corpus"
[sources.survey.evidence]
article = "paper"
code = "demo"
[sources.diagram]
kind = "file"
path = "diagram.svg"
[html]
slides = "fragments"
style_card = "style.md"
stylesheet = "talk.css"
assets = ["diagram"]
```

### Verify sources

File and direct Writing inputs use SHA-256 over the file bytes. The same locator is resolved once per check. Anchoring takes a second snapshot before writing. A mismatch stops the update. Additional review fields and the HTML comment directory remain in place.

- A Book reference such as `math:claim` needs a route. The version includes the selected proof, required facts, conventions and well-definedness obligations. The checker follows route includes, deferred and appendix proofs, and B5 borrows across routes. It rejects missing prerequisites, ambiguous proofs, cycles, repeated route includes and stale upstream pins. Book fingerprints use the recognized Japanese or English A1–A6 template sections, including the imported body. Review-only sections such as Caution and Remarks stay outside the version. Unrecognized sections require manual review.
- Method steps include the selected code lines. Runs require a successful existing `runs/ID.json` with matching command, working directory and file hashes. A changed output fingerprint invalidates the slide anchor. No command is executed. A claim with `book_basis` must match the current version of the selected Book proof and its dependencies. In the Method manifest, set `[book_harnesses.math]` with `root = "local/Book"` and `route = "course"`. This root is workspace-relative.
- A Method locator such as `demo:intro--claim--cost` selects statement `cost` from the unique mapped passage `intro`. Set `[reader].claim_readings` in the Method manifest to a YAML file inside the Method project. The version covers the passage location, statement, transitive prerequisites and the evidence links used by those statements. Run the Method checker separately to validate formula syntax and reader requirements.
- Literature versions include local claims, records, searches and transitive evidence. For an external reference such as `article:lemma`, explicitly bind its namespace in `[sources.survey.evidence]` to a local Writing or Method source alias. Writing facts use the normalized Statement and Proof for this cross-project reference. The checker never runs commands in the imported Literature manifest. A missing binding or stale pin stops the update. Missing Literature pins produce a separate diagnostic.

### Review offline

With `--html`, the checker reads static `SLIDE-ID.html` fragments in PLAN order, checks the two optional style files and fingerprints referenced images using the legacy `src="/html/asset/diagram"` convention. A `data-from="intro#proof"` element tracks the complete earlier element marked `data-target="proof"`, including its nested content. A change can make several slides stale. A partial HTML trial can omit frames. The checker requires balanced markup and rejects raw script and style elements. Omitting `--html` on check and anchor leaves existing HTML versions untouched.

The `preview` command requires current PLAN, evidence and HTML anchors. Choose a fresh HTML filename outside the fragment directory. The output includes the available fragments in PLAN order, their original sequence numbers, source locators and declared images. It uses a built-in print stylesheet, plain text and a limited set of formatting elements. Project styles are checked for changes and omitted from the output. Links lose their destinations. Raw math stays in source form. Images are embedded as data URLs, limited to 16 MiB each and 96 MiB of accumulated output at each image. A missing or external image stops the preview. No server, script, remote font or MathJax is needed.

Keep the snapshot private. It includes the visible content and original image bytes. PLAN speaker notes and separate review comments stay out of the file. Text inside fragments remains visible even if the original project CSS would hide it.

## Compatibility and limits

The CLI accepts the existing renderer's `sections[].frames` and older `items` spelling. Title precedence is `[slides].title`, outline title, then deck title. `DeckConfig` accepts the usual `deck.toml`, `cards.toml` and `harness.toml` manifests with `kind = "slides"`. It uses the configured theme, aspect ratio and macro tables.

The CLI inlines source fragments. Markdown bodies are included verbatim. The separate manuscript builder uses TeX inputs and theorem wrappers, so its generated files have different line positions. PDF compilation, PDF audit, reverse search and editor navigation stay with that workflow. There is no converter for arbitrary historical slide scripts or their comment stores in this snapshot.
