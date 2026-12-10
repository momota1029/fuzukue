# Development checks

Run the check script for your operating system from the repository root.

| Environment | Command |
| --- | --- |
| Linux or WSL | `scripts/check.sh` |
| Windows x64 with MSVC and the Windows SDK | `.\scripts\check.ps1` |
| macOS (unverified) | `scripts/check-macos.sh` |

The default runs server tests, i18n tests, and a client type-check in that order.
Cargo runs offline with the lockfile, so use a populated Cargo cache. The scripts
stop at the first failure. They use the worker target injected by Toryo or,
from a local checkout, discover the workspace cache in the standard dogfood
state directories. Set `TORYO_MANAGEMENT_DIR` to the Toryo state directory for
a custom installation. Standalone checkouts fall back to the main checkout’s
`target/worker-shared`. Both scripts accept `FUZUKUE_WORKER_TARGET_DIR` or
`CARGO_TARGET_DIR`, with relative paths resolved from the repository root. The Windows client check explicitly targets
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

## Toryo Cargo caches

Toryo keeps one writable target directory per registered workspace on each
host. Writable agent jobs and configured builds use the same host target.
Bubblewrap exposes it as `/build/target`. Cargo still fingerprints profile,
features, toolchain and build-script inputs independently. Registry and Git
dependencies with matching inputs can be reused across job copies. Local
workspace crates can rebuild when their source paths or inputs change.

Toryo caps worker targets at 30 GiB and the dedicated release target at 20 GiB.
Set `TORYO_WORKER_CACHE_GIB` or `TORYO_RELEASE_CACHE_GIB` in the Toryo
server environment to override the limit in whole GiB. Maintenance runs at
the boundaries of cache use. With the cache idle, it deletes incremental
directories, then prunes fingerprints and their matching artifacts using
modification timestamps and the most recently built toolchain as a reference.
If the remainder still exceeds the cap, it clears the target contents.
Cargo’s lock files stay in place.

Use `toryo cache worker-path <management-dir> <workspace>` to print the
worker target and `toryo cache clear <target-dir>` to clear a selected cache.
For standalone builds, `toryo cache maintain worker <target-dir>` applies
the worker limit.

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


Signed channel builds use the owner-only `ReleaseBuild` placement and
require a pinned Git commit. The Windows and WSL builders use their existing
`release-work/cargo-target` directories. Toryo holds the release cache lease
through packaging and grants that target as a writable sandbox root only for
release jobs. Claude Code's native permission mode does not provide a Toryo
filesystem sandbox. A Claude shell running with the same host account can
access directories that account can write.
On WSL the release sandbox reads the host’s Cargo registry and Git caches
read-only. Populate them with the release dependencies before building offline.
