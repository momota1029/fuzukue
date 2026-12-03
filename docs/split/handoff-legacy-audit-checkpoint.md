# Handoff and legacy desktop caller checkpoint

Base: `cc190d9d463bc085613bd0f59fabe89ab7441f3b`. This is an investigation checkpoint, not an acceptance record. No replacement route or client verification is claimed here.

## Retained action traced first

The Handoff menu opens `Workbench::open_handoffs` (`menu_bar.rs`, `handoff.rs`). Transcript generation sends `ClientMsg::Handoff` through `Workbench::send_handoff`; the legacy server dispatches it to `handoff::handle` (`main.rs`), which calls `transcript::generate`. That implementation resolves a host-local Claude transcript or Codex thread, reads its tail, gathers Git state from `Workspace::project_dir`, launches a one-shot worker using workspace settings, and saves the note in that project. The owner is therefore the registered work host for the selected workspace, not reception or the desktop. The split reception already routes registered-folder operations to their work owner (`front/public_directory.rs`), but `work::dispatch::Dispatcher` has neither the legacy `Workspace` runtime nor a Handoff operation. An implementation needs explicit owner-scoped execution, authorization, durable/replay-safe mutations and status delivery across focus changes; forwarding a legacy message alone is insufficient.

## Matrix comparison and outstanding disposition

Compared the retirement matrix at `fuzukue-split-desktop-callers/docs/split/desktop-caller-verification.md:331` and its detailed audit at lines 275–299 with the acceptance rows at `desktop-caller-verification.md:390`. Existing split history, approvals, workspace file access, TeX save/build, signed update, and GitHub account/report evidence is recorded in the matrix; these do not establish the remaining legacy routes. Registration, migration, TeX resources and SyncTeX, issue threads and PRs, and packaged lifecycle are distinct outstanding audit rows, not silently covered by this checkpoint.

| Scope | Finding | Disposition at base |
| --- | --- | --- |
| Handoff | Transcript generation, receive/detail, issue creation, worker controls and their asynchronous updates use the legacy workspace. | Open; split route and normal-client acceptance required. |
| Deck overview and read-through | `open_paper_deck`, `open_tab`, `open_attachment`, palette and menu paths share deck selection and document state. | Open; retire only agreed views after shared routes are accounted for. |
| Per-card editor | `open_card_material` is also reached from links, TeX/PDF and thread information. | Open; preserve or replace link behavior before retirement. |
| Review report | Legacy report reads and mutations are loaded on deck/document events as well as from the report UI. | Open; retire report entry points and exclusive callers. |
| SudaRe and document comments | SudaRe source-card paging still sends `ReadSourceCards`; document comments have a separate split route and prior evidence. | Open for remaining source-card and shared card/comment callers; preserve SudaRe. |
| Adjacent bytes from matrix | The matrix separately names `/deck/*`, `/cards-for-file/*`, `/tool-image`, and `/exploration`; explicit split file reads do not by themselves replace them. | Open; trace each live caller and replace any required retained behavior before retirement. |
| TeX-open and TeX & PDF | Shared material/card links and document paths can reach these retained screens. | Preserve and reverify through normal entry points. |

The user reserved ClientRequest tags 80–84, ClientResult tags 60–64 and inner Work enum numbers 40–49 for the implementation. No tags have been assigned by this checkpoint. No tests or UI captures have been run at this revision.
