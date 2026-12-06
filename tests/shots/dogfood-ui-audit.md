# Dogfood UI completion audit

Audited `95fd0156` on 2026-12-06 against the saved decisions supplied for T343, T356, T357, T358 and T312. The page-of-50 baseline entered main at `aa86debd`.

| Area | Baseline evidence | Gap |
| --- | --- | --- |
| Layout | `client/main.rs` mounts chat settings and Inbox before the transcript. The separate Work pane becomes a bottom sheet in narrow windows. | Use a single right-hand area with icon switches. Keep settings and notices out of transcript layout. |
| Progress | `store/todos.rs::open_work` sends open TODOs and unfinished job labels. `client/work_pane.rs` puts both into one paged list, followed by a shared activity and approval feed. | Group fields by job, expose milestone and available estimates, keep pending approvals and denials on the card, and put tools and allowed commands in the corresponding detail. |
| History | `client/shot.rs` injects 5,000 labels and checks 50-row pages. The fixture has no chronological edit stream or Git list. | Add independently virtualized Git and edit lists, attach job attribution to edits, and keep old positions reachable during bursts. |
| Title bar | Chat header has labeled Work and Inbox buttons, and a settings gear. Sidebar exposes search, memo, and new chat. | Move global actions to the title bar and put chat settings under the chat overflow menu. |
| Notices | Tab notices render above the main content. Draft and stream errors render inside composer layout. | Overlay minor notices and fade them. Keep actionable states available in their owning UI. |
| Memos | Server-owned memo tabs and search already exist. The restart scenario exercises save, reopen and conflict handling. | Verify response-agent retrieval and expose the memo command in the title bar. |

Baseline evidence uses the isolated `scripts/shot.sh --fuzukue-client` fixture. Capture and timing results are recorded with the implementation evidence.

## Linux fixture measurements

| Scenario | Initial draw | Scroll or incoming edits |
| --- | ---: | ---: |
| Page of 50, 5,000 synthetic jobs | 27.8 ms | 18.7 ms for scroll and draw |
| Virtual History, 5,000 jobs and 15,000 synthetic edits | 13.3 ms | 15.4 ms for projecting 1,500 additional edits and drawing |

The virtual History fixture found 12 mounted edit rows at the initial position. It scrolled to edit 0, delivered 500 job events with three edits each, and checked that edit 0 stayed visible throughout the burst. The Git section fetched its second page when scrolled near the end. These single-run Xvfb measurements cover client projection and rendering. The fixture supplies Git history and worker events, so the elapsed times exclude Toryo and server disk I/O.

- Baseline captures under `dogfood-evidence/baseline/` include `fuzukue-client-work-large.png` and `fuzukue-client-work-narrow.png`.
- Right-area and popup captures under `dogfood-evidence/history/` include `fuzukue-client-references.png`, `fuzukue-client-inbox.png` and `fuzukue-client-notice.png`.
- History captures under `dogfood-evidence/history/` include `dogfood-history-latest.png` and `dogfood-history-older-during-burst.png`.

## Implemented behavior

- The right rail has four icon-only switches. The selected area contains the reference browser, Progress, History or Inbox. The Inbox shows uploaded files and document-generation receipts. Transient notices overlay the view, stay visible for three seconds and fade over the next half-second. Unsaved-change confirmation stays actionable.
- Progress uses open TODO cards and individual job cards. The estimate comes from reported milestone counts or a tool-reported plan. Pending and declined approvals stay on their job cards. Opening a detail view replaces the card list with that job's tool and allowed-command records.
- History loads Git commits in 128-row pages from the default development environment. Paging pins the head used for the request so an advancing repository cannot shift offsets. The conversation's edit list follows the newest changes until the reader scrolls back. It records adapter-reported edits and supplements them on job completion from the saved output comparison.
- The title bar exposes the sidebar, add menu, search, GitHub link and global settings. The chat overflow contains the permission and model controls. Changing the response model resets only that conversation's runtime mapping so the next turn reuses the stored transcript with the new model.
- Folder bookmarks belong to the server. Development environments connect to an existing local service, an existing WSL bridge, or an SSH-reachable bridge. Folder bookmarks and environments remain available after reconnect. Server memos are shared across these environments. The response agent can look up memos by topic and read the saved text through the read-only memo tools.

## Verification scope

The Linux desktop scenarios use an isolated fixture. They exercise the menu and dialog paths without opening an external GitHub URL or connecting to a live Windows, WSL or remote development environment. Git History uses the configured default environment. Older installations may have only outcome summaries for earlier jobs. Changes with no adapter observation can be included as net file changes when a saved output is available. The history cannot reconstruct transient shell edits that leave the saved file unchanged.

## Final English run

`scripts/shot.sh --fuzukue-client` rendered 11 visible edit rows from 15,000 edits across 5,000 jobs. The initial draw took 26.4 ms. Projecting a burst of 1,500 edits and drawing with the oldest row anchored took 23.3 ms. The Progress fixture still uses 50 cards per page. At 5,000 synthetic active jobs, rendering the richer Progress cards took 67.5 ms initially and 45.6 ms for scroll and draw in that run.

