# SudaRe inline math in TeX editors

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

The controls use the saved manuscript from `be2cabf` byte for byte, including `\usepackage{amsmath}` and `$x^2 + 1 = 2$` on line 4. Each run opens a copied synthetic fixture in an isolated HOME, with its own loopback server, Git repository and Xvfb display.

## Supplied binaries

| Binary | SHA-256 |
| --- | --- |
| `fuzukue` | `fa94427c1bf514f2185911b9548879952b6fdcaa36c94f129a1d220c4d220224` |
| `secretaire` | `264e757cb6672bb9a385c6996c977e358a6af370e18735cc3cdec73030371330` |

Both copies match `target/sudare-merge2/build/debug`. The supplied client rejects both SudaRe shot actions, `seed_math_editor` and `assert_editor_math`. These actions and `install_editor_math` landed together in `65fc49d`. The supplied client embeds paths under `target/sudare-merge2-baseline/`, including `vendor/gpui-base/src/input/base/state.rs`. That checkout is at `ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995`, before the SudaRe merge. The supplied server also embeds that checkout path and revision. The supplied client contains the string `5245beccbc17e5cf4ddf538d43c004e2960d6be6`. The client build script allows an environment override for the build ID, so that string alone does not identify the compiled source.

The pre-merge client shows raw math immediately after the [card switch](route-open.png), [five seconds later](route-wait.png), [without amsmath](no-amsmath/route-wait.png), through a [line-qualified link](line-link/file-link.png), through the [workspace file browser and switch](legacy-browser/browser-editor.png), and in an [editable paper statement](legacy-paper/paper-tex-editor.png). The same client renders the formula in the separate [manuscript card reader](legacy-browser/browser-cards.png).

The earlier [rendered comparison screenshot](seeded-control.png) exercises `seed_math_editor`. That helper temporarily lowers the protocol and injects a synthetic buffer through `complete_source_load_for_shot`. It verifies math presentation in an editor. It does not exercise user file navigation or the server's TeX document resolution.

## Rebuild and controlled comparisons

The new client and server came from the investigation worktree at `7d41034`, whose first pass changed only evidence files relative to `5245bec`. The build ID follows that worktree's HEAD. The private target directory was `/home/momota1029/fuzukue-sudare-build`, with a percent-free temporary directory, six Cargo jobs, `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_INCREMENTAL=0`, `RUST_FONTCONFIG_DLOPEN=1`, and the Linux linker aliases from `scripts/shot.sh`. The client was built with `--manifest-path crates/fuzukue/Cargo.toml --features headless-shot`, the server with `-p secretaire`, both with `--locked -j 6`. Before these builds the Linux and `/mnt/c` filesystems had over 340 GiB free and available memory was checked.

| Rebuilt unmodified binary | SHA-256 |
| --- | --- |
| `fuzukue` | `97b3060b3014e1e37f8e193c31980cf877996e5e60965af63f67f14dd50d273b` |
| `secretaire` | `bba0b85cdfc22fbaac4abe5a49fa1f3e182c3a10c626a9da2e6c121f8d794729` |

The browser control held the fixture, server, window, and scenario constant and changed only the client. Compare the [supplied client](legacy-browser/browser-editor.png) with the [rebuilt client on the supplied server](mixed-browser/browser-editor.png). The source editor typesets the same formula immediately in the rebuilt client. The build also renders with [amsmath removed](fresh-no-amsmath/browser-editor.png), with a [paper deck present in the workspace](fresh-project-with-deck/browser-editor.png), on [the formula line](fresh-link/formula-line-link.png), with the [cursor on line 6](fresh-switch/last-line.png), and after the [save and reopen](fresh-switch/reopen.png). The source assertions check the rendered formula span, and the save/reopen scenario also checks the source bytes. The apparent extra spaces after rendered formulas come from the editor reserving the source span's width.

## User routes

