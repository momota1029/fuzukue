# Research harness command migration

The released `fuzukue-server` binary embeds the card templates, method scaffolds and HTML comment layer. Run `fuzukue-server research-harness --help` for the command families. A release installation can export the skills and native assets with `fuzukue-server research-harness export-skills DIR`. Each harness export includes a `fuzukue-server-path.txt` pointing to the binary that exported it. Use that path if the server's launcher omits `fuzukue-server` from PATH.

| Entry point | Commands |
|---|---|
| `fuzukue-server research-harness method [--root DIR]` | `init`, `check`, `status`, `anchor`, `set-status`, `run`, `html`, `reader`, `textbook`, `list`, `show`, `search`, `new`, `excerpt`, `rounds`, `closure`, `impact`, `graph`, `fingerprints` |
| `fuzukue-server research-harness writing [--root DIR]` | `init DIR`, `check`, `build`, `watch --no-pdf`, `hook --no-pdf`, `fingerprints`, `render`, `read`, `anchor`, `load`, `html`, `exemplar`, `status`, `graph`, `impact`, `terms`, `new`, `inspect`, `preview-edit`, `save-edit`, `save-comments` |
| `fuzukue-server research-harness comment-layer PAGE` | `--lang TAG`, `--out FILE` |
| `fuzukue-cards --root WORKSPACE book` | `structure`, `excerpt`, `course-structure`, `set-owner`, `save`, `sync`, `plan-lesson`, `preflight`, `compare-readers`, `split-reader`, `check-truth-tables` |
| `fuzukue-cards --root DIR literature` | `status`, `check`, `compare --json`, `ledger`, `import`, `screen`, `record`, `queue`, `show`, `search`, `diagram`, `search-diff`, `review-input`, `record-review`, `fingerprints`, `closure`, `impact`, `export` |
| `fuzukue-cards --root WORKSPACE slide` | `check`, `anchor`, `export`, `map`, `preview` |

These commands run without Python. Method `run` executes the command recorded in the run card. Method `html` uses Pandoc for MathML and displays the TeX source when Pandoc is unavailable. Writing `build` runs an external PDF builder when one is configured and PDFs are enabled. The method and writing references describe the arguments and file formats. [Method reference](../skills/method-harness/references/harness.md), [writing reference](../skills/writing-harness/references/cards.md)

The packaged `fuzukue-server research-harness` command also runs `book`, `slide` and `literature` in-process. Move the root flag after the family name, as in `fuzukue-server research-harness book --root WORKSPACE structure BOOK`. For Literature use a relative corpus root and consult the [Literature skill](../skills/literature-harness/SKILL.md) for the ledger operations. All five exported skills include the path to this executable.

- For Book extracts, verify inherited page ranges against the donor's original version and confirmation record. For Method excerpts, use `--plan` to check a section, proof, equation or code line before rendering.
- For trusted Writing decks, `build --typeset pdflatex --incremental` reuses verified PDFs per output. Plain Japanese documents using upLaTeX or pLaTeX can also qualify after verification of the DVI and converter inputs. Rebuild without this flag after changes to external fonts, packages or other untracked inputs. See [outputs and editor](../skills/writing-harness/references/outputs-and-editor.md).
- For Literature, `fetch crossref|openalex|pubmed|pmc --query TEXT --out NAME` and `fetch pubmed|pmc --ids ID[,ID...] --out NAME` only preview the request by default. A public selection needs explicit authorization and `--online`. Review the file and import separately.

Use `method --root DIR run ID --preview` to inspect a selected run, then `run ID --approved-plan SHA256` only after approval of the exact command. The token covers the executable, working directory, cards, declared files, configuration and previous record. The unflagged form executes immediately. A separate `comment-layer PAGE --out COPY` requires a fresh destination.

