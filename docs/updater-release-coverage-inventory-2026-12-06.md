# Updater release coverage inventory — 2026-12-06

## Evidence and limits

- Candidate: `integration/updater-combined-release`, revision `95e681d8aeaac4cc81eb952c43107512a8ef3584`.
- The recorded candidate run used the `cargo` suite with filter `update`: 138 passed, 0 failed. The saved record has no per-test names or raw Cargo output. A fresh `cargo test --workspace update -- --list` attempt in the retained updater checkout timed out twice during a cold compile (120 seconds each), with no names emitted. Therefore the 138 is an aggregate result, not a recoverable named test inventory.
- The original 36-test name list was lost. No item-by-item overlap can be asserted. The broad 138-filter run is not evidence that those 36 exact cases ran.
- Retained manifests are release-feed fixtures, not Cargo test manifests. They define signed channel metadata, release revisions, protocol range, and artifact identity; they do not identify which Rust tests executed.
- Sources: `/home/momota1029/fuzukue-verification-final/updater-lifecycle-verification.md`; isolated feed manifests below; release test scripts under `scripts/release/`.

## Named candidate coverage record

| Inventory ID | Candidate evidence | Named scope | Confidence |
|---|---|---|---|
| CAND-UPDATE-AGG | `cargo test`, suite `cargo`, filter `update`: 138 passed, 0 failed | Test names unavailable; cannot split by module or behavior from the saved run | Aggregate result only |
| FEED-OLD | Retained release manifest `395b5beec025363414680025969673fbac477fc9` | Previous signed release; schema 1; protocol current 2, min 1, max 2; Linux x64 and Windows x64 artifacts across Toryo, server, git-watch, and client roles | Fixture contents confirmed |
| FEED-CAND | Retained release manifest `95e681d8aeaac4cc81eb952c43107512a8ef3584` | Candidate signed release with the same protocol range and ten Linux/Windows artifacts (five roles per platform) | Fixture contents confirmed |
| CH-DOGFOOD | Retained `channels/dogfood/manifest.json` | Signed Dogfood channel points to candidate revision; payload records sequence 7 | Fixture contents confirmed |
| LIFE-BUSY | Follow-up rehearsal record, both WSL and Windows | Update is deferred while synthetic job `job-0000000000000009` is running | Observed in isolated rehearsal |
| LIFE-CLOSE | Follow-up rehearsal record, both WSL and Windows | Normal GUI close releases the busy state; state returns to ready and the job is observed Succeeded after relaunch | Observed in isolated rehearsal |
| LIFE-SIGNED-RELAUNCH | Recovered launch logs cited by the follow-up record | Signed update switches six components to candidate revision on WSL and Windows | Observed in preceding rehearsal, not the follow-up run; latest fresh WSL attempt remains incomplete |
| LIFE-NEW-TASK | Follow-up rehearsal record | New synthetic task succeeds and installation returns to ready; WSL ordinary user and Windows GUI token check reports unelevated | Observed on both platforms at sequence 6; fresh post-update WSL run remains unverified |
| LIFE-ROLLBACK | Follow-up rehearsal record | Coordinated Revert returns all three components to previous revision and reports reverted, sequence 6 | Observed on both platforms; reinstall after rollback hold remains unverified |

The release scripts provide additional named check groups, but their execution is not established by the 138 Cargo result:

| Release check ID | Script | Behavior represented |
|---|---|---|
| REL-ONE-LINE-LINUX | `scripts/release/test-one-line-linux.py` | Linux one-line installer, offline releases, native processes |
| REL-ONE-LINE-MACOS | `scripts/release/test-one-line-update.py` | macOS one-line update transaction, package apply and release/app version pairing |
| REL-MACOS-UPDATER | `scripts/release/test-macos-update.py` | macOS server installer and GitHub update scheduler |
| REL-MACOS-INSTALL | `scripts/release/test-install-macos.sh` | macOS install metadata and packaged app platforms |
| REL-UNIX-SETUP | `scripts/release/test-setup-unix.py` | Unix setup behavior |

These are script-level release checks, not named members of the 138 unless a separate log proves that connection.

## Mapping to release behavior

