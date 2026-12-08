# Launcher and registration inventory — 2026-12-08

Read-only observations made around 04:54–04:57 UTC on 2026-12-08. Paths and installed state can change. No launcher, feed, key, or enrollment was modified. This is an inventory of the routes found in the named user profile and checkouts, not proof that no other entry point exists.

## Windows shortcuts

Resolved using Windows WScript.Shell shortcut properties, including arguments and working directory. The three shortcuts found under the current user's Start Menu Programs are:

| Shortcut | Resolved route | Feed and key |
| --- | --- | --- |
| `Fuzukue Self Update.lnk` | PowerShell executes `C:\Users\momot\AppData\Local\Fuzukue-SelfUpdate\start-self-update-windows.ps1 -Root C:\Users\momot\AppData\Local\Fuzukue-SelfUpdate`. | Active SelfUpdate route below. |
| `Fuzukue Dogfood.lnk` | PowerShell executes `C:\Users\momot\AppData\Local\Fuzukue-Dogfood\start-dogfood-windows.ps1` with that root. | Stale: the live root contains only `rollback-before-b26d8a53/windows-state.tar`; the referenced script and live enrollment are absent. Effective feed and key cannot be established from the shortcut. |
| `Fuzukue.lnk` | `wscript.exe` invokes `Fuzukue-Dogfood\update-bootstrap\managed\launch.js` in the Dogfood root. Its encoded command resolves to managed `toryo.exe update start-windows .\update-install .\managed-dogfood-windows.ps1 -Root $PWD.Path -Tailscale` with logging. | Stale: the referenced `launch.js`, bootstrap and installation are absent from the live root. Feed and key are unverified; do not identify this as the SelfUpdate shortcut based on its name. |

No matching shortcuts were returned in the current user's Desktop or Startup, or the public Desktop, in the same query. The Dogfood rollback archives are retained at `C:\Users\momot\AppData\Local\Fuzukue-Dogfood\rollback-before-b26d8a53\windows-state.tar` and `/home/momota1029/fuzukue-dogfood-rollback-b26d8a53/wsl-state.tar`; their contents were not inspected for historical enrollment.

## SelfUpdate: launch, workspace and feed

`Fuzukue-SelfUpdate/self-update.json` selects Ubuntu-26.04, user `momota1029`, WSL repository `/home/momota1029/fuzukue-integration-v11`, WSL state `/home/momota1029/.local/state/fuzukue-self-update`, port 49964, and Tailscale. The Windows launcher clears inherited update override variables and invokes its installed Toryo `update start-windows`, passing that WSL repository, state and `update-bootstrap/dogfood-wsl.sh`. Windows `update-install/update-feed-source` points to `C:\Users\momot\AppData\Local\Fuzukue-SelfUpdate\update-feed` (WSL path `/mnt/c/Users/momot/AppData/Local/Fuzukue-SelfUpdate/update-feed`).

The WSL script selects explicit `--update-feed` first, then `update-install/update-feed-source`, then `$state/update-feed` as fallback. Its recorded source is `/mnt/c/Users/momot/AppData/Local/Fuzukue-SelfUpdate/update-feed`; this is the effective default for the installed WSL route, not `/home/momota1029/.local/state/fuzukue-self-update/update-feed`. An explicit override can change it. Both feed directories exist separately. At observation, their dogfood channel envelopes were identical and encoded sequence 5 and revision `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5`. Identical content at this instant does not establish a permanent synchronization relationship. Windows and WSL `update-install/state.json` each recorded that sequence and revision as current.

The four public-key files `~/.local/state/fuzukue-self-update/keys/trusted-public-key`, `~/.local/state/fuzukue-self-update/update-install/trusted-public-key`, `Fuzukue-SelfUpdate/trusted-public-key`, and `Fuzukue-SelfUpdate/update-install/trusted-public-key` have identical SHA-256 `ab5118ffcd6213555be743aa2c50d1f7f78f1756b4c37e63e91fb1dc75d6fd44`. This is a fingerprint of the public key file, not a secret or an independent signature verification. The v11 publishing config names `~/.local/state/fuzukue-self-update/keys/signing.pk8`; its private contents were not read.

The installed `worker-routes.toml` defaults to WSL and identifies WSL workspace `workspace-0000000000000001` and Windows workspace `workspace-000000000000000f`. The respective Toryo state records show the WSL workspace open at `/home/momota1029/fuzukue-integration-v11` and the Windows workspace open at `C:\Users\momot\fuzukue`. The older Windows workspace `workspace-0000000000000001` at `Fuzukue-SelfUpdate\workspace-windows` is closed. These workspace registrations are build routes, not separate proof of an update feed; their enclosing installation supplies the feed and key above.

## Checkout-specific update commands and preservation

`scripts/self-update.sh` derives its repository from its own script location and reads that repository's `target/self-update/dogfood.toml`; the calling shell's working directory alone does not select the enrollment. It resolves a commit and submits builds, publishing through that config; `--status` inspects its own checkout's runs. Do not run an update merely to inspect this inventory.

| Script checkout | Enrolled ref | Configured publication feed | Signing key / state |
| --- | --- | --- | --- |
| `/home/momota1029/fuzukue-integration-v11` | `refs/heads/integration/v11-self-update` | `/mnt/c/Users/momot/AppData/Local/Fuzukue-SelfUpdate/update-feed`, channel `dogfood` | `~/.local/state/fuzukue-self-update/keys/signing.pk8`; public key fingerprint above. Windows root and WSL state are the SelfUpdate installation. |
| `/home/momota1029/fuzukue` | `refs/heads/dev` | `/mnt/c/Users/momot/AppData/Local/Fuzukue-Dev-Reenrollment-Check/update-feed`, channel `dogfood` | `~/.local/state/fuzukue-dev-reenrollment-check/keys/signing.pk8`; the referenced state and Windows root were not present in the inspected directory listings, so its enrolled public-key fingerprint and operational status are unverified. |

Preserve the main checkout's `target/self-update/dogfood.toml`, `enrolled-ref`, and associated enrollment when working on v11; the main dev registration is distinct and should not be overwritten with the v11 configuration. The v11 checkout also has its own coordinator and run records. The Windows installer can refresh an enrollment and should be treated as a configuration-changing action; its repository and root arguments determine the installation it changes.

## Model-integration reference: evidence gap

The report mentioning `b10cf0602` and its requested source were not available in the inspected files; a request for that reference was sent to the front desk. Searches of the accessible library, the named v11 docs and source, and accessible release-record material did not independently identify a feed path or observation time for that revision. The retained `fuzukue-release-records/2026-12-08/native-091c9d1d5/live-dogfood/01-live-baseline.json` instead records both SelfUpdate installations at `f43b85fac41c3a847491d6c15f697e01902aa17c`, sequence 3, during 02:11:29–02:13:08 UTC on 2026-12-08; it records installations, not a feed observation of `b10cf0602`. Targeted searches of that live-dogfood directory and the `native-6f65d095/dogfood-activation` JSON records found no literal match. Some broader release-record searches were truncated and thus cannot establish absence. The currently observed sequence-5 revision and path above are a later observation and do not attribute the report's `b10cf0602` to either feed. Attribution remains open until a dated snapshot, report source, or equivalent evidence links that revision to a specific path and time.
