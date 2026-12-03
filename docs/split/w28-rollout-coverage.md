# W28 synchronized rollout: inventory, retained data and rollback

This is an analysis and proposed acceptance plan, not a deployment record or
a W28 pass. The user decided on 2026-12-03 that reception, work servers,
desktop and Android update together; old client/server interoperability is
not required. Rollback uses a matched set of revisions and corresponding data
restore points. Readers for existing stored data remain required. No running
service or device was inspected for this document.

The source inventory in [pruning-trace.md](pruning-trace.md) at `44e6c58`
and the recovered [rehearsal report](w28-rehearsal-report.md) provide historical
evidence, not proof of deployed versions. Protocol numbers identify source
branches, not deployed releases. A synchronized cutover still needs admission
control so a stale or offline client cannot operate against a new server until
it is updated; reject it with a usable update/recovery path. This is a cutover
safety assertion, not a mixed-version support promise.

## Deployment and rollback inventory

| Role / scope | Evidence available | Deployed revision and device status | Matched rollback revision and data restore point |
| --- | --- | --- | --- |
| Reception / front | `3e165c3aa149d1b8e441102b53aaf62c685f4a6b` was the split **rehearsal** revision. [README](README.md) calls `ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995` the live legacy baseline, without a current deployment attestation. | Unverified: actual artifact, build ID, host and deployment time. | Unverified: exact matched artifact and immutable front database, configuration and attachment restore-point IDs, capture time, location and digest. |
| Each work server, including A and B | Recovered P3–P5 describe two synthetic work servers at `3e165c3`, not production inventory. | Unverified: number and identity of deployed servers, revision on each and storage ownership. | Unverified: exact matched artifact per server and corresponding work database, workspace, artifact and configuration restore-point IDs, capture time, location and digest. |
| Desktop, every installation | `1bcc0b412b9e45d51d1a6e19b7e60c43daaee5bb` is a source baseline; P6/P13 describe synthetic enrollment and credentials. Neither establishes installed versions. | Unverified: every device, OS, artifact and revision, including Windows, Surface, offline and dormant installations. | Unverified: matched previous desktop artifact per platform and its local settings, drafts and sidebar state restore point. |
| Android, every installation | `ae2a59c` is the source baseline, advertising wire 82 and accepting servers from 18; Android was not run in the recovered rehearsal. | Unverified: every device, installed APK revision, signature/channel, offline status and retained local data. | Unverified: matched previous signed APK/channel and local settings and drafts restore point, including whether platform downgrade and data restoration are actually possible. |

No actual deployment revision, rollback set, or production restore-point
identifier can be established from these sources. The owner must record the
complete device and server denominator, including last-seen and offline status,
artifact digests and evidence timestamps. Unobserved devices remain **unverified**,
not assumed updated. Record the four roles as one named release set and the
previous four roles as one named rollback set; associate a consistent,
recoverable point for every state store and local device with that rollback
set. Do not substitute the rehearsal's generation-2 restore for a production
restore point. Record backup location, timestamp, digest, retention and a
successful isolated restore verification, plus any writes after the restore
point and their recovery or accepted loss. Do not claim rollback ready until
all entries are identified and tested together.

## Synchronized W28 gates

1. Verify exact artifacts and configuration on reception, every work server,
   desktop and Android against the named release set. Inventory offline devices;
   prevent admission until their update and local-data migration succeed.
2. Exercise the current release set end to end: desktop open/edit/conflict/save,
   build, PDF and sync; source cards, reviews and rendering; history paging and
   reconnect; approvals and permissions; account state; Android enrollment,
   workspace, prompt, attachments, retry and rendering; update and watch delivery.
   Shared operation details are in [routes.md](routes.md), [events.md](events.md)
   and [android.md](android.md). Record unsupported paths as failures, not
   evidence of old-wire compatibility.
3. Run the migrated-data fixtures below against the new readers and verify the
   listed observable assertions. The old wire thresholds and mixed-version
   matrices in the original `f143eeb` document are historical tracing aids,
   not W28 support obligations. Their removal from this plan does not authorize
   removal of a stored-data reader.
4. In isolation, restore the matched previous reception, all work servers,
   desktop and Android revisions with their corresponding pre-cutover data
   points. Verify cross-store identity, history, permissions, attachments,
   pending work and device state together. Then test re-cutover from that
   restored state. Never point an old binary at newly written data unless its
   reader compatibility is independently established; restoration is the
   rollback strategy.

## Migrated-data fixture specifications and explicit assertions

These are **proposed fixtures and W28 assertions**, not existing executable
fixtures or passed tests. Construct synthetic, non-secret legacy data using the
formats at the cited trace rows. Record source revision, exact input bytes and
hashes, expected logical records, migration command, destination and output
hashes. Run each fixture from a clean copy, after restart, after an interrupted
migration and retry where applicable, and after restoring the matched snapshot.
Compare logical identities and content, not only successful parsing. Each case
must report pass, fail or not run with durable evidence outside `target/`.

