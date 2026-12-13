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

Once compatible releases provide the needed APIs, update the dependencies in
`crates/fuzukue/Cargo.toml` and regenerate `crates/fuzukue/Cargo.lock`.
