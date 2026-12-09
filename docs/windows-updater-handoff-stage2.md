# Windows updater handoff in Release A

The schema 1 launcher overlay carries the Windows updater. For a prepared
installation, the updater accepts `--apply`, `--revert` or `--recover`, followed
by `--install-root` and its absolute NTFS path. The same Windows user creates
the request and acknowledgement pipes. The request is the bounded v1 JSON
object sent on stdin, followed by EOF. Stdout carries the matching receipt.
The receipt can arrive while the departing processes still hold the installation
lease. The durable result is in `handoff-v1.json`.

The updater reads the enrolled install ID and WSL identity from
`handoff-install-id` and `handoff-wsl.json`. Apply also needs the selected
signed channel envelope in `handoff-channel.json`. The journal binds the
current and target carrier payload digests and the staged shortcut digests.
The shortcut and the two snapshots used by the native transaction are
`handoff-shortcut.lnk`, `handoff-shortcut.before.lnk` and
`handoff-shortcut.target.lnk` in that installation. The coordinator verifies
the schema 1 state and retained manifests, then checks the Linux participant
against the Linux Toryo artifact in an authenticated release manifest before
starting it through Windows' `wsl.exe`. The participant independently
checks the distro, UID, root, install ID, schema 1 slots and signed selection.

A fresh `recover` transaction selects the verified previous cohort. A recovery
request for an interrupted apply or revert reconciles the existing journal
decision. A successful boot trial starts the selected Windows and WSL Toryo
workers, starts the selected Windows server on a private loopback listener
with a route to the trial's native worker, and waits for the selected Windows
client to connect and report its revision
in the trial directory tied to the restart nonce. The updater records readiness
with the transaction, install ID and both cohorts. Trial processes and their
temporary profiles are released at the end of the handoff. Release A uses the
existing PowerShell launcher for normal sessions and ships with native
orchestration disabled.

## Packaged verification

Run the ignored Windows test `signed_carrier_executes_v1_with_wsl_participant`
on a Windows desktop with WSL available. Use a local NTFS directory for the
Windows test runner's `TEMP` and `TMP`. Build the release
`fuzukue-updater.exe`, `fuzukue-launcher.exe`, `toryo.exe`,
`toryo-server.exe` and `fuzukue-server.exe` under one directory. Set
`FUZUKUE_STAGE2_WINDOWS_BINS` to that directory. Build the Windows client
twice with `FUZUKUE_CLIENT_BUILD_ID` set to forty `1` digits and forty
`2` digits, respectively. Set `FUZUKUE_STAGE2_WINDOWS_CLIENT` and
`FUZUKUE_STAGE2_WINDOWS_NEXT_CLIENT` to the two client paths.

Set `FUZUKUE_STAGE2_WSL_TORYO` and `FUZUKUE_STAGE2_WSL_WORKER` to absolute
Linux paths to the built `toryo` and `toryo-server`. Set
`FUZUKUE_STAGE2_WSL_DISTRO` to the distro name and
`FUZUKUE_STAGE2_WSL_SCRATCH` to a writable directory on its Linux filesystem.

```powershell
cargo test --locked -p toryo-core --lib signed_carrier_executes_v1_with_wsl_participant -- --ignored --nocapture
```

The test creates disposable Windows and WSL installations with an ephemeral
signing identity. It packages the shipping executable, verifies and extracts
it from the signed carrier, and invokes it through the v1 pipes. The recovery
case has a signed but unbootable current Windows server. It checks that a
mismatched nonce gets no receipt, the real request gets acknowledged before
the Windows lease is released, both journals record the same ready previous
cohort, and the accepted sequence stays at the high-water mark. Each successful
case checks removal of its two disposable roots before printing the receipt and
the durable result.
