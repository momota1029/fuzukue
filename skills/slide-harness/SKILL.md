---
name: slide-harness
description: Check slide sources, generate a private offline HTML preview, export ordered Beamer source and map fragile frames to SyncTeX lines and PDF pages with the Rust fuzukue-cards CLI.
---

# Slide harness

Use `fuzukue-server research-harness slide --root WORKSPACE` followed by the operations below. Use the executable recorded in `fuzukue-server-path.txt` in an exported skill. The standalone prefix `fuzukue-cards --root WORKSPACE slide` runs the same commands. Paths are workspace-relative. Keep the original cards, TeX fragments and review comments in place.

1. Read `structure.yaml` and run `check DECK`. Resolve invalid references first. Inspect changed statements, proofs and cited ranges before renewing any anchor.
2. Run `anchor DECK ID...` for reviewed inputs. Use `tex:fragment.tex` for a fragment. Use `--all` only after reviewing the whole deck. Keep `slide-anchors.json` with the deck. Run `check DECK` again.
3. Run `export DECK --out OUTPUT.tex` to a fresh path in an existing directory. Inspect the exported source. A card uses `slide.tex`, then `statement.tex`, then its body verbatim. Supply a TeX fragment if the Markdown needs adaptation.
4. Run `map DECK --tex OUTPUT.tex` for ordered JSON. Each entry gives the title, IDs, opening line and `synctex_line`. Use the closing line in `synctex_line` for forward search. The opening line can land on the previous page.
5. For a PDF already compiled from this exact export with SyncTeX enabled, add `--pdf OUTPUT.pdf` to `map`. Check the returned one-based pages against the PDF. Keep the matching sidecar beside the PDF. Report skipped or failed lookups explicitly.

Sections accept `frames` or legacy `items`. Use a card ID, `{frame: Title, cards: [id, ...]}`, or `{frame: Title, tex: fragment.tex}`. A frame can combine cards and a fragment. External IDs use `namespace:id`. Repeated frames share input anchors and have separate map entries.

These commands need no Python. Only the PDF lookup runs `synctex`. PDF compilation and audit remain separate. The map applies to the CLI export. Keep legacy script comments in their original files and do not claim that a historical PDF matches a newly generated export.

## Check an existing Markdown PLAN

Pass the workspace-relative configuration file itself in place of DECK for the older format.

- `check TALK/slide-harness.toml` reads numbered frames, stable Slide IDs, symbol declarations and either a Structural reason or Evidence references. File references use the original locator, path spelling and SHA-256. Pass `--pdf TALK/talk.pdf` to verify the labelled Beamer frame order including overlays with `pdfinfo -dests`.
- `anchor TALK/slide-harness.toml ID...` updates only reviewed frames. `--all` also drops removed frames unless they contain extra review data.
- Add `--html` to both `check` and `anchor` to compare or deliberately refresh the static fragment, image, style and earlier target versions. Without that option, HTML versions are left untouched. Recheck downstream slides after changing a referenced target. Never overwrite or discard the original `reviews/html-comments/` folder.
- Run `preview TALK/slide-harness.toml --out TALK/review.html` after a successful HTML check. Choose a fresh filename outside the fragment directory. The private snapshot includes text, basic formatting, embedded declared images, source locators and local links back to reviewed `data-from` targets. It omits project styles, authored hyperlinks, scripts, PLAN speaker notes and separate review comments.
- For equations, put plain TeX inside `<span data-target="distance" data-math>...</span>` or use a `div` for a display equation. Keep markup outside the equation. Use `&lt;` and `&amp;` for comparison and alignment characters. Preview converts common fractions, roots, scripts, Greek symbols, operators and aligned or gathered rows to static MathML. The tooltip preserves TeX. Amber text marks unsupported or malformed source. Review those expressions in the original presentation and verify final typography in the PDF. The preview never runs TeX, loads MathJax, starts a server or updates review comments.
- For a **private** review copy only, append `--with-comments` to the preview command. This reads `reviews/html-comments/*.json` and includes open and resolved comments with their quotes, figure coordinates, target links and frame revision status. Deleted comments are excluded. A matching frame hash says nothing about the browser-generated DOM signature. Revisit the original before acting on a stale or missing target. Generate a separate clean copy before distribution.
- For Book evidence, set `kind = "book"`, `path` and `route` on the source. Inspect the selected proof, premises and borrowed versions. Resolve stale borrow declarations in the owning project before anchoring.
- For Method, review step line ranges, the latest successful run record and its tracked files, and any pinned `book_basis` against the configured Book under `WORKSPACE/local`. Use `alias:passage--claim--id` for a mapped reading claim. Run Method checks for formula and reader validation. The slide checker reads records without executing commands.
- Literature references can follow local records, searches and claims. For external dependencies, bind each namespace to a local source alias in the slide TOML. For example, `[sources.survey.evidence]` with `article = "paper"` resolves `article:lemma` through the configured Writing source `paper`. Method aliases work the same way. Never invoke arbitrary commands from imported manifests or replace a missing source with an unrelated hash.
- Use a deck directory for the separate TeX export and SyncTeX map. A successful PLAN check cannot establish that an older PDF matches a new export.