| Release behavior | Evidence | Coverage status |
|---|---|---|
| Select candidate from signed channel manifest | CH-DOGFOOD and FEED-CAND retained; prior rehearsal launch logs cite component switches | Partial: fixture and previous-run observation; current rehearsal did not repeat signed selection |
| Verify manifest protocol compatibility and artifact metadata | FEED-OLD and FEED-CAND contain protocol bounds and per-platform artifact names, sizes, hashes | Data retained; no named test or negative/boundary assertion established |
| Defer update while a job is active | LIFE-BUSY on WSL and Windows | Covered by isolated lifecycle rehearsal; Cargo test correspondence unknown |
| Finish work and release lease after normal close | LIFE-CLOSE on WSL and Windows | Covered by isolated lifecycle rehearsal; Cargo test correspondence unknown |
| Apply signed update on relaunch | LIFE-SIGNED-RELAUNCH | Observed in preceding rehearsal only; fresh WSL install/update still unverified per latest checkpoint |
| Start a new task unelevated after update | LIFE-NEW-TASK | Observed on both platforms at sequence 6; fresh post-update WSL task remains unverified |
| Roll back a failed/manual update | LIFE-ROLLBACK | Coordinated rollback observed on both platforms; same-revision reinstall after rollback was held and remains unverified |
| Install/upgrade through release entry points | REL-ONE-LINE-LINUX, REL-ONE-LINE-MACOS, REL-MACOS-UPDATER, REL-MACOS-INSTALL, REL-UNIX-SETUP | Test definitions exist; run evidence not found in this candidate record |

## Recoverable overlap with the original 36

- **Exact-name overlap:** 0 recoverable. The 36 names are absent, so no intersection count is supportable.
- **Behavior-level overlap:** the 138 aggregate filter plausibly overlaps updater code, but the filter and count do not show whether any of the original lifecycle cases are among it. Treat the overlap as unknown.
- **Independent behavior evidence:** busy deferral and completion/lease release were observed in the isolated WSL and Windows rehearsal. This evidence is not a recovered mapping to the original 36.
- **Retained-manifest overlap:** manifests help reconstruct the inputs for release-selection and compatibility checks, but are not evidence that a test case ran.

## Priority for targeted checks

1. **P0 — Fresh signed install/update and post-update WSL task.** The latest checkpoint says the existing WSL install is held after rollback and a separate fresh install was not completed. Use a fresh isolated feed/install; assert signature verification, component hashes, sequence advancement, unelevated task startup, and ready state. Do not clear the existing hold or touch live installs.
2. **P1 — Rollback hold and reinstall semantics.** Coordinated rollback to the previous revision was observed on both platforms, but a same-revision sequence 7 was held after rollback. Add an isolated test for the hold, then verify the supported recovery path using a fresh installation or different revision.
3. **P1 — Busy update lifecycle under failure and recovery.** Cover deferred update while work is active, normal completion, forced/abnormal exit, and lease cleanup; retain the observed normal-close path as a regression case.
4. **P1 — Manifest compatibility and artifact integrity boundaries.** Test unsupported protocol ranges, missing role/platform artifacts, size/hash mismatch, stale channel sequence, and previous/current revision transitions using the retained manifest shapes.
5. **P2 — Run and retain named outputs for release entry-point suites.** Execute each REL-* script in isolation and save per-test names, command, revision, and pass/fail output so future coverage can be mapped without inferring from a broad Cargo filter.

## Next evidence to preserve

For the next candidate run, retain the exact `cargo test --workspace update -- --list` output (or per-binary test listings), the exact test command and revision, and raw per-test result logs. Preserve the original 36-name manifest if it is recovered; otherwise keep exact overlap marked unknown.

## Live Dogfood rollout — 2026-12-06

The release source is `ed345c90a1c7c70923754fdd04fc444c5374ce12`, which is on local `main`’s first-parent history and contains `95e681d8aeaac4cc81eb952c43107512a8ef3584`. `d5d6dea5803a6052a4b9d319b94bd5693dd2c28c` adds a document only. No additional Git merge was needed. The fixture feeds and their sequence numbers above are separate from the live Dogfood channel.

Both live installations used legacy launchers and lacked an updater bootstrap, a trusted public key, and managed install state. The Windows `FUZUKUE_DOGFOOD_FEED` override was absent at process, user, and machine scope. The authorized first enrollment uses `toryo update init` as the regular user to trust the new key and create the previous signed cohort before applying the approved release.

