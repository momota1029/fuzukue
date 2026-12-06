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
