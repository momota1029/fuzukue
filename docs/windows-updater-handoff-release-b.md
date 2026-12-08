# Release B Windows native runtime

Release B keeps Release A's PowerShell entry point for installations that have
not opted in. The native Start Menu entry points directly to the selected
`fuzukue-client.exe`. Its `--local-install ROOT` argument selects the enrolled
local installation. An explicit connection address uses the existing remote
client path and starts no local server.

## Enrollment and activation

On a fresh installation, print the channel and Ed25519 fingerprint for the
public key and compare them with a copy from an independently trusted host.
Supply the matching fingerprint to enrollment. Both roots must be new.

```text
fuzukue-server.exe native-fingerprint PUBLIC_KEY CHANNEL
fuzukue-server.exe native-init ROOT FEED PUBLIC_KEY CHANNEL FINGERPRINT WSL_DISTRO WSL_ROOT
```

For a sequence 6 installation, apply Release A and then Release B through the
existing signed update channel. Close the old session and enroll the already
installed pair. The migration reuses the profile and Toryo directories in the
existing self-update layout.

```text
fuzukue-server.exe native-migrate ROOT WSL_DISTRO WSL_ROOT
```

The opt-in requires a previous-slot updater that completes a recover
transaction in a separate prepared fixture. The fixture must have distinct
Windows and WSL install roots. Enrollment alone leaves native activation
disabled. After the probe succeeds, register the new Start Menu entry. The
existing self-update entry remains available for the legacy recovery procedure.

```text
fuzukue-server.exe native-opt-in ROOT RECOVERY_FIXTURE [FEED]
fuzukue-server.exe native-start-menu ROOT
```

## Normal operation

The local client verifies the executable and loopback listener owner before
connecting. The server authenticates its Windows and WSL Toryo routes before
publishing readiness. It accepts the selected update sequence, drains the local
session and both workers, stages that release on both hosts, and hands the
prepared transaction to the versioned updater. The updater waits for the
departing runtime, switches versions and the shortcut, and reconciles the
boot trial with the transaction's nonce. Installations with a pending journal
reconcile it before starting normal workers.

The server accepts `native-drain ROOT`, `native-force-stop ROOT` and
`native-revert ROOT` for the running opted-in installation. With the server
stopped, `fuzukue-client.exe --recover-local ROOT` requests recovery to the
previous signed cohort. Runtime diagnostics are in `native-server.log`,
`native-updater.log` and `handoff-v1.json` under the installation root.

Ordinary committed updates prune to the current and previous cohorts after
Windows and WSL agree on the result. A held revision or recovery decision
protects the retained files. Native runtime readiness is loopback-only until
the remote authentication contract is available. See the
[remote-client specification](remote-client-spec-2026-12-08.md).

## Disposable-root verification

Use the artifact inputs documented in
[the Release A handoff verification](windows-updater-handoff-stage2.md), with
the binaries built from the Release B source. Run this test on Windows while
using a dedicated NTFS `TEMP` and a writable WSL scratch path.

```powershell
cargo test --locked -p toryo-core --lib native_client_starts_server_and_server_rolls_back_unbootable_release -- --ignored --nocapture
```

The test enrolls a signed sequence 6 fixture, applies the compatible next slot,
and exercises the previous-updater recovery gate. It starts the installed
client, checks the server-owned listener, submits a signed update with an
unbootable candidate server, and checks that both hosts roll back, preserve
the high-water sequence, and boot the restored revision.
