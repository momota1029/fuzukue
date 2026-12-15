# Research harness command migration

The released `secretaire` binary embeds the card templates, method scaffolds and HTML comment layer. Run `secretaire research-harness --help` for the command families. A release installation can export the skills and the remaining Python modules with `secretaire research-harness export-skills DIR`. Each harness export includes a `secretaire-path.txt` pointing to the binary that exported it. Use that path if the server's launcher omits `secretaire` from PATH.

| Entry point | Commands |
|---|---|
| `secretaire research-harness method [--root DIR]` | `init`, `check`, `status`, `anchor`, `set-status`, `run`, `html`, `reader`, `list`, `show`, `search`, `new`, `closure`, `impact`, `graph`, `fingerprints` |
| `secretaire research-harness writing [--root DIR]` | `init DIR`, `check`, `build`, `render`, `read`, `anchor`, `load`, `html`, `exemplar`, `status`, `graph`, `impact`, `terms`, `new`, `inspect`, `preview-edit`, `save-edit`, `save-comments` |
| `secretaire research-harness comment-layer PAGE` | `--lang TAG`, `--out FILE` |
| `fuzukue-cards --root WORKSPACE book` | `structure`, `excerpt`, `course-structure`, `sync` |

These commands run without Python. Method `run` executes the command recorded in the run card. Method `html` uses Pandoc for MathML and displays the TeX source when Pandoc is unavailable. Writing `build` runs an external PDF builder when one is configured and PDFs are enabled. The method and writing references describe the arguments and file formats. [Method reference](../skills/method-harness/references/harness.md), [writing reference](../skills/writing-harness/references/cards.md)