| Route | Result at `5245bec` |
| --- | --- |
| Direct file open through Ctrl+O / workspace browser | A resolved manuscript can start in the [rendered card reader](fresh-project-with-deck/browser-cards.png). In the editor it shows [SudaRe](fresh-project-with-deck/browser-editor.png). |
| File link without a line | For the fixture root, opens the [card reader](fresh-switch/link-cards.png) on first use. It honors the remembered source view on [reopen](fresh-switch/reopen.png). |
| File link with a line | Goes directly to the shared source editor and shows [SudaRe](fresh-link/line-link.png). This also holds when the link points at [the formula's line](fresh-link/formula-line-link.png). |
| Manuscript card view → **TeX 原稿** | Shows [SudaRe](fresh-switch/switch.png). The editor header's **カード表示** button switches back to the manuscript card reader. |
| Deck/paper → **TeX で編集** on a statement or proof | The separate inline editors show SudaRe for the [statement](fresh-paper/paper-tex-editor.png) and [proof](fresh-paper/proof-editor.png). Their fixture has an editable card-owned paper deck. A manuscript-owned or imported deck can restrict this button independently of rendering. |
| Deck/paper → a card's named `.tex` file link | The link enters the shared source editor at line 1. A layout defect hides the editor when the referenced-cards row fills the pane. See the [baseline capture](fresh-paper/statement-file-before.png). |
| Other navigation to a TeX source | Sidebar/material tabs and file creation, command-palette and review links, viewer source-location links and PDF inverse SyncTeX all converge on the same source loader by code inspection. Each gets the same projection when the source editor is visible. These entry-point aliases were traced in code. |

[The shared loader](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/source.rs) gets the language from the file and installs the math provider in `install_source_document`. The browser, file-link, manuscript switch and PDF sync differ in how they select or reveal the source tab. [The inline paper editor](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/paper_edit.rs) and [whole-card-file editor](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/source/card.rs) install the same provider separately. [The provider](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/math/editor.rs) handles TeX and Markdown and installs synchronously before asynchronous preamble resolution. There is no math enable/disable setting in these paths. The manuscript card reader and PDF display are independent representations of the manuscript.

At `ed1f1bf`, `prune-old-card-ui` removes shortcuts from the TeX editor back to legacy deck/card views in `materials.rs`. The manuscript's separate `source-cards-hide` switch, paper edit and file-link paths, and shared source editor are outside that change. The binary provenance issue and the referenced-cards row are independent of those shortcuts.

## Referenced-cards row fix

When a file is referenced by a card, `render_source_pane` inserts the referenced-cards row before the editor. The horizontal scrollbar wrapper defaults to filling both dimensions. The row is a nonshrinking child in a vertical pane, so it consumes the vertical space and leaves the editor no visible bounds. This reproduces with a resolved TeX root and [without a root](fresh-paper/statement-file-without-root-before.png). Setting the row height to auto keeps the scrollbar and reference controls at their natural height and restores the source surface. The [rootless fixture](fresh-paper/statement-file-without-root.png) still reports the missing root for PDF builds while showing the editor.

These replay instructions require the historical checkout. See the [Dev screenshot inventory](../headless-scenarios.md) for current coverage.

The regression scenario `sudare-paper-tex-route.json` opens an editable deck, visits its statement and proof TeX editors, and clicks the card's `statement.tex` source link. It requires visible bounds for both the source editor and the reference button, then checks the source bytes and the rendered span. The unmodified client timed out waiting for `source-editor`. With the fix it passed and produced the [visible editor](fresh-paper/statement-file.png). The original card-to-source switch and save/reopen checks passed again on the fixed client. The earlier `paper-scenario.json` used a different deck and failed to reach its edit button. The new fixture exercises the same user controls with a single editable card.

From the investigation checkout, run:

```sh
scripts/shot.sh --git tests/shots/fixtures/sudare-paper-tex-route \
  tests/shots/sudare-paper-tex-route.json
```

The manuscript scenarios are `browser-scenario.json`, `link-verify-scenario.json`, and `switch-verify-scenario.json`. Copy either manuscript sample into an isolated fixture as `main.tex` and run the scenario with `scripts/shot.sh --git`. The save/reopen scenario expects the `with-amsmath.tex` sample. For the supplied-binary control, the local runner used the same `scripts/shot.sh` fixture setup with the two Cargo build steps replaced by the copied binaries. The supplied client lacks the SudaRe assertions, so the browser control uses the browser scenario without that assertion.
