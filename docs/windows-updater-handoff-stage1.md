# Windows updater handoff and release packaging

The server owns feed selection, signature and protocol validation, staging,
worker lifecycle, routes, listeners, draining, and update coordination. The
short-lived updater takes over after shutdown begins. It waits for the declared
processes, acquires the installation and transaction locks, verifies the durable
journal and signed artifacts, switches the selected version and shortcut,
starts the server, and commits or recovers based on nonce-bound readiness.
The future shortcut points directly to the selected `fuzukue-client.exe`.
Stage 1 ships a protocol probe. The deployed launcher, shortcut and update
commands continue to use the existing execution path.

## Handoff version 1

The server persists the transaction and launches the verified updater for an
explicit installation root. The future handoff mode receives one UTF-8 JSON
object through an inherited anonymous stdin pipe, then reads EOF. The request
has exactly three fields. `version` is the integer `1`. `transaction_id` and
`restart_nonce` are independent, randomly generated 128-bit values encoded
as exactly 32 lowercase hexadecimal characters each. A request or result is
limited to 1,024 bytes.

The updater matches both identifiers against the durable journal under the
installation lock. It must independently validate caller and installation
identity, the selected revision and digest, the sequence, process identities,
and the artifact paths. The wire object alone authorizes no action. An unknown
version or field, malformed or stale identifiers, a mismatch, or an absent
journal stops the handoff before switching anything.

The updater records a result atomically with the transaction's durable
completion or recovery state. The restarted server can read it after the
original pipe and server process have gone away. The result repeats the three
request fields and adds `outcome`, one of `committed`, `rolled_back`, or
`recovery_required`. The receiver matches the result to the same transaction
and reconciles the journal and actual readiness. Schema 1 `state.json` remains
readable by earlier installers. The handoff journal and result live in separate
metadata. The Windows and WSL journal layout, process authentication, ready
timeout, and recovery commands belong to the stage 2 implementation.

The stage 1 Windows executable exits successfully for the single argument
`--handoff-version` and writes `1` to redirected stdout. Other invocations exit
with code 2 and perform no installation work.

## Delivery in a schema 1 release

Release packaging builds a separate x64 GUI `fuzukue-updater.exe`. The
existing schema 1 `windows_enrollment` entry
`artifacts/server/windows-x64/fuzukue-launcher.exe` carries it as a PE
overlay. The packager copies the complete launcher unchanged, appends the
updater PE, and ends the file with the updater length as a little-endian
64-bit integer followed by the 16 ASCII bytes `FUZUKUE-UPDATER1`. The payload
is bounded to 16 MiB. The new packager validates both architectures and the
completed overlay. The publisher checks the staged carrier for revisions
that include the updater target before making the signed head available.

The existing artifact size and SHA-256 cover the complete carrier. The signed
head binds that hash through the schema 1 manifest. The old installer sees the
same artifact name and copies the carrier as an opaque executable into the
server version directory. The launcher still runs the existing managed Toryo
command. Linux selects its usual artifacts and skips Windows enrollment.
There is no new feed path. The icon, managed PowerShell entry point, and the
existing Windows and Linux Toryo, server and client artifact sets stay in the
release.

When stage 2 extracts the payload, it must verify the whole carrier using the
selected signed manifest first. The updater goes to an immutable version
directory under a separately verified name. Stage 1 performs no extraction
during installation. The release signature here is the existing signed channel
and manifest chain. A future Authenticode policy must account for the overlay
format when choosing how to sign and distribute the launcher and updater.

## Compatibility checks

The release fixture uses an ephemeral signing identity and synthetic sequence
6 and 7 packages. It tests Windows artifact selection and the carrier's full
hash, including a changed payload byte. The installer tests interrupt a child
process before and after each schema 1 apply and revert journal write and
resume from the recorded state.

The ignored test `previous_toryo_applies_and_reverts_signed_updater_carrier`
takes an isolated baseline Toryo built from `b3cd802fa` through
`FUZUKUE_STAGE1_PREVIOUS_TORYO`. With a baseline binary for the test runner's
platform, the journal interruption test also asks that binary to read each
interrupted state. On WSL set `FUZUKUE_STAGE1_WINDOWS_INTEROP=1` when passing
the Windows baseline executable.
The apply/revert test needs a filesystem that supports the baseline
installation lock. For the separate
`previous_windows_parser_and_bundled_executables` test, set
`FUZUKUE_STAGE1_WINDOWS_BINS` to the directory of newly built Windows launcher
and updater binaries. That test runs the old Windows parser, the bundled
launcher and the extracted updater probe. Use a scratch `TMPDIR` with no
percent signs. Both tests create their own temporary installation and feed.
