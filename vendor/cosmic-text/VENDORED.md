# cosmic-text 0.19.0

Source package from crates.io, SHA-256 `be17b688510d934ce13f48a2beba700e11583e281e0fda99c22bb256a14eda73`.
The upstream package is available under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE). This copy contains the library, manifests,
README and licenses. The normalized manifest omits the extra targets
whose sources are excluded here, their dev-dependencies and test profile.

Fuzukue uses the GPUI wgpu text backend for the Linux desktop.
The first library change raises the shaping plan limit from 6 to 128
per font system in src/shape.rs. Japanese prose mixed with math can
cycle through more fonts than the original limit during line wrapping.
This reuses HarfRust plans with identical font and shaping keys.
Eviction order, glyph selection, line metrics and document storage are
unchanged.

For an already isolated non-ASCII scalar shaped as one glyph, the library
also remembers that glyph with its direction and complete attributes. It
replaces the source offsets on each hit. The cache is per font system,
holds at most 4,096 entries and is cleared before mutating the font
database. It skips long family names and large feature lists. It never
cuts words, clusters or groups of joining characters into smaller runs.
