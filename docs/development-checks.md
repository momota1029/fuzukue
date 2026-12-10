# Development checks

Run the check script for your operating system from the repository root.

| Environment | Command |
| --- | --- |
| Linux or WSL | `scripts/check.sh` |
| Windows x64 with MSVC and the Windows SDK | `.\scripts\check.ps1` |
| macOS (unverified) | `scripts/check-macos.sh` |

The default runs server tests, i18n tests, and a client type-check in that order.
Cargo runs offline with the lockfile, so use a populated Cargo cache. The scripts
stop at the first failure and honor `CARGO_TARGET_DIR`, with relative overrides
resolved from the repository root. The Windows client check explicitly targets
`x86_64-pc-windows-msvc`.

Pass one or more area flags to run only those checks. For example, run
`scripts/check.sh --server --client` for server and client changes. Use
`--toryo` to include Toryo tests explicitly. The lifecycle integration suite
(`cargo test -p toryo-core --test lifecycle`) has known intermittent failures
tracked separately.

To enable the repository's pre-push hook, set `git config core.hooksPath .githooks`.
If you already use a hooks directory, call the corresponding check script from
your existing pre-push hook. `scripts/pre-pr-check.sh` also invokes the OS check
before testing the remaining non-Toryo workspace packages and checking cards.
`scripts/test-desktop.sh` runs the Linux headless desktop suite in batches.

## Self-update builds

Run the checks on the promoted revision on Linux/WSL and Windows before starting
self-update. Update packaging currently compiles release binaries. Running the
default checks there would add debug-profile compilation and test execution on
both builders. To enable the gate, call `bash "$source/scripts/check.sh"` after
source extraction in `build-update-linux.sh`, and call
`& (Join-Path $Source 'scripts\check.ps1')` after native toolchain and target
directory setup in the channel-build path of `build-dogfood-windows.ps1`.
Measure the cold-run cost and verify that the Linux builder sandbox can run the
server test harness before enabling both calls.
