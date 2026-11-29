# Research harness command migration

The released `secretaire` binary embeds the card templates, method scaffolds and HTML comment layer. Run `secretaire research-harness --help` for the command families. A release installation can export the skills and the remaining Python modules with `secretaire research-harness export-skills DIR`. Each harness export includes a `secretaire-path.txt` pointing to the binary that exported it. Use that path if the server's launcher omits `secretaire` from PATH.

| Entry point | Commands |
|---|---|
| `secretaire research-harness method [--root DIR]` | `init`, `list`, `show`, `search`, `new`, `closure`, `impact`, `graph`, `fingerprints` |
| `secretaire research-harness writing [--root DIR]` | `init DIR`, `status`, `graph`, `impact`, `terms`, `new` |
| `secretaire research-harness comment-layer PAGE` | `--lang TAG`, `--out FILE` |

These commands use neither Python nor external programs. See the [method reference](../skills/method-harness/references/harness.md) and [writing reference](../skills/writing-harness/references/cards.md) for arguments and file formats.

## Python commands still shipped

- `method.py`: `check`, `status`, `anchor`, `run`, `set-status`, `html`, and `reader`. The legacy interface also retains its existing commands for callers of the script.
- `cards.py`: `check`, `render`, `html`, `read`, `anchor`, `build`, `load`, and `exemplar`. The legacy interface also retains its existing commands.
- These scripts require Python 3.11+ with PyYAML. Method figure and PDF region rendering also uses Pillow. A local method run or configured writing PDF build can explicitly invoke Python through `{python}`.
- Source setup with `scripts/setup-unix.sh` and the older `scripts/install-server.sh` release installer still require Python 3.8+. The generated `website-preview` recipe instructions use `python3 -m http.server` for optional local serving.
- Maintainer workflows still use Python for `scripts/shot.sh` and its fixtures, CLI isolation checks, the app icon generator, `tools/harness-ab/ab.py`, release metadata and smoke tests, and the Android release and recipe staging scripts.

## External programs on macOS

Rendering and PDF checks use the following local tools. Commands look for executable files on PATH and then in both Homebrew binary directories (`/opt/homebrew/bin`, `/usr/local/bin`) and MacTeX's `/Library/TeX/texbin`. The current architecture's Homebrew directory is tried first among the defaults. `HOMEBREW_PREFIX` supports a custom installation. These fallback paths also reach PDF builder subprocesses. A required tool that is missing produces a diagnostic that names the package to install.

- `pandoc` renders book excerpts and MathML. Install it with `brew install pandoc`. [Homebrew formula](https://formulae.brew.sh/formula/pandoc)
- `pdftoppm` renders original PDF regions, and `pdftotext` extracts locations and text. Install them with `brew install poppler`. [Homebrew formula](https://formulae.brew.sh/formula/poppler)
- Install MacTeX for `latexmk`, `lualatex`, `pdflatex` and `xelatex` if your PDF build calls them. The [writing build reference](../skills/writing-harness/references/outputs-and-editor.md) describes how to choose a builder. [MacTeX](https://tug.org/mactex/)

## Upstream mapping

The upstream source is [labo-skills PR #19](https://github.com/momota1029/labo-skills/pull/19), originally imported in fuzukue commit `d51c7ae`. Attribution is recorded in [THIRD_PARTY_NOTICES](../THIRD_PARTY_NOTICES). The paths below omit each skill's `scripts/` prefix.

| Upstream file | Rust code or remaining implementation |
|---|---|
| `method-harness/method.py` | `crates/secretaire/src/research_harness/native/method.rs` and `skills/method-harness/assets/native.toml` implement the nine native commands above. Keep the legacy file for the remaining commands. |
| `method-harness/book_links.py` | Existing native card facts endpoint in `crates/secretaire/src/research_harness.rs` uses `fuzukue-cards::Graph`. Book lookup, the closure version hash, and excerpt rendering are still in Python. |
| `method-harness/claim_readings.py`, `closed_formula.py`, `lineage.py`, `method_reader.py`, `passages.py`, `source_images.py` | Still Python. For future work, compare existing book and step ledgers in `fuzukue-cards` and the rendering and original-page support in `fuzukue-reading`. |
| `writing-harness/cards.py` | `crates/secretaire/src/research_harness/native/writing.rs` implements the six native commands above and uses the `fuzukue-cards` parser and the existing staged assets. |
| `writing-harness/comment_layer.py` | `crates/fuzukue-reading/src/html.rs` and the CLI in `crates/secretaire/src/research_harness/native.rs` replace the executable entry point, embedding the original JavaScript. The Python module remains an import for the Python preview. |
| `writing-harness/pipeline.py` | The input-hash and stamp reads for native `status` are in `native/writing.rs`. Build, stale warnings and stamp writes remain in Python. |
| `writing-harness/exemplar.py`, `reader.py`, `xref.py` | Still Python. |
| `paper-structure`, `paper-writing` | These skills have prose and settings files. They have no bundled scripts. |

## Parity fixtures and differences

The Rust integration test `crates/secretaire/tests/research_harness_parity.rs` uses synthetic fixture data captured from the Python commands at `62dc075`. It compares exit codes and stdout, checks generated artifact hashes, and compares the exported graph as decoded YAML. It runs the shipped entry point with an empty PATH. The legacy Python suite checks the remaining rendering and cross-harness behavior separately.

- The native argument parser prints usage for the new command name. Use full option names. Rust filesystem and parser diagnostics replace Python exceptions and tracebacks, and include the failing path where available.
- Rust YAML serialization can differ in layout. The writing graph keeps its v1 fields and values. Native Markdown card parsing uses the repository's YAML parser, whose scalar and invalid-input handling can differ from PyYAML's.
- Creation uses exclusive file opens, protecting existing files that appear after the initial existence check. The command refuses to overwrite a same-path file even when its card metadata cannot be parsed.
- The comment layer escapes `<` in the language string so HTML in an option cannot close the inline script. The standalone entry point is now the Rust command.
- Missing external programs produce installation diagnostics. Optional MathML conversion and PDF margin checks retain their fallbacks.
