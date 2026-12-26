# gpui-base 0.10.0

This copy of the base crate used by gpui-kit is licensed under [Apache-2.0](LICENSE-APACHE).
The source package is gpui-base 0.10.0 from crates.io.

The fuzukue contributors modified the dependency manifest and patched editor
display, wrapping and indentation, focus and popup placement, and scrolling.
Text changes cover document layout, Markdown hooks, inline object layout,
selection and copying, styling, and CJK emphasis marks. The application
supplies its own spacing rules through the added hooks.
Text views accept application-provided link ranges in literal text and
Markdown prose, and can show images as links. Link activation checks both
ends of a pointer gesture and cancels on drag or scroll.
The source editor uses whole-line glyph positions to guide wrap searches on
short, plain lines. Each candidate and the next break are measured separately.
Whole-document replacements in plain text retain the rows outside the edit.
A collapsed editor defers wrapping until it has a positive content width.
The source editor restores the displaced text and selection when an IME
cancels an implicit replacement.
An edit inside a wrapped line keeps measured widths and searches for each
break near the previous one.
Retained inline layouts are swept only after an inline state drops, even
when a document keeps thousands of layouts alive.