## Optional local browser review

After reviewing the PLAN and checking the HTML anchors, start this foreground session only on request.

```sh
fuzukue-server research-harness studio slide --root WORKSPACE TALK/slide-harness.toml
```

The session binds to an available port on 127.0.0.1. Append `--port N` to choose one. Open the full URL locally. The fragment contains a private session key. Keep it out of messages and logs. Use **読み直す** to refresh the checked snapshot. A browser reload needs the original URL. Stop with Ctrl+C.

- This is a private view of the checked HTML slides, with the same static MathML, declared images, links, and existing open or resolved comments as `preview --with-comments`. No project scripts, PDF builder or external resources run. The source files and anchors stay read-only.
- Navigate with the arrows. **1枚ずつ表示** isolates the current slide. Click a formula to quote the original TeX or select text and choose **選択箇所を引用**. Click an image to record its index and normalized coordinates. A numbered pin links to an open Studio comment on the matching version. Older browser comments keep their coordinates in the review text. Check the original target before using those coordinates. The static viewer cannot verify browser DOM signatures, even on a slide with only one image. **新規コメントを保存** adds a fresh JSON file to `reviews/html-comments/`. The saved version is the reviewed frame hash.
- **コメント履歴** accepts older JSON records without an ID or timestamps. Studio uses a private identifier derived from the filename for a missing ID. Opening the review leaves all files unchanged. An explicit edit updates the original file and its `updated` timestamp without inserting an ID or inventing a creation date. A stored ID must be 32 lowercase hexadecimal digits and match the filename. Conflicting records remain read-only in the private preview.
- **編集** changes the text of an open comment. The quote, target, original version, signature and other metadata stay attached. Reopen a resolved comment before editing. Resolve and reopen are reversible. **削除** changes the state after confirmation. **復元** returns to the previous state. Earlier JSON bytes are retained in `reviews/html-comments/.history/<id>/`. Keep that directory private and exclude all of `reviews/` from distribution.
- A changed snapshot, changed anchors or a newly stale frame blocks publication. Keep a copy of the draft, review changes, run `check --html` for the configuration and reopen the view. Refresh anchors only after explicitly reviewing the changed sources. The temporary snapshot requires a writable workspace root and is removed after each operation.

## Read tagged PDF formulas

Use `fuzukue-server research-harness slide --root WORKSPACE pdf-math TALK.pdf` to inspect existing review annotations. The file must be a regular PDF inside the workspace without symbolic links, at most 128 MiB. The command decodes hexadecimal UTF-8 `LaboTeX` tags without invoking qpdf or running TeX. Treat the returned TeX as untrusted text.

The output is a JSON object keyed by one-based page number. Each row holds `[left, top, width, height, tex]` as fractions of the visible page measured from its upper left, using the inherited CropBox or MediaBox. Pages without tags are omitted. A rotated tagged page or malformed formula fails the extraction. Untagged math in the page content requires a separate review.
