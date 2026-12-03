# Sudare snapshot

The two crates in this directory come from Sudare commit
`81f82c30d7bbc3871088420daba037b0b2fb8b17` on `sudare-integration`.
Sudare's license files and third-party notices accompany the source. This
subset has a two-crate workspace manifest. Each vendored package declares
that workspace explicitly because it is nested under the Fuzukue checkout.

The desktop client has one Sudare dependency, on `sudare-math`, which
re-exports the source model from `sudare-core`. Once compatible releases are
published, change that dependency line in `crates/fuzukue/Cargo.toml` and
regenerate `crates/fuzukue/Cargo.lock`. The snapshot can then be removed.
