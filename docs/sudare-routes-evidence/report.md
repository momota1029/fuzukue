# SudaRe route investigation (partial)

Base: `5245beccbc17e5cf4ddf538d43c004e2960d6be6`. The isolated fixture server and client were copied from `target/sudare-merge2/build/debug`; SHA-256 was `fa94427c1bf514f2185911b9548879952b6fdcaa36c94f129a1d220c4d220224` for the client and `264e757cb6672bb9a385c6996c977e358a6af370e18735cc3cdec73030371330` for the server. Captures used private Xvfb, HOME, server, and a copied synthetic project.

## Observations

- With `with-amsmath.tex` copied to fixture `main.tex`, opening its file link then switching from cards shows raw `$x^2 + 1 = 2$` immediately and after five seconds: `route-open.png`, `route-wait.png`. Removing only the amsmath line yields the same result: `no-amsmath/route-wait.png`.
- Opening `main.tex#L1` bypasses the card-view switch and shows the raw formula after five seconds: `line-link/file-link.png`. The direct link without a line opened card view rather than an editor.
- The previously supplied `seeded-control.png` displays rendered inline math. Its scenario calls `seed_math_editor`; the base source implements that action by lowering the protocol temporarily and injecting a synthetic buffer through `complete_source_load_for_shot`. It is not evidence of a normal direct file open.
- The supplied client rejects `assert_editor_math` as an unknown scenario action, although that action is present in `5245bec` `shot.rs`. Thus the supplied binary cannot be assumed to correspond to the base source or to the earlier screenshot; its hash alone does not establish provenance. A matching rebuild is required before assigning the observed raw display to a route or to a current-code bug.

## Code reading and remaining work

`source.rs` installs `install_editor_math` when a source document loads, for languages supported by `math/editor.rs` (TeX and Markdown). The manuscript switch uses `show_source_cards` and opens/selects the source tab. Paper card TeX editing separately calls `install_editor_math` in `paper_edit.rs`; whole-card-file editing has its own installation in `source/card.rs`. These are code paths, not visual verification that each route renders correctly. The injected screenshot bypasses normal TeX protocol handling.

The paper route was attempted twice with `paper-scenario.json`, once without and once with a paper build; `edit-tex-statement-thm-sphere-concentration` was not visible in either isolated run. Its display remains unverified. The fresh base client build was stopped before completion; compare that client against the same fixture, then cover direct opening, link, card switch, and deck/paper, and add a regression if a current-code defect is reproduced. A separate removal of the old card UI may remove the switch route but does not by itself establish that the common source editor and paper editor work; recheck surviving routes after that branch is integrated.

`switch-scenario.json` and `line-link-scenario.json` are the scenarios used. The standard `scripts/shot.sh` was copied locally and its two cargo build invocations replaced by the copied binary paths; all other fixture isolation was retained. The build directory and scratch script are not evidence of a completed current-code build.
