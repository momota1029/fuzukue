# Toryo entrypoints and status retest evidence — 2026-12-09

Scope: read-only inspection on HNO3 and static inspection of checkout `a671a643a73324c1be07acfd5d63654407ed593a`. No deployment or successful status request was performed. Build outputs, packaging paths and live installations are distinct; no release identity is inferred from a development binary.

## Observations

- At 05:58:53 JST on HNO3, Linux WSL2 `6.18.58.1-microsoft-standard-WSL2`, the ordinary `toryo status` command produced `/bin/bash: line 1: toryo: command not found` and exit 127. `type -a toryo toryo-server` found neither. The observed PATH includes `~/.local/bin` and `~/.cargo/bin`. The shell therefore failed before Toryo or its status protocol started; this does not diagnose the server, owner route, or model.
- The checkout has `target/debug/toryo` (SHA-256 `4ad3f7f91b328b21e1407551b15afee3b4d92c8e36f59f38c7629d1119b712e2`, mtime 2026-12-09 00:32:15 JST) and `target/worker-shared/debug/toryo` (SHA-256 `f34d5f4d4b835482aacdf0368b53dc439f108d793fc53a62f89be2b01a001a85`, mtime 2026-12-08 23:18:10 JST). Both report `--build-id` as `development`; neither was resolved by the shell. These do not establish an installed binary or source revision.
- Front desk identified historical self-update roots as WSL `~/.local/state/fuzukue-self-update` and Windows `%LOCALAPPDATA%\Fuzukue-SelfUpdate`. HNO3's normal `Fuzukue v2.lnk` previously pointed to `C:\Users\momot\AppData\Local\Fuzukue-ZnO-Dogfood-Build\build-windows\release\fuzukue-client.exe` with `127.0.0.1:49964` (client build `2ab6e8c831004669b535147810da78ab5ed7d893`); a separate Self Update shortcut invoked `start-self-update-windows.ps1` through PowerShell. These historical observations do not establish the currently running server or Toryo executable. See [launcher inventory](launcher-registration-inventory-2026-12-08.md).
- On HNO3 native Windows, PowerShell 5.1 `Get-Command toryo,toryo.exe,toryo-server.exe -All -ErrorAction SilentlyContinue` returned no commands in that process environment. This does not establish that no binaries exist elsewhere or what a different interactive user's PATH resolves. Installed paths and running processes remain unacquired.
- The WSL dogfood script defaults to `~/.local/state/fuzukue-dogfood/bin/toryo` (overridable via `--state` and `FUZUKUE_UPDATE_TORYO_DIR`), calls it by full path, and keeps an updater bootstrap at `$state/update-bootstrap/toryo` ([script](../scripts/dogfood-wsl.sh)). These are configured defaults, not observed live installations. The Linux release build compiles `toryo-core --bins` and packages `artifacts/toryo/linux-x64/toryo` and `toryo-server` ([build script](../scripts/build-update-linux.sh)). Windows dogfood build copies `toryo.exe` and `toryo-server.exe` into a configurable destination defaulting to `%LOCALAPPDATA%\Fuzukue-Dogfood\bin` ([build script](../scripts/build-dogfood-windows.ps1)). Packaging or copying does not itself establish PATH registration.
- Source entrypoints are [toryo.rs](../crates/toryo-core/src/bin/toryo.rs) and [toryo-server.rs](../crates/toryo-core/src/bin/toryo-server.rs). Current source routes `toryo status` to the status client on Unix and Windows. The client contacts the local fuzukue-server, not Toryo directly: it discovers server port and default Toryo owner route, with explicit port and key options available. See [status specification](toryo-status-command-spec-2026-12-08.md). Source presence is not deployment evidence.

## Five-role configuration

The five roles are front desk, light work, heavy work, consult and bulk work. The [role specification](model-selection-spec-2026-12-08.md) defines global defaults and per-chat overrides resolved for the next turn or job. The CLI status request uses the global light-work selection; the front-desk status tool uses the conversation's light-work override. The archived fixture values in [Release B audit](release-b-archived-evidence-audit-2026-12-08.md) are not live settings.

| Role | HNO3 Windows effective model / effort | HNO3 WSL effective model / effort |
| --- | --- | --- |
| Front desk | Unacquired | Unacquired |
| Light work | Unacquired | Unacquired |
| Heavy work | Unacquired | Unacquired |
| Consult | Unacquired | Unacquired |
| Bulk work | Unacquired | Unacquired |

The worker does not have the front-desk `get_server_settings` operation; request `{"models":true}` on each relevant live server and obtain the conversation overrides and runtime job/turn metadata separately. Record backend, model, configured effort, resolved effort, source, time and server build. A default effort label alone does not establish provider-resolved effort. The acquisition ledger had no entries at inspection.

## Retest after deployment

1. Record host, user, timestamp, deployment channel and release SHA, signed manifest/artifact digest, and actual installed CLI and server executable paths, hashes and `--build-id`. Identify the active launcher, service/process, and selected Toryo route without exposing key contents. Compare paths to packaging and PATH. Capture native Windows and WSL independently.
2. In the normal intended WSL login/session, record `type -a toryo`, resolved path, `toryo --build-id` and hash, then run the ordinary `toryo status` with no substitute executable or extra flags. Record stdout, stderr and exit code, timestamp, fuzukue-server build and health, selected environment, and any job IDs. A missing command is a deployment/PATH failure; a connection, authentication, route or model error is a separate result.
3. Confirm the selected local server and its config/route and port; the documented default port is 7878, while environment and explicit arguments can override discovery. Record key *path/source* and readability only, never key contents. The status endpoint is loopback-only. Run a job-specific request only if a known active job exists, and preserve its ID and result. CLI status uses global light-work settings.
4. Repeat in the intended native Windows session using its ordinary `toryo status`, recording resolved executable and equivalent evidence. Capture all five global settings and relevant per-chat overrides, then actual invocation metadata for resolved model/effort. Preserve errors and partial host results; do not treat an empty job list, fixture, or a debug binary invocation as proof of deployed status functionality.
