# Desktop edit, save, PDF build and view

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

Traced at `1bcc0b412b9e45d51d1a6e19b7e60c43daaee5bb` (`1bcc0b4`, the Sudare
editor integration). The server crate and the protocol crate are identical between
`ae2a59c` and `1bcc0b4`; the difference is in the desktop client, `vendor/`, tests
and scripts. Client paths below are relative to `crates/fuzukue/src/`, server
paths to `crates/secretaire/src/`, both at `1bcc0b4`.

## 1. Open

| Step | Code |
| --- | --- |
| File browser listing and search send `ListFiles`, `FindFiles`, `ResolveFile`, `NewDocument` | `file_browser.rs:325`, `:407`, `:520`, `:531`, `:659`; `file_browser/workspace_tree.rs:168`, `:409`; `markdown_links.rs:177`, `:212` |
| Open entry points | `source.rs:356` `open_source_file`, `:367` `open_synced_tex`, `:383`, `:391`, `:416`, `:446` |
| Load. TeX files also request resolution (`ResolveTex`) | `source.rs:461` `load_source_file`; `tex_editor.rs:72` |
| Bytes arrive over HTTP, from `/editor/{path}` or `/file/{path}` depending on protocol | `source.rs:613` `begin_source_load` → `conn.rs:414-425` `fetch_preview` |
| Editor install, math projection, LSP open | `source.rs` `install_source_document`, `install_editor_math` |
| Server read | `main.rs:1002` `/editor/{*path}` → `source_editor.rs:23-54` `read_handler`; `main.rs:992` → `file_handler` `:1165-1186` |
| TeX roots | `main.rs:3231-3241` `ResolveTex` → `tex_editor.rs:361-375` `resolve_tex` → event `TexResolved` |

## 2. Edit, including Sudare

Sudare is a client-side projection over the original TeX or Markdown bytes. It
does not add a protocol message, and it does not change the saved bytes. This is
the behaviour the split path has to preserve.

| Step | Code |
| --- | --- |
| Editor state and surface | `source/editing.rs:26` `editor_state`, `:138-171` |
| Math projection applies to TeX and Markdown | `math/editor.rs:48` `supports` |
| Preamble and definition files are read over HTTP, asynchronously | `math/editor.rs:52-84`, `:87-209` `install_editor_math` (bounded to 32 index files, with a card-macro fallback); `conn.rs:427-433` `fetch_preamble_file` |
| Composer install | `math/editor.rs:265-272`; `main.rs` |
| Card editors install the same projection | `paper_edit.rs` (about `:155`), `source/card.rs:121` |
| Expand the formula under the caret | `source/editing.rs:206` `is_expand_formula_key` (Alt+Shift+Enter), `:174` |
| Chat transcript math is selectable, with a fallback to the previous renderer when a formula cannot be mapped to source | `chat_components.rs:30`; `math.rs:331-333`; `math/sudare.rs:17-27` |
| Vendored library | `vendor/sudare` (`sudare-math`, referenced from `crates/fuzukue/Cargo.toml:77`) |

Commit `4f74134` introduced chat selection behind `FUZUKUE_SUDARE_MATH=1`. At
`1bcc0b4` `chat_extensions` enables it unconditionally.

The preamble reads are a split dependency: each of those HTTP reads needs a
folder-scoped work read (`QueryTarget` `read_file`).

While a buffer is open the client also sends `LspBuffer` and `LspRequest`
(server: `main.rs:3218`, `:3221`) and polls the file every two seconds
(`source.rs` `watch_source_file`, `:1197` `refresh_watched_source`). `FileChanged`
events trigger the same refresh.

## 3. Save

| Step | Code |
| --- | --- |
| Entry points: Ctrl/Cmd+S, editor button, overwrite after conflict, menu, materials view | `source/editing.rs:219` `is_save_key`; `source.rs:1508-1515`, `:1591-1598`, `:1701`; `menu_bar.rs:647-648`; `materials.rs:1456-1459` (`tex-save`) |
| Send `SaveSource{request, edit}`; the buffer becomes pending and read-only | `source.rs:1070-1094` (send at `:1084`) |
| Card file save sends `SaveSource` or `SaveFile` | `source/card.rs:159`, `:177`, `:187`, `:398` |
| Paper card save sends `SaveCard` | `paper_edit.rs:228`, `:546` |
| WebSocket write loop | `conn.rs`, around `:1340-1365` |
| Server: take the file-save lock, save under the default folder root, answer `SourceSaveResult`, and queue a TeX build when the file has exactly one root | `main.rs:3271-3292` |
| Save semantics: base-hash conflict check, formatter from `editor.toml`, history revision, source-card and extension hooks | `source_editor.rs:196-222` `save`, `:233-287` `write_revision` |
| Card save | `main.rs:3301-3328` `SaveCard`, followed by the card TeX check (`build_jobs.rs:344-373`) |
| Plain file write | `main.rs:4977-4989` `SaveFile` → event `Saved` |
| Result handling: saved, conflict or error | `source.rs:1118-1171` `on_source_saved` |
| Close | `source.rs:1002` `close_source_tab` sends `EditorClosed` (`:1034`); server `main.rs:3293-3300` |

