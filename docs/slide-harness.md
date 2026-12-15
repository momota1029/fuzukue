# Slide harness

Use `fuzukue-cards --root examples/lab slide check slides/levy-talk` to inspect the sample deck. Review its `structure.yaml`, then run `slide anchor slides/levy-talk --all` explicitly. `slide export slides/levy-talk --out slides/levy-talk/build/slides.tex` writes ordered Beamer source without running TeX. Existing output files are protected.

The Rust command checks card IDs, TeX paths, source ranges, recorded source hashes, and anchor revisions. It preserves source cards, original files, and comments. Anchors are separate from cards. The [skill](../skills/slide-harness/SKILL.md) gives the full command sequence and current parity limits.

## Existing helpers and parity

The command reuses `DeckConfig` and `SlideOptions` from `fuzukue-cards`, `Graph::load_deck` for local and namespaced cards, `workspace_paths::resolve` for path boundaries, and `reading_sync::SourceRange` and `SourceFile` for source revisions. It follows the frame forms and Beamer settings already used by `secretaire`'s slide renderer. The Rust CLI exports source with provenance comments and keeps card files untouched.

PDF compilation, PDF audit, and SyncTeX navigation still belong to the existing build path. The CLI does not run these tools. Markdown only cards may need a `slide.tex` for a polished TeX frame; the exporter includes their body verbatim. Legacy slide script behavior beyond the documented `structure.yaml` forms has not been ported.