The standalone Book CLI exports ordered structure, course outlines and excerpts with card coordinates and manuscript hash status. Its JSON excerpts and YAML outlines require only the native binary. [Book reference](book-harness.md#構成抜粋講義ノートのための-cli)

## Native Writing editor

`inspect` returns a card's source and full content revision. `preview-edit` checks a draft from stdin with the local diagnostics and dependency graph. `save-edit` accepts a deliberate body edit against the inspected revision and preserves the front matter and review files. `save-comments` stores copied review text as a new file under `reviews/`. Fuzukue can invoke these commands as subprocesses using the packaged binary and JSON responses. Rendering, checking cross-harness evidence, and refreshing anchors remain explicit operations. The static reader exports comments through the clipboard. [Writing editor reference](../skills/writing-harness/references/outputs-and-editor.md)

The binary embeds the Writing templates, native reader and viewer HTML, and comment layer. Skill export also ships the legacy Python scripts and external-tool helper for compatibility. Legacy Python entry points require Python 3.11+ and PyYAML. The editor uses the packaged Rust binary alone and runs no child processes. PDF generation and Pandoc remain dependencies of the separate rendering workflows when configured.

`cargo test --locked --offline -p secretaire --test writing_editor --test research_harness_parity -- --nocapture` exercises the built executable with an empty PATH and synthetic fixtures.

## Native method reader

`secretaire research-harness method --root DIR reader --route NAME [--out DIR]`
builds a full edition when `[reader].translation` is declared. The edition contains
`index.html`, `faithful.html`, `code.html` and raster assets in paper order.
The default directory is `out/NAME-reader` under the method root. The command checks
passages, claim and walkthrough fingerprints, and saved run records. It reads local data
and starts zero subprocesses. It stages the edition before publishing it and checks the
previous manifest before replacing existing output.

The native edition retains MathML in translation fragments and shows escaped card TeX.
It reports legacy PDF region facsimiles, evidence-level folding and external fact page
configuration as unavailable. The output uses the native styling and evidence pages.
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

Run the synthetic tests with `cargo test --locked --offline -p secretaire --test method_reader -- --nocapture`.
The timing line measures a CLI invocation with an empty PATH and excludes compilation
and fixture creation.

## Python reference code still shipped

- The original `cards.py` and `method.py` interfaces remain available for legacy callers and parity references. A run or builder that explicitly uses `{python}` invokes `python3`.
- Source setup with `scripts/setup-unix.sh` and the older `scripts/install-server.sh` release installer still require Python 3.8+. The generated `website-preview` recipe instructions use `python3 -m http.server` for optional local serving.
- Maintainer workflows still use Python for `scripts/shot.sh` and its fixtures, CLI isolation checks, the app icon generator, `tools/harness-ab/ab.py`, release metadata and smoke tests, and the Android release and recipe staging scripts.

## External programs on macOS

Rendering and PDF checks use the following local tools. Commands look for executable files on PATH and then in both Homebrew binary directories (`/opt/homebrew/bin`, `/usr/local/bin`) and MacTeX's `/Library/TeX/texbin`. The current architecture's Homebrew directory is tried first among the defaults. `HOMEBREW_PREFIX` supports a custom installation. These fallback paths also reach PDF builder subprocesses. A required tool that is missing produces a diagnostic that names the package to install.

- `pandoc` renders MathML for previews that use it. Install it with `brew install pandoc`. [Homebrew formula](https://formulae.brew.sh/formula/pandoc)
- `pdftoppm` renders original PDF regions, and `pdftotext` extracts locations and text. Install them with `brew install poppler`. [Homebrew formula](https://formulae.brew.sh/formula/poppler)
- Install MacTeX for `latexmk`, `lualatex`, `pdflatex` and `xelatex` if your PDF build calls them. The [writing build reference](../skills/writing-harness/references/outputs-and-editor.md) describes how to choose a builder. [MacTeX](https://tug.org/mactex/)

## Upstream mapping

The upstream source is [labo-skills PR #19](https://github.com/momota1029/labo-skills/pull/19), originally imported in fuzukue commit `d51c7ae`. Attribution is recorded in [THIRD_PARTY_NOTICES](../THIRD_PARTY_NOTICES). The paths below omit each skill's `scripts/` prefix.

| Upstream file | Rust code or remaining implementation |
|---|---|
| `method-harness/method.py` | `crates/secretaire/src/research_harness/native/method.rs` and its submodules implement the native method commands. |
| `method-harness/book_links.py` | Native passage checks and reader excerpts use the shared card-facts loader in `research_harness.rs` and compute the book closure version in `native/method/check/passages.rs`. |
| `method-harness/claim_readings.py`, `closed_formula.py`, `lineage.py`, `passages.py` | Native checks, anchor operations and the reader share `native/method/check`. |
| `method-harness/method_reader.py`, `source_images.py` | The native edition uses `native/method/reader.rs`. The Python scripts are behavior references, including legacy PDF region rendering. |
| `writing-harness/cards.py` | `crates/secretaire/src/research_harness/native/writing.rs` and its submodules implement the standalone writing CLI. |
| `writing-harness/comment_layer.py` | `crates/fuzukue-reading/src/html.rs` and the CLI in `crates/secretaire/src/research_harness/native.rs` replace the executable entry point, embedding the original JavaScript. The Python module remains an import for the Python preview. |
| `writing-harness/pipeline.py` | Input hashes and stamps live in `native/writing.rs`. Build orchestration and outdated diagnostics live in `native/writing/build.rs` and `check.rs`. |
| `writing-harness/exemplar.py`, `reader.py`, `xref.py` | `native/writing/style.rs`, `html.rs`, `paper.rs` and `xref.rs` implement the phrase checks, reader, numbering and references. The reader and viewer HTML are embedded from `skills/writing-harness/assets`. |
| `paper-structure`, `paper-writing` | These skills have prose and settings files. They have no bundled scripts. |

## Parity fixtures and differences

The Rust integration test `crates/secretaire/tests/research_harness_parity.rs` uses synthetic fixture data captured from the Python commands at `62dc075`. It compares exit codes and stdout, checks generated artifact hashes, and compares the exported graph as decoded YAML. It runs the shipped entry point with an empty PATH. The live differential suites `tests/test_native_writing_harness.py` and `tests/test_native_method_harness.py` run the native and Python commands on separate synthetic fixtures. They compare CLI results, generated TeX and HTML, anchors as decoded YAML, and build stamps and run records apart from the metadata differences below. The legacy method checker fixtures also exercise the native checks. Set `FUZUKUE_SECRETAIRE` to the Rust binary to include these comparisons.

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