| Check | Capture under `dogfood-evidence/final-en/` |
| --- | --- |
| Right-area switching and popup placement | `fuzukue-client-references.png`, `fuzukue-client-inbox.png`, `fuzukue-client-notice.png` |
| Progress and both approval states | `fuzukue-client-worker-milestone.png`, `dogfood-progress-pending.png`, `dogfood-progress-denied.png`, `dogfood-progress-job-detail.png` |
| Virtual lists and stable scroll position | `dogfood-history-latest.png`, `dogfood-history-older-during-burst.png` |
| Title actions and per-chat model selector | `dogfood-title-add-menu.png`, `dogfood-development-environment.png`, `dogfood-global-settings.png`, `dogfood-chat-model.png` |

The Cargo workspace runner passed the `dogfood_` cases for model preferences, folder bookmarks, environment registration and Claude work observations. It also passed 50 `jobs::` cases and the response agent's memo reopen test. The English and Japanese client locale files have matching sets of 174 `fuzukue-client-*` keys.

## Locale, memo and tab lifecycle runs

- The English and Japanese client fixtures passed, including creation of a memo from the title-bar add menu, editing it in the client, and reading the same saved text through the server's `GetMemo` request. Captures are in `dogfood-evidence/memo-en/dogfood-memo-saved.png` and `dogfood-evidence/final-ja/dogfood-memo-saved.png`. The Japanese add menu is in `dogfood-evidence/final-ja/dogfood-title-add-menu.png`.
- The tab lifecycle fixture passed its reconnect and replay checks, generated-file Inbox check, edit preview checks, offline memo recovery and client restart. The close replay proxy now forwards the protocol handshake before checking the request identity. The preview test scrolls the action into view with the new title-bar height. Captures are in `dogfood-evidence/tabs-final/dogfood-inbox-generated.png` and `dogfood-evidence/tabs-final/memo-after-client-restart.png`.

## Candidate Progress draw profile

The recorded 27.8 ms and 67.5 ms timings came from the 5,000 synthetic jobs in Progress. The History fixture independently draws 15,000 synthetic file edits and adds a 1,500-edit burst with the oldest row anchored.

Compared the same job fixture on the i7-12700 WSL2 host with Rust 1.98.1, the unoptimized worker Cargo dev profile with debug info and incremental builds disabled, Xvfb with Mesa Lavapipe, CPU affinity 2–7, and four Lavapipe threads. The launcher used English and the fixture switched to Japanese before the timed draw on every revision. An identical temporary probe around GPUI root draw recorded UI-thread CPU time. Request layout includes client element construction. Prepaint includes layout and hit testing. Paint records scene construction. The probe stayed in the profiling checkout.

| Revision | Progress draw wall time, ms (range) | Request layout CPU, ms | Prepaint CPU, ms | Paint CPU, ms | Scroll and draw wall time, ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| `95fd0156`, page-of-50 baseline | 27.9 (27.6–28.2) | 6.3 | 16.9 | 4.1 | 17.3 |
| `3cb84de8`, richer job cards | 52.4 (51.3–53.5) | 8.9 | 33.1 | 9.1 | 36.3 |
| `cd23ff28`, integration candidate | 58.5 (54.8–62.2) | 9.5 | 37.7 | 9.8 | 36.7 |
| Candidate with viewport-sized job rendering | 24.4 (22.6–26.3) | 3.3 | 15.0 | 5.5 | 14.7 |

Each row reports medians from two fresh fixture processes in the phase CPU pass. Earlier wall-time repeats on this host included 69.0 and 70.1 ms for `3cb84de8` and 70.2–93.7 ms for `cd23ff28`. The elapsed times varied across passes. In the phase CPU pass, the candidate added 30.6 ms of wall time over the page-of-50 baseline, including 20.8 ms in prepaint, 5.7 ms in paint and 3.2 ms in layout requests. Compared with the richer-card run, it added 6.1 ms of wall time, including 4.6 ms in prepaint.

The Progress overview now uses the GPUI list to lay out jobs near the viewport. It showed four job cards in the first measured frame and retains the 50-entry page navigation and the shared scroll surface with work details. The fixture timed the original 5,000 jobs before extending to 5,003. It exercised Older and Newer and checked the three jobs on the oldest page. The separate 5,003-detail scenario exercised Older and Newer and checked the oldest entry. The range test covered all 5,003 entries.

| History workload | `cd23ff28` wall time, ms | Updated candidate wall time, ms |
| --- | ---: | ---: |
| Initial 15,000-edit draw | 12.3–19.8 | 13.0–15.2 |
| 1,500-edit burst, projection and draw | 12.7–13.1 | 13.4–15.3 |

Both History runs showed 11 edit rows. The oldest row stayed visible during the burst and the separate Git list loaded its next page. The uninstrumented English and Japanese Linux UI runs and the tab-restart run passed. They covered the narrow Progress pane, the overall estimate of 2/3, pending and denied approvals, and the job detail. The response-agent test retrieved the saved server memo by topic through authenticated MCP from another conversation. The second memo test reopened the saved text after restart. All 22 desktop tests and both response-agent tests passed.
