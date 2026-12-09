# Dogfood self-update cutover to main (2026-12-08)

Historical runbook for the December 8 cutover. For the current Windows root and migration command, see [self-update re-enrollment](self-update-reenrollment.md).

This procedure changes the live WSL and Windows launch routes from the v11 integration checkout to the main checkouts. It is an owner-run maintenance operation. Run it only after the feed-source fix from `cutover-feed-source` is present in the main checkout.

The earlier 2026-12-08 inventory recorded both native installs at sequence 5, revision `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5`, previous revision `f43b85fa`, with no hold. A later read of both `update-install/state.json` files found sequence 6, current `e260c3b4a20de5ef7080d0aec1a93fae59006520`, sole previous revision `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5` for each component, and no hold or transaction. This is an observation, not a pin for a future window. Re-read the owner-visible status immediately before starting; stop if either host has advanced from the agreed window baseline, is held, or differs from the other.

## Reconciliation and transition evidence

- The active `Fuzukue Self Update.lnk` uses the installed Windows launcher. The observed `self-update.json` still routes WSL to `/home/momota1029/fuzukue-integration-v11`; the main checkout's existing enrollment is `refs/heads/dev` and points to the separate `Fuzukue-Dev-Reenrollment-Check` feed. The route and enrollment therefore still need the switch below; the sequence 6 installation alone does not prove cutover. The other two inventoried Start-menu shortcuts have missing targets. See `launcher-registration-inventory-2026-12-08.md` for the observation's scope.
- After cutover, with no explicit feed override, the effective Windows feed must be `C:\Users\momot\AppData\Local\Fuzukue-SelfUpdate\update-feed`; the effective WSL feed must be `/mnt/c/Users/momot/AppData/Local/Fuzukue-SelfUpdate/update-feed`. These are Windows and WSL spellings of the same Windows directory, as recorded in the respective persisted `update-feed-source` files. WSL selects an explicit `--update-feed` first, then its persisted source, then its local fallback. The separate `/home/momota1029/.local/state/fuzukue-self-update/update-feed` is not the effective default merely because its channel currently matches. The main checkout's publisher must also be configured for the shared Windows feed, not the existing dev feed.
- `fuzukue-release-records/2026-12-08/native-e260c3b4a/verification-index.json` records a verified staged sequence 6 for `e260c3b4a20de5ef7080d0aec1a93fae59006520`; at that earlier verification both live feeds still showed sequence 5. Later direct reads of both feed heads show the same sequence 6 envelope, and both installation states show sequence 6. The staged verification is not itself a live publication or activation record, and matching feed heads do not prove ongoing synchronization.
- The earlier live records `native-091c9d1d5/live-dogfood/11-seq4-activation.json`, `12-restoration.json`, and `14-seq5-reapplication.json` record activation of `091c9d1d5`, restoration of its sole predecessor `f43b85fac41c3a847491d6c15f697e01902aa17c` on both hosts, then explicit reapplication of the same `091c9d1d5` SHA on both at sequence 5 with the hold cleared. The recorded publication time in `13-seq5-publication.json` (12:05 +09:00) is later than the reapplication observation in `14-seq5-reapplication.json` (12:00 +09:00), so their exact ordering is unresolved without further evidence.
- No corresponding live transition record was found for restoring sequence 6's sole predecessor `091c9d1d5` and explicitly reapplying `e260c3b4a` on both hosts. Current state and retained version directories establish neither transition. Treat that restore-and-reapply proof as missing; do not perform a rollback merely to fill this checklist during the route switch.

## Before the window

1. In a normal, non-administrator Windows PowerShell session, confirm that both checkouts are clean and on main, and that main contains the feed-source fix:

   ```powershell
   git -C C:\Users\momot\fuzukue status --short --branch
   git -C C:\Users\momot\fuzukue log -1 --oneline
   wsl.exe -d Ubuntu-26.04 -u momota1029 --exec git -C /home/momota1029/fuzukue status --short --branch
   wsl.exe -d Ubuntu-26.04 -u momota1029 --exec git -C /home/momota1029/fuzukue log -1 --oneline
   ```

   Both status commands must show a clean `main`. Do not reset, clean, or overwrite either checkout to make it clean. Resolve unrelated changes first.

2. Arrange a quiet window. Pause new dogfood work and wait for active jobs to finish. Close the Windows Fuzukue session and wait for its managed session lock to be released before running setup. Do not remove registrations or files yet.