| ID / retained reader (trace) | Migrated-data fixture | Explicit W28 assertions |
| --- | --- | --- |
| D01 sidebar local (16) | Per-device legacy closed thread, memo and material IDs; include an offline device and duplicate import. | After update and migration each ID retains its own closed state; repeated import and restart neither duplicate nor reopen rows. A device not tested is unverified. |
| D02 request drafts (18) | Legacy draft with original thread ID and text, plus a missing-thread draft. | Valid draft survives restart attached only to its original thread; missing thread is surfaced for recovery and is never silently sent elsewhere. |
| D03 permission disk settings (21) | Every old on-disk permission value, including five modes, on separate synthetic workspaces. | Migration and restart preserve each intended effective permission; no mode gains authority. Restore returns the previous setting. Wire conversion is a separate concern. |
| D04 GitHub account state (22) | Synthetic legacy credential/account, plus a conflicting shared account; no real secrets. | Expected account association and authorization survive migration and restart; conflict is explicit and does not overwrite or expose credentials. Restored state uses the matching old revision. |
| D05 `.tojihimo/` (25) | Unmigrated maps, patches, Git mapping, card IDs and anchors; include conflict and interrupted retry. | Maps and patches, anchors and IDs match expected content; conflicts remain visible; retry is idempotent with no lost or duplicated cards. |
| D06 workspace layout and personal memos (26) | Markerless `threads/`, `inbox/`, `outbox/`, `target/recipe-logs/` and separately stored personal memos, with links and attachments; include partial migration. | Histories, relative links, attachment IDs and bytes, logs and memo contents survive migration, retry and restore. The named `target/` is a legacy input, not the evidence location. |
| D07 history and payload readers (27) | Both timeline JSONL names, Markdown, segments, large payload sidecars and old save backups, including mixed formats, missing and corrupt inputs. | After import, pagination and restart preserve order, text, tool details, IDs and payload hashes; recover valid saved backups. Missing or corrupt input produces an explicit recorded outcome without silently reporting complete migration. |
| D08 append log (28) | History with append flag on, then restart with `FUZUKUE_THREAD_APPEND` off; include interrupted fold and corruption. | All pages and messages remain readable and ordered; fold/retry produces no duplicates or loss. Corruption is reported explicitly. |
| D09 watch state (29) | Old `watch.json`, new `watch-v1/watch.json`, cursor, delivered and pending notices. | Migration and restart preserve cursor and pending/delivered distinction; expected notices are delivered once. Matched snapshot restore and re-cutover do not silently lose or duplicate notices. |
| D10 configuration and registration (30) | Old-only XDG config and workspace registrations, conflicting old/new settings, endpoint and WSL launch inputs. | Expected precedence, endpoints and registrations survive migration and restart; isolated matched restore recovers previous configuration. Record platform-specific unrun cases. |
| D11 workspace and deck readers (32) | Separate and mixed `plan.md`, `cards.toml`, `harness.toml` and `deck.toml` workspaces with IDs and relative links. | Search, select and open return the expected records; IDs and links resolve after migration and restore. Unsupported input is reported, never silently dropped. |
| D12 Android local state (33) | Retained old URL/origin, channel and workspace/thread-keyed drafts, with two threads and an offline device. | After signed upgrade, correct endpoint/channel and mappings persist; each draft remains on its own thread and cannot be sent to the wrong one. Verify matched rollback and app-data restoration on each supported device; otherwise mark unverified. |
| D13 migrated attachment and saved views/cursors (27) | History with an owned attachment, non-empty saved views and stream cursors; include another user and stale generation. | Owner can discover and download the migrated bytes with matching digest; another user is refused. Views and cursors replay correctly and stale generation is rejected. Stored bytes alone do not prove public access. |

The split offline importer at `3e165c3` requires `offline-migration`,
stopped legacy writers and a reserved destination identity; scanning a journal
or restoring a database does not establish semantic coverage. Where a reader
or importer does not implement a case, mark it failed or not run and retain
the reader requirement. Do not fabricate fixture results.

## Evidence and decision record

The recovered rehearsal was at `3e165c3`; its original reports, logs, drivers
and screenshots are lost. P4/P15 describe fixture database restore and selected
rows, and P19 describes stored attachment bytes only. P14 says select-previous
rollback; it does not identify a production matched revision set or data points.
Android, multi-host, production retention, saved-view/cursor replay, import
interruption and corruption were not run. Migrated attachment download and
desktop edit/build/publish did not pass. These gaps still block a complete W28.

For each gate and fixture record owner, date, environment, exact release and
rollback artifact IDs, relevant data-point IDs, provenance and hashes, steps,
expected and actual results, evidence location and pass/fail/not run. A recovered
summary or source inspection is not a test pass. Keep each unverified role,
device, restore point and fixture visible until independently verified. A later
code-removal decision must separately demonstrate that all retained-data inputs
are readable or safely migrated and that the matched rollback and restore work.