The standalone Book CLI exports ordered structure, course outlines and excerpts with card coordinates and manuscript hash status. Use `--route SLUG` for legacy pool cards and route outlines. Legacy body and owner edits require the inspected revision. A route copy requires a fresh destination. [Book reference](book-harness.md#構成抜粋講義ノートのための-cli)

The Slide CLI checks revisions, writes Beamer source and maps exported frames to one-based SyncTeX query lines. Only `map --pdf` needs an external `synctex` executable. [Slide reference](slide-harness.md)

## Worker setup

Run `fuzukue-server research-harness export-worker-skills NEW_DIR` on the worker host. It creates five single-file skills for the current OS. The default executable is the one running the export. For versioned deployments, add `--launcher /absolute/path` to use a trusted launcher that already supplies the `research-harness` argument. Keep the launcher available to the worker. Review the generated files and install only the desired skill directories under the server’s `skills/`. Check for project overrides first. Export to a fresh directory when upgrading.

On Mac Dev, use `scripts/build-research-launcher.sh NEW_PATH` to build a signed local launcher. For a new installation use `~/.fuzukue-dev/research-harness` as the destination. For upgrades, keep the old launcher until you have checked the new one. An integrated release uses `fuzukue-server`. Rolling back selects the standalone executable only for legacy manifests. Leave existing custom launchers untouched. The launcher checks the current version and SHA-256 in the local Dev manifest on each invocation. It ignores pending builds.

```sh
cli="$HOME/.fuzukue-dev/research-harness"
"$cli" export-worker-skills ./worker-skills --launcher "$cli"
"$cli" guide method
```

Check a deployed bundle with `fuzukue-server research-harness audit-skills --assets DIR --workers WORKERS`. If the guides were exported for a launcher, add the same `--launcher ABSOLUTE_PATH`. Both directory checks are optional. This read-only command compares bytes, rejects symlinks and unexpected files inside managed skills, and reports counts and a bundle digest. It ignores unrelated skills in the same profile. It runs only on request or during the package smoke test.

Literature supports local `comments`, ordered `excerpt` selections and a read-only `grounding CLAIM...` report. Only the selected support fields are searched. Records of human decisions remain separate. See the [Literature guide](../skills/literature-harness/SKILL.md#reader-notes-and-excerpts).

The concise instructions keep larger guides out of the initial worker snapshot. Use `fuzukue-server research-harness guide method` or `fuzukue-server research-harness guide writing references/cards.md` on demand. Only embedded Markdown is available. The detailed skill examples use the full binary command. The [Literature skill](../skills/literature-harness/SKILL.md) describes single-pass trusted deck binding with `--native-fingerprints` and offline search.

## Native Writing refresh

For explicit events, run `fuzukue-server research-harness writing --root DIR hook --no-pdf` with a JSON object on stdin, at most 256 KiB. Provide `paths` or a tool event with `tool_input.file_path`, `notebook_path` or `edits[].file_path`. An optional `cwd` resolves relative event paths. All events in one invocation share a single deck lock and build. This synchronous operation never starts a daemon or PDF builder. Use a trusted local deck with ordinary files and in-deck inputs and outputs. Keep shared `html_index` builds manual. The hook rejects configuration events and protects edited or untracked outputs. Builds now stamp the output SHA-256 and optional section limit in addition to the source hash. Review older output before a first manual rebuild.

Run `fuzukue-server research-harness writing --root DIR watch --no-pdf` on a trusted local deck. The foreground watcher coalesces changes to card and build inputs, waits for a stable source hash and skips unchanged cycles. It stops if the harness configuration changes and never invokes the PDF builder. Stop it with Ctrl+C. After a rejected edit, correct the input and the next stable revision will be retried. Use `fingerprints` for a local JSON map of statement and proof hashes when exporting linked literature.

## Native Writing editor

`inspect` returns a card's source and full content revision. `preview-edit` checks a draft from stdin with the local diagnostics and dependency graph. `save-edit` accepts a deliberate body edit against the inspected revision and preserves the front matter and review files. `save-comments` stores copied review text as a new file under `reviews/`. Fuzukue can invoke these commands as subprocesses using the packaged binary and JSON responses. Rendering, checking cross-harness evidence, and refreshing anchors remain explicit operations. The static reader exports comments through the clipboard. [Writing editor reference](../skills/writing-harness/references/outputs-and-editor.md)

The binary embeds the Writing templates, native reader and viewer HTML, and comment layer. A clean skill export contains no legacy Python modules. Existing project copies stay in place. Keep them until any project-specific commands and external tools have been checked. The editor uses the packaged Rust binary alone and runs no child processes. PDF generation and Pandoc remain dependencies of the separate rendering workflows when configured.

`cargo test --locked --offline -p fuzukue-server --test writing_editor --test research_harness_parity -- --nocapture` exercises the built executable with an empty PATH and synthetic fixtures.

## Native method reader

`fuzukue-server research-harness method --root DIR reader --route NAME [--out DIR]`
builds a full edition when `[reader].translation` is declared. The edition contains
`index.html`, `faithful.html`, `code.html` and raster assets in paper order.
The default directory is `out/NAME-reader` under the method root. The command checks
passages, claim and walkthrough fingerprints, and saved run records. It reads local data
and starts zero subprocesses. It stages the edition before publishing it and checks the
previous manifest before replacing existing output.

The native edition retains MathML in translation fragments and shows escaped card TeX.
With a matching source digest and a paragraph ledger, `[reader].source_regions` supplies PDF rectangles for local page crops. Evidence-level folding and arbitrary external fact pages remain limited. The output uses the native styling and evidence pages.
Input fragments use balanced static HTML. Translation files and figure assets stay inside
the harness, with workspace-scoped paths also available for source files, code and proof decks.
Use a fresh output directory when switching from the legacy reader. Replacement of an
existing edition uses atomic directory exchange on Linux and macOS.

When `[reader].translation` is absent, the command automatically builds a route-only
edition in `out/NAME-route-only`. It follows included routes in their listed order
before each including route, visits a shared include once, and keeps the order of
sections and card occurrences as declared. The edition shows the selected routes'
maps and findings, linked cards, recorded source positions, available proofs, code
ranges and saved run freshness. Missing links and invalid passage order produce
diagnostics. Invalid route structure, parse errors and unsafe paths stop publication.
Paper order and translation coverage require a declared translation manifest.
An invalid declared manifest stays on the full-edition error path.

Route-only `--out` destinations must be under the harness's `out/` directory.
Each edition has its own management manifest. Regeneration protects existing full
editions, unmanaged directories and modified files. Reader builds render from local
files and inspect saved run records without executing the recorded commands.

Run the synthetic tests with `cargo test --locked --offline -p fuzukue-server --test method_reader -- --nocapture`.
The timing line measures a CLI invocation with an empty PATH and excludes compilation
and fixture creation.

## Python reference code in the source checkout

- The original `cards.py` and `method.py` interfaces remain available for legacy callers and parity references. A run or builder that explicitly uses `{python}` invokes `python3`.
- Source setup with `scripts/setup-unix.sh` and the older `scripts/install-server.sh` release installer still require Python 3.8+. The generated `website-preview` recipe instructions use `python3 -m http.server` for optional local serving.
- Maintainer workflows still use Python for `scripts/shot.sh` and its fixtures, CLI isolation checks, the app icon generator, `tools/harness-ab/ab.py`, release metadata and smoke tests, and recipe staging scripts.

## External programs on macOS

Rendering and PDF checks use the following local tools. Commands look for executable files on PATH and then in both Homebrew binary directories (`/opt/homebrew/bin`, `/usr/local/bin`) and MacTeX's `/Library/TeX/texbin`. The current architecture's Homebrew directory is tried first among the defaults. `HOMEBREW_PREFIX` supports a custom installation. These fallback paths also reach PDF builder subprocesses. A required tool that is missing produces a diagnostic that names the package to install.

- `pandoc` renders MathML for previews that use it. Install it with `brew install pandoc`. [Homebrew formula](https://formulae.brew.sh/formula/pandoc)
- `pdftoppm` renders original PDF regions, and `pdftotext` extracts locations and text. Install them with `brew install poppler`. [Homebrew formula](https://formulae.brew.sh/formula/poppler)
- Install MacTeX for `latexmk`, `lualatex`, `pdflatex` and `xelatex` if your PDF build calls them. The [writing build reference](../skills/writing-harness/references/outputs-and-editor.md) describes how to choose a builder. [MacTeX](https://tug.org/mactex/)

## Upstream mapping

The upstream source is [labo-skills PR #19](https://github.com/momota1029/labo-skills/pull/19), originally imported in fuzukue commit `d51c7ae`. Attribution is recorded in [THIRD_PARTY_NOTICES](../THIRD_PARTY_NOTICES). The paths below omit each skill's `scripts/` prefix.

| Upstream file | Rust code or remaining implementation |
|---|---|
| `method-harness/method.py` | `crates/fuzukue-server/src/research_harness/native/method.rs` and its submodules implement the native method commands. |
| `method-harness/book_links.py` | Native passage checks and reader excerpts use the shared card-facts loader in `research_harness.rs` and compute the book closure version in `native/method/check/passages.rs`. |
| `method-harness/claim_readings.py`, `closed_formula.py`, `lineage.py`, `passages.py` | Native checks, anchor operations and the reader share `native/method/check`. |
| `method-harness/method_reader.py`, `source_images.py` | The native edition uses `native/method/reader.rs`. The Python scripts are behavior references, including legacy PDF region rendering. |
| `writing-harness/cards.py` | `crates/fuzukue-server/src/research_harness/native/writing.rs` and its submodules implement the standalone writing CLI. |
| `writing-harness/comment_layer.py` | `crates/fuzukue-reading/src/html.rs` and the CLI in `crates/fuzukue-server/src/research_harness/native.rs` replace the executable entry point, embedding the original JavaScript. The Python module remains an import for the Python preview. |
| `writing-harness/pipeline.py` | Input hashes and stamps live in `native/writing.rs`. Build orchestration and outdated diagnostics live in `native/writing/build.rs` and `check.rs`. |
| `writing-harness/external_tools.py` | The optional PDF builder uses `fuzukue_reading::external::external_command_for`. Use `build --no-pdf` to bypass the configured program. |
| `writing-harness/exemplar.py`, `reader.py`, `xref.py` | `native/writing/style.rs`, `html.rs`, `paper.rs` and `xref.rs` implement the phrase checks, reader, numbering and references. The reader and viewer HTML are embedded from `skills/writing-harness/assets`. |
| `paper-structure`, `paper-writing` | These skills have prose and settings files. They have no bundled scripts. |

## Parity fixtures and differences

The Rust integration test `crates/fuzukue-server/tests/research_harness_parity.rs` uses synthetic fixture data captured from the Python commands at `62dc075`. The writing story template hash reflects the new CLI name. It compares exit codes and stdout, checks generated artifact hashes, and compares the exported graph as decoded YAML. It runs the shipped entry point with an empty PATH. The live differential suites `tests/test_native_writing_harness.py` and `tests/test_native_method_harness.py` run the native and Python commands on separate synthetic fixtures. They compare CLI results, generated TeX and HTML, anchors as decoded YAML, and build stamps and run records apart from the metadata differences below. The legacy method checker fixtures also exercise the native checks. Set `FUZUKUE_SERVER_BIN` to the Rust binary to include these comparisons.

- The native argument parser prints usage for the new command name. Use full option names. Rust filesystem and parser diagnostics replace Python exceptions and tracebacks, and include the failing path where available.
- Both CLIs use PyYAML-compatible scalar resolution and merge keys. Rust parser diagnostics replace PyYAML syntax errors. The generated writing graph preserves its v1 fields and values with Rust YAML formatting.
- Both `anchor` commands and method `set-status` edit their fields while preserving surrounding YAML and Markdown. They validate the updated mapping before atomically replacing the file. An update that would break a YAML alias fails with a diagnostic.
- Method `run` records the same exit status, output and file fingerprints. Native records omit the Python interpreter version. The native command resolves tools on the macOS fallback paths and terminates subprocess groups on timeout.
- Method claim-reading checks use a deterministic passage order for the per-section limit on main claims. The native formula validator bounds nesting depth at 128.
- Writing style patterns use the Rust regex engines. Standard patterns, lookarounds and backreferences are supported. Python-specific regular expression syntax can produce a pattern error. The exemplar n-gram size accepts nonnegative integers.
- HTML previews escape metadata and inline JSON, whose object keys may be ordered differently. Build stamps record the source hash at command start so mid-build edits leave the outputs marked outdated. Native stale-output diagnostics point to the native build command.
- Creation uses exclusive file opens, protecting existing files that appear after the initial existence check. The command refuses to overwrite a same-path file even when its card metadata cannot be parsed.
- The comment layer escapes `<` in the language string so HTML in an option cannot close the inline script. The standalone entry point is now the Rust command.
- Missing external programs produce installation diagnostics. Optional MathML conversion and PDF margin checks retain their fallbacks.
