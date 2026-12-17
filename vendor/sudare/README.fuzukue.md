# SudaRe snapshot

The `sudare-core`, `sudare-math`, and `sudare-gpui` crates come from SudaRe
commit `81f82c30d7bbc3871088420daba037b0b2fb8b17` on `sudare-integration`.
SudaRe's license files and third-party notices accompany the source. Each
vendored package declares the nested workspace explicitly.

The v2 desktop paper editor uses `sudare-gpui` for mixed manuscript editing
and read-only previews. The local snapshot supports a visible byte range,
layout hit testing, explicit formula activation after a confirmed click or tap,
and host validation of edits and history operations before the buffer changes.
Fuzukue maps those edits to the original files. The core also recognizes double
vertical delimiters in math macros.
The desktop clients also use `sudare-math` for math embedded elsewhere.

The manuscript projection in `sudare-gpui` counts headings, display equations,
alignment rows and literal theorem declarations before resolving references.
It keeps generated text separate from the editable source. The host supplies
`with_chapter_numbering` before displaying a book or report because it masks
the document class. Include this projection, layout and editing support and
the chapter heading in `sudare-core` when syncing with upstream.

Closed math outside the structural editor's command subset also goes through
RaTeX in manuscript mode. The projection uses the original snapshot's scoped
macro expander for equation rows and nested environments, handles literal
equation tags, and projects math and explicit line breaks in headings.
Keep the source fallback editable between layout passes.

The same projection visits nested `enumerate` and `itemize` items, ordinary
`tabular` cells and `table` captions. The layout measures sibling labels and
column widths together. Wrapped cells share visual baselines while caret
lookup follows source order. Unsupported column specifications and unclosed
environments retain their TeX.

Heading math uses the heading size. In a heading, a complete
`\texorpdfstring` shows its first argument and retains the bookmark in the
source map. Simple `\emph` terms use italic prose. Inline math in literal
`\cite` notes, bibliography entry text and braced TikZ node labels keeps the
surrounding TeX visible. These paths neither resolve bibliography keys nor
attempt a diagram layout.

Math macro validation uses RaTeX's math symbols and single-atom formatting
commands. Preserve the definition group for a zero-argument macro under an
accent and for the display name of a declared operator. Both forms of
`\DeclareMathOperator` use the same scopes, expansion budgets and source
mapping as ordinary macros. The optional `math-audit` feature is used only by
the Linux headless editor checks in [docs/headless.md](../../docs/headless.md).

The local manuscript layout also retains prose styling at masked document
boundaries, keeps common Japanese punctuation with adjacent text, and uses
the nearest edge of the final grapheme when locating a caret.

The editor retains one exact-width layout per view. GPUI places a width
probe before the scroll subtree so wrapping, content height, navigation
and hit testing use the same snapped edges. An edit, composition or formula
reveal detaches the painted geometry immediately. At the same width and
font, scale and palette settings, the next measurement can reuse rows from
the previous projection. Font registration uses the vendored GPUI generation.

The editable mixed manuscript still parses and projects the entire source.
Compare the resolved parts relative to each hard line break outside lists
and tables. This includes generated references, styles, expanded formulas,
alignment and numbering. Keep list gutters and table columns together.
Share the unchanged prefix and suffix fragment arrays and wrap the changed
interval. Every row carries its paragraph's byte origin. Recompute display
alignment, row tops, source order and scroll extents in document order.
Unbalanced block markers use the continuous layout. The tests compare both
paths with a fresh, unpartitioned layout and a separate formula cache.

Expanded formulas and baseline-relative glyph meshes share a per-view
cache across edits. A generation holds up to 2,048 formulas and 1,024
outlines, with separate 8 MiB budgets for formula data and meshes. Recycle
both maps together to release shared paths. The current layout can still
own geometry outside these budgets. The headless performance driver and
sampling conventions are in [docs/headless.md](../../docs/headless.md).

Once compatible releases provide the needed APIs, update the dependencies in
`crates/fuzukue/Cargo.toml` and regenerate `crates/fuzukue/Cargo.lock`.
