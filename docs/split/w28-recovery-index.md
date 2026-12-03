# W28 recovery and adaptation index

Recovered input files and historical runner under [tests/fixtures/w28](../../tests/fixtures/w28/README.md) are copied from `w28-synthetic-fixtures` commit `4722a2efcb3bfab80d787ddd24a7471e0373c230`. Earlier checkpoints `48a6f4f` and `cbac38a` are identified in [fixture preparation](w28-synthetic-fixture-preparation.md) and [storage trace](w28-storage-trace.md). They contain invented data, not original W28 stores. Original reports, logs, drivers and 15 screenshots remain unacquired; [recovered report](w28-rehearsal-report.md) is a historical summary, not a rerun.

| Case | User-visible behavior | Checks to adapt |
| --- | --- | --- |
| D01 | Closed sidebar and material rows remain closed per device after import and restart. | Split sidebar import RPC; separately exercise offline second device. |
| D02 | Draft returns to the correct thread; orphan is visible and cannot be misdirected. | Split WorkspaceRequest and recovery routing. |
| D03 | Permission mode persists and edits obey it without authority increase, including old alias. | Split settings events and authenticated scoped work dispatch; candidate lacks `9d914b9`. |
| D04 | GitHub account association survives and conflicts are visible without leaking credentials. | Account migration and conflict behavior; inert placeholders are not real authentication. |
| D05 | Source cards, anchors and edits survive migration, interruption and retry. | Old/new storage paths and reader implementation; verify real semantic contents. |
| D06 | Threads, links, attachments, output, logs and personal memos survive migration and restore. | Layout markers, owner roots and old target paths. |
| D07 | History and tool details remain ordered and readable; missing/corrupt data is reported. | Historical split history/detail endpoints, pagination and sidecars. |
| D08 | Appended messages remain once and in order after interrupted fold, paging and restore. | Append writer, checkpoint and Reader restore point; exercise the entire sequence in one run. |
| D09 | Watch cursor survives and pending notifications arrive once. | Historical watch migration, delivery acknowledgement and rollback fence. |
| D10 | Server settings and registered workspaces remain usable across config migration and restore. | XDG/WSL precedence and platform-specific launch. |
| D11 | Search, selection and links work for older and current deck layouts. | Historical split SearchDecks/SelectDeck/SelectPaper and precedence. |
| D12 | Android connections and drafts remain tied to their device and thread. | SharedPreferences fixtures are not signed-device upgrade/downgrade or offline proof. |
| D13 | Owner can find and download restored attachments and recover views/history; others are denied. | Front/work stores, split public RPCs, bulk handles, cursor generation and split backup/restore are retired-topology-specific; adapt to present interfaces while preserving authorization and bytes. |

## Gaps and safe use

- D03's legacy importer store and its corresponding W22 snapshot have not been acquired or matched. The six synthetic `thread-sessions.json` inputs are not that store or snapshot. Reconstruct neither as historical evidence; identify the matching source store, revision and snapshot before claiming import or rollback coverage.
- D08's actual Reader restore point has not been acquired or linked to the tested run. A regenerated append log or the synthetic thread is not that restore point; preserve the base/log identity and evidence chain when rebuilding the end-to-end Reader sequence.
- The D03 fix commit exists but is not in candidate `3ad169a`; see [caller map](candidate-caller-map.md). The D08 and D03 narrow historical passes do not close the missing source/restore evidence.
- `run.py` is copied as historical source. It requires `48a6f4f` as an ancestor of HEAD, stages branch-specific changes and tests, and uses `3e165c3` split overlays. Current HEAD does not contain that baseline, and the associated test-code changes from `4722a2e` were not applied to main. Do not run its commands here as current acceptance checks. Use a separate checkout of that exact branch for historical reproduction, or adapt its tests to the present architecture. Invoke with `python3` because the recovered copy's executable bit is not guaranteed.
- The acquisition ledger had no entries. Inventory records the original paths and archive searches, and does not claim all external backups exhausted. A Windows refs bundle was reported but not checked. Six surviving synthetic restore stores were reported in thread 236696; matching them to a previous release was not established. No live user data or credentials are included.
