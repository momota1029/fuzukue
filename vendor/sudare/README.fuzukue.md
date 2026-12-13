# SudaRe snapshot

The `sudare-core`, `sudare-math`, and `sudare-gpui` crates come from SudaRe
commit `81f82c30d7bbc3871088420daba037b0b2fb8b17` on `sudare-integration`.
SudaRe's license files and third-party notices accompany the source. Each
vendored package declares the nested workspace explicitly.

The v2 desktop paper editor uses `sudare-gpui` for the document preview.
Fuzukue's snapshot adds a read-only preview mode with an optional visible source
range and layout hit testing so the host can route clicks to its own source
editor. The core also recognizes double vertical delimiters in math macros.
The desktop clients also use `sudare-math` for math embedded elsewhere.

Once compatible releases provide the needed APIs, update the dependencies in
`crates/fuzukue/Cargo.toml` and regenerate `crates/fuzukue/Cargo.lock`.
