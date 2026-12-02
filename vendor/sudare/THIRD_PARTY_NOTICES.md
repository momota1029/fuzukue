# Third-party notices

- SudaRe's code is available under MIT OR Apache-2.0. The RaTeX-to-GPUI
  adapter in `crates/sudare-gpui/src/math.rs` derives from
  `crates/fuzukue/src/math/glyphs.rs` at fuzukue revision `fa3e05a`.
  The upstream portion is included under the [MIT license](LICENSES/fuzukue-MIT.txt).
  [Upstream source](https://github.com/momota1029/fuzukue/blob/fa3e05a/crates/fuzukue/src/math/glyphs.rs)
- RaTeX code (`ratex-layout`, `ratex-parser`, `ratex-types` and
  `ratex-katex-fonts` 0.1.16) is [MIT licensed](LICENSES/RaTeX-MIT.txt).
  [Upstream license at the packaged revision](https://raw.githubusercontent.com/erweixin/RaTeX/9085bdd60c67d5fa1efeb1f46e9b3dcebebf7e54/LICENSE)
- The KaTeX TrueType fonts embedded by `ratex-katex-fonts` are distributed
  under the [SIL Open Font License 1.1](LICENSES/KaTeX-OFL-1.1.txt).
  [KaTeX source](https://github.com/KaTeX/KaTeX)
- `gpui-kit` 0.10.0 and the `gpui-pre` 0.3.12 framework are Apache-2.0
  dependencies. Their published crates carry their license files.
  [GPUI Kit](https://github.com/longbridge/gpui-kit), [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)

A binary distribution needs the notices for its resolved dependencies and embedded
assets. This file records the upstream code and fonts used by the editor and
does not constitute a complete binary distribution inventory.
