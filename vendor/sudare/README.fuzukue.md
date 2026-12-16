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
The manuscript preview reads literal theorem declarations, shared counters,
section numbering, equation tags and bibliography items from the expanded
document. It projects supported environments recursively and resolves forward
references before layout. Generated numbers and labels retain the source
ranges of their commands. Only the renderer receives the numbered math rows.
Unknown environments, unresolved references and failed formula layouts stay
visible as source. The preview runs no TeX engine or external bibliography tool.

The desktop clients also use `sudare-math` for math embedded elsewhere.

The manuscript projection in `sudare-gpui` counts headings, display equations,
alignment rows and literal theorem declarations before resolving references.
It keeps generated text separate from the editable source. The host supplies
`with_chapter_numbering` before displaying a book or report because it masks
the document class. Include this projection, layout and editing support and
the chapter heading in `sudare-core` when syncing with upstream.

Once compatible releases provide the needed APIs, update the dependencies in
`crates/fuzukue/Cargo.toml` and regenerate `crates/fuzukue/Cargo.lock`.