3. Record the current non-secret install metadata for comparison: each host's sequence, current and previous revisions, hold state, and feed-source path. Confirm the WSL fixed source is `/mnt/c/Users/momot/AppData/Local/Fuzukue-SelfUpdate/update-feed` and the Windows fixed source is `C:\Users\momot\AppData\Local\Fuzukue-SelfUpdate\update-feed`. Check that the trusted public-key files exist and that version directories remain present; never display or copy any key or owner-key file.

## Switch both routes

4. From the Windows main checkout, run the existing installer against the existing install and WSL state. Keep the same distro, user, root and WSL state; explicitly select both main checkouts. `-NoLaunch` leaves the actual route switch to the next step:

   ```powershell
   $repo = 'C:\Users\momot\fuzukue'
   & (Join-Path $repo 'scripts\install-self-update-windows.ps1') `
     -Repository '/home/momota1029/fuzukue' `
     -WindowsRepository $repo `
     -Distro 'Ubuntu-26.04' `
     -WslUser 'momota1029' `
     -WslState '/home/momota1029/.local/state/fuzukue-self-update' `
     -Root (Join-Path $env:LOCALAPPDATA 'Fuzukue-SelfUpdate') `
     -NoLaunch
   ```

   This runs WSL setup's `prepare` and `install` actions. The existing install state is reused: `install` initializes it only if `update-install/state.json` is absent. Do not delete or recreate either `update-install` directory. The configured feed and trusted keys stay at their existing paths; the WSL launcher now reads its own `update-install/update-feed-source` before considering a local dogfood feed.

5. Before launching, inspect only non-secret routing fields. In `%LOCALAPPDATA%\Fuzukue-SelfUpdate\self-update.json`, verify `repository` is `/home/momota1029/fuzukue` and `windows_repository` is `C:\Users\momot\fuzukue`. In WSL, verify `/home/momota1029/fuzukue/target/self-update/dogfood.toml` names the same repository, existing Windows update feed, existing signing-key path, and existing WSL state. Verify both `update-feed-source` files still point to their pre-window feeds. If any value differs, do not launch; restore the recorded route values without touching key files or install history.

6. Start through the installed route, using the script installed by setup:

   ```powershell
   & (Join-Path $env:LOCALAPPDATA 'Fuzukue-SelfUpdate\start-self-update-windows.ps1') `
     -Root (Join-Path $env:LOCALAPPDATA 'Fuzukue-SelfUpdate')
   ```

   This start uses the updated `self-update.json`; it directs Windows to `C:\Users\momot\fuzukue` and WSL to `/home/momota1029/fuzukue`. Use the Windows managed owner route, not generic WSL supervise. The normal entry clears feed override environment variables. A fresh launch can automatically check and apply an offered release: inspect the signed channel and confirm that any offered update is intended before starting. If the required sequence or revision must remain pinned and a newer release is offered, stop and resolve that before launching.

7. Verify both hosts before resuming dogfood work: both launch routes resolve to the main checkouts; both installs retain the same feed-source paths, trusted-key file presence, sequence, current revision, previous revision, and no-hold state recorded before the window; and the prior version directories are still present. Confirm the new WSL Toryo workspace is open and the dogfood worker is healthy. If any check fails, pause work and use the existing owner rollback procedure while leaving the v11 checkout and registration intact.

## Retire only after successful verification

After the new routes have operated successfully and the owner has confirmed no remaining consumers:

- Retire the old WSL Toryo workspace registration for `/home/momota1029/fuzukue-integration-v11` and its old workspace-id through the Toryo owner session. Confirm the new workspace is open before removing the old registration.
- Remove the v11 checkout `/home/momota1029/fuzukue-integration-v11` and its `target/self-update` enrollment only after checking that no launcher, publisher, or job still references it.
- The former disposable `refs/heads/dev` enrollment uses the same `/home/momota1029/fuzukue/target/self-update` path as the new main enrollment. After setup, retain that directory and its new main configuration; do not delete it as obsolete dev metadata. Keep the Git branch itself if it has another use.
- Remove the dead Start-menu shortcuts `Fuzukue.lnk` and `Fuzukue Dogfood.lnk`; inventory found both targets missing. Keep the active `Fuzukue Self Update.lnk`.

Keep both native `update-install` trees, both fixed feeds, both trusted-key files, and all current/previous version history. Do not retire the v11 registration or checkout as part of the initial route switch.
