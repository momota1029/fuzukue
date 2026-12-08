# Archived evidence audit: retirement, restoration, and model settings (2026-12-08)

Scope: archived observations only. “Release B” live installations are not identified by a verified release ID in the material inspected; do not assume that the historical sequence 5 or 6 is their current state. No live installation was changed or checked for this audit. The acquisition ledger was empty; the named records below were directly accessible, but no missing source is inferred from the empty ledger.

## Entry-point retirement

- [Launcher inventory](launcher-registration-inventory-2026-12-08.md) is a scoped pre-cutover observation: the WSL v11 enrollment and Windows shortcut still routed through the integration checkout. It does not prove a machine-wide absence of other entry points.
- [Cutover record](/home/momota1029/fuzukue-release-records/2026-12-08/cutover-main/record.json) lists retirement of the main checkout's `refs/heads/dev` publisher enrollment and the v11 integration enrollment; its post-cutover publisher status checks both exit 1, indicating unenrolled. Syntax and feed resolution checks passed. It retains the normal Windows Start Menu shortcut. Its top-level status says `staged_pending_owner_restart`; its earlier pending-route notes are not a final result.
- The same record's later `v11_retirement` observation at 06:41:06 UTC reports an open WSL main workspace `workspace-0000000000000015`, Windows worker route to that ID, self-update repository at `/home/momota1029/fuzukue`, and no old references in the named configuration, running-process arguments and shortcut checks. It records removal of the v11 worktrees. This is scoped historical evidence, not proof about every possible entry point today. The old workspace journal/history and historical references are distinct from active routing. [Deleted branch inventory](/home/momota1029/fuzukue-release-records/2026-12-08/cutover-main/deleted-v11-branches.txt) records deleted local branch names and tips; retained historical or remote-tracking references should not be equated with active entry points.
- [Cutover procedure](update-cutover-to-main-2026-12-08.md) records sequence 6 as a later historical observation; matching feed heads at one instant do not establish permanent synchronization. The archive's older [stop record](/home/momota1029/fuzukue-release-records/2026-12-08/native-091c9d1d5/live-dogfood/05-activation-restoration-reapplication-retirement.json) reports those actions not yet performed at 02:16 UTC, before the later owner-session observations below.

## Activation, restoration and reapplication

- [Sequence 4 activation](/home/momota1029/fuzukue-release-records/2026-12-08/native-091c9d1d5/live-dogfood/11-seq4-activation.json): at 11:50 JST both hosts recorded current `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5`, sequence 4, previous `f43b85fac41c3a847491d6c15f697e01902aa17c`, no hold; running paths/processes were recorded.
- [Restoration](/home/momota1029/fuzukue-release-records/2026-12-08/native-091c9d1d5/live-dogfood/12-restoration.json): at 11:55 JST, both revert commands exited 0; both states retained sequence 4, current `f43b85fa…`, no previous and held `091c9d1d5…`. The owner reported a model-selector UI regression.
- [Sequence 5 publication](/home/momota1029/fuzukue-release-records/2026-12-08/native-091c9d1d5/live-dogfood/13-seq5-publication.json) reports an identical release payload and replacement with a pre-signed head on both feeds; the held revision made automatic checks report current. [Explicit reapplication](/home/momota1029/fuzukue-release-records/2026-12-08/native-091c9d1d5/live-dogfood/14-seq5-reapplication.json) records both hosts at sequence 5, the same `091c9d1d5…` SHA, previous `f43b85fa…`, hold cleared, with running process evidence.
- **Unresolved chronology:** publication is timestamped 12:05 JST, later than the reapplication observation at 12:00 JST and its 11:59 JST completion log. The files describe the intended sequence but do not establish the actual publication-before-reapplication ordering. Obtain underlying timestamped feed and updater logs before asserting it.

## Five roles and effective settings

The [five-role specification](model-selection-spec-2026-12-08.md) defines front desk, light work, heavy work, consult and bulk work, with global defaults, per-chat overrides and changes effective on the next turn/job. The [global screenshot](/home/momota1029/fuzukue-release-records/2026-12-08/model-selection/global.png) and [chat screenshot](/home/momota1029/fuzukue-release-records/2026-12-08/model-selection/chat.png) are fixture UI evidence, not live configuration or runtime execution evidence.

| Role | Archived fixture global model / displayed effort | Release B effective model / effort |
| --- | --- | --- |
| Front desk | Codex `fixture-model` / default | Unverified |
| Light work | Codex `fixture-model` / default | Unverified |
| Heavy work | Codex `fixture-model` / default | Unverified |
| Consult | Codex `fixture-consult` / default | Unverified |
| Bulk work | Codex `fixture-model` / default | Unverified |

The fixture chat shows a front-desk override `fixture-consult` / high and the other four following defaults. “Default” does not specify the CLI/provider's resolved effort. A displayed selection alone does not prove what a real request used. The spec includes explicitly labeled assumptions about migration and fallback; these are not observed effective values.

## Checks still required on live Release B

1. Identify both Windows and WSL installations by host, installed build/revision, channel and observation time. Read current/previous revisions, sequence, hold and transaction on each, actual effective feed source and feed head/signature. Compare to the agreed baseline; do not assume sequence 6 remains current or that feeds remain synchronized.
2. In an owner session, resolve the actual Start Menu shortcut, launcher and service/task routes, running executable paths/arguments, Windows worker route and WSL Toryo workspace ID/root; verify the main workspaces are open and workers healthy. Check the scoped retired publisher enrollments and old entry points without reading or exposing owner keys. Distinguish historical journal/refs from active routes.
3. If Release B acceptance requires a fresh restoration exercise, arrange a controlled owner-led test on both hosts: capture baseline and one previous version, activate, revert, verify the held revision blocks automatic reapplication, then explicitly reapply the same SHA at a higher sequence and verify hold clearing, states and running binaries. Record timestamps and signed feed evidence in chronological order. Historical success is not a fresh Release B test.
4. For each of the five roles capture global model and effort, per-chat default/override and resolved model/effort for the next real turn or job on each relevant installation. Verify actual request/job metadata or provider invocation, including resolution of default effort, and test that a changed setting applies to the next turn/job while already-running work remains unchanged. Include per-chat override and return to global for each role; capture both configured and observed results.
5. Verify the model-selection UI regression is absent in the actual Release B client: settings in the intended pane, all five controls, and no intrusive chat header selector. Preserve build identity, screenshots, time and logs with the results.

No live acceptance check above was run as part of this archive audit.