- Dogfood signing public-key SHA-256: `29e3e473f2648c64723df1614e90a0a5a71384d6bf49c5f5a2e53453101e12b3`.
- Private key path: `/home/momota1029/.local/share/fuzukue-dogfood-release/signing/dogfood.private` (mode `0600`).
- Canonical local Dogfood feed: `/home/momota1029/.local/share/fuzukue-dogfood-release/feed`.
- Signed sequence 1: `395b5beec025363414680025969673fbac477fc9`, the rollback baseline, rebuilt from fresh source archives on both platforms. `history/dogfood/sequence-1.json` has SHA-256 `1e2fb6109072cae14bfb4be95990b537de8dcef27f592b6667a80c40ff3b774a`. The release manifest has SHA-256 `5563b5bdfda9a81136279010cedadc13ab7778cb237dab9b8e516811f1b37f21`. WSL staging verified the signature and reported sequence 1 ready with all three components at the baseline.
- Signed sequence 2: `ed345c90a1c7c70923754fdd04fc444c5374ce12`. `toryo update publish` accepted the first-parent revision and both native packages, totaling ten artifacts. `history/dogfood/sequence-2.json` has SHA-256 `2611310290dfe7e72243d8d0a4ebb9a82d0065a2f56f91be8cd9a69bc3e35ba1`. The release manifest has SHA-256 `fd709bf6189bbe974e32cd2655c927907e5189a4d3fb3807a529596976691bad`. Both releases declare protocol current 2, min 1, max 2.
- Windows and WSL staging verified sequence 1 and reported all three components ready at `395b5bee`. Disposable installs on both platforms applied sequence 2 and reverted every component to `395b5bee`. In both rehearsals the state reported `reverted` at sequence 2 with `ed345c90` held.

| Existing installation | Signed sequence after apply | Installed Toryo, server, and client | Previous Toryo, server, and client | Result |
|---|---:|---|---|---|
| Windows x64, `%LOCALAPPDATA%\Fuzukue-Dogfood` | 2 | `ed345c90a1c7c70923754fdd04fc444c5374ce12` | `395b5beec025363414680025969673fbac477fc9` | Paired Update exited 0 and status was ready. The existing Start menu entry launched the signed client, server, and Toryo. |
| WSL Linux x64, `/home/momota1029/.local/state/fuzukue-dogfood` | 2 | `ed345c90a1c7c70923754fdd04fc444c5374ce12` | `395b5beec025363414680025969673fbac477fc9` | Paired Update switched WSL first and status was ready. The restarted bridge reported the signed Toryo path and the worker ran as UID 1000. |

The legacy supervisor stopped from an unelevated Windows desktop session after it reported zero active threads and zero native Toryo jobs. The WSL preflight found no active jobs. The rollout saved the previous launchers and state snapshots under each live root’s `before-signed-update-ed345c90`. Installed keys matched the public fingerprint, and all five native files per platform per revision matched their signed manifest hashes. The live mirrors at `%LOCALAPPDATA%\Fuzukue-Dogfood\update-feed` and `/home/momota1029/.local/state/fuzukue-dogfood/update-feed` served the same signed sequence 2 envelope as the canonical feed.

The unelevated restart check negotiated protocol 2 with the running Windows server, saw the same 14 conversation threads, and listed files through the Windows and WSL Toryo routes. Both installations reported `busy` while the relaunched processes held their update leases. The post-launch checks used read-only requests. Linux headless UI verification passed with `scripts/shot.sh --fuzukue-client` on the docs-only successor. Checked captures include [job details](/var/tmp/fuzukue-dogfood-ed345c90.TfGjDDX7/ui-check/dogfood-progress-job-detail.png) and [history](/var/tmp/fuzukue-dogfood-ed345c90.TfGjDDX7/ui-check/dogfood-history-latest.png).

For manual rollback, close the managed client, allow both installations to release their leases, and run the Windows Dogfood supervisor's coordinated `Revert` action as the ordinary desktop user. It reverts Windows first and then WSL using both protocol windows. The rollout left both live installations at sequence 2.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Fuzukue-Dogfood\dogfood-windows.ps1" -Action Revert
```

Native cutover evidence is in [Apply.log](/mnt/c/Users/momot/AppData/Local/Temp/Fuzukue-Dogfood-release-ed345c90/Apply.log), [Verify.log](/mnt/c/Users/momot/AppData/Local/Temp/Fuzukue-Dogfood-release-ed345c90/Verify.log), and [Rehearse.log](/mnt/c/Users/momot/AppData/Local/Temp/Fuzukue-Dogfood-release-ed345c90/Rehearse.log).