`SaveSource` writes under `front.default_folder().root` at `1bcc0b4`. A split save
has to name the destination folder explicitly.

## 4. PDF build

| Step | Code |
| --- | --- |
| Entry points: build button and menu item send `BuildPaper{deck, entry}`; job list sends `CancelBuild` | `paper_pdf.rs:799-804` (`build-paper-pdf`); `menu_bar.rs:656-657` (`menu-build-tex`); `paper.rs:1568` |
| Automatic build after a TeX save | `main.rs:3271-3292` → `tex_editor.rs:377-403` `queue_tex_build`, status through `:407` `build_status` |
| Server manual build: lock, closed-deck check, enqueue | `main.rs:4927-4933` `BuildPaper` → `build_jobs.rs:317-342` `build_paper_entry` |
| Scheduling and cancel | `build_jobs.rs:164` `schedule_build`, `:282` `cancel_build`; `main.rs:4936` |
| Start: `BuildStarted`, `BuildStatus` running | `build_jobs.rs:411-416` |
| Finish: PDF audit; then `Document`, rebuilt `PaperPdfMap`, `BuildStatus` (done, failed, cancelled or discarded), and `BuildResult` for manual builds | `build_jobs.rs:427-443`, `:445-507` |
| Client handling | `main.rs`: `PaperJobsReset` about `:2464`, `TexBuild` `:2481`, `BuildStatus` `:2482-2488`, `PaperPdfMap` `:2489`, `BuildResult` `:2492-2503`; `tex_editor.rs:125` `on_tex_build` |

## 5. View and SyncTeX

| Step | Code |
| --- | --- |
| Set and open the paper PDF | `paper_pdf.rs:250`, `:270`, `:352-409` (`paper_pdf_path`, `ensure_paper_pdf`) |
| PDF card map request and receipt | `paper_pdf.rs:327-340` (`GetPaperPdfMap` at `:331`), `:411-435`; server `main.rs:3208-3217` → `build_jobs.rs:132-162` |
| Open and load: fetch bytes over HTTP, then `PdfView::from_bytes` | `main.rs:3115` `open_pdf`, `:3196-3287` `load_pdf` (fetch at `:3237`) |
| Fetch | `conn.rs:334-364` `fetch_pdf`: `GET /file/{path}`, 30 s timeout, at most `MAX_OPEN_FILE_BYTES` (200 MiB, `fuzukue-proto/src/lib.rs:203`) |
| Server | `main.rs:992` → `:1165-1186` `file_handler` |
| Reload after change | `main.rs:3289` `refresh_open_pdf`, `:3298-3322` `reload_pdf` (fetch at `:3307`); `FileChanged` `:2644-2658`, `Artifacts` `:2624`, `Saved` `:2636`, `Document` `:2594` |
| PDF to source | `paper_pdf.rs:570` `LocatePdf`; server `main.rs:3191-3207`; `synctex.rs:46` `locate`; event `Located` |
| Source to PDF | `tex_editor.rs:375` `TexForwardSync`, `:395` `on_tex_forward`; server `main.rs:3224-3230`; `synctex.rs:57` `forward`; event `TexForwardLocation` |

## 6. What the split candidate reaches

At `3e165c3` the desktop replaces the workbench with the split panel when a split
front is configured (`crates/fuzukue/src/main.rs`, `uses_split_front()`), and the
split connection drains legacy messages (`crates/fuzukue/src/conn.rs:1115-1124`).

| Legacy step | `3e165c3` |
| --- | --- |
| Open, list, search | not reachable; `QueryTarget` is unsupported at the front |
| Edit, Sudare projection | not reachable; no source editor in the split panel |
| `SaveSource`, `SaveCard`, `SaveFile` | discarded; no save in front or work dispatch |
| `BuildPaper`, `CancelBuild` | discarded; `PrepareTarget`, `SubmitTarget` and `Cancel` are unsupported |
| PDF view | none. A registered work artifact can be opened by ID: download, size and SHA-256 check, 8192-byte text preview, save-as (`crates/fuzukue/src/conn/split.rs:222-286`) |
| SyncTeX, PDF card map | no wire shape |

## Minimum split slice for this path

From the recovered W28 report, "not passed" item 2, matched against the code above:

1. A folder-scoped split route for save and build that calls the existing
   `source_editor::save` and `build_jobs` handlers in the destination work server.
2. Publication of the built PDF as a work artifact, opened through `OpenArtifact`.

For parity with ordinary use, the same slice also needs the reads (`/editor`,
preamble files), `SourceSaveResult` conflicts, build status delivery, and then the
PDF map and SyncTeX queries.
