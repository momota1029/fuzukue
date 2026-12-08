# Release A verification — 2026-12-08

Candidate `3a3735fb00b7988293a787b08193ae108a2987a8` on `exe-stage2`, parent `bf9f2c2741c92d7fba1628c26e85d89206e5813c`. Verification ran from a clean detached checkout of tree `ad5f5d15a2db13da3b536acb81b77d34b9b6fd51`. All 2,682 tracked files in the NTFS export matched their Git blobs. Both hosts used private build and temporary directories.

## Commands and results

| Check | Command | Result |
| --- | --- | --- |
| Linux update channel | `cargo test --workspace -- update_channel` | 33 passed |
| Windows native handoff | `& (Join-Path $env:CARGO_TARGET_DIR 'debug\deps\toryo_core-3994652ac564f5c6.exe') handoff_v1_native_ --nocapture` | 3 passed |
| Windows updater protocol | `cargo test --locked -j 6 -p fuzukue-server-protocol --lib updater::tests` | 4 passed |
| Windows normal launcher | `cargo test --locked -j 4 -p toryo-core --bin fuzukue-launcher tests::launcher_uses_the_installed_updater_and_supervisor -- --exact` | 1 passed |
| Windows signed carrier with WSL | `cargo test --locked -j 6 -p toryo-core --lib signed_carrier_executes_v1_with_wsl_participant -- --ignored --nocapture` | 1 passed, covering apply, revert, and recover in 364.41 s |

The initial Windows filter `handoff_windows` selected zero tests. The corrected `handoff_v1_native_` filter selected the three cases reported above. All five runs reported zero failures.

The trial used Windows MSVC binaries, the real `Ubuntu-26.04` WSL participant and worker, disposable installations, a local signed schema-1 carrier, and an ephemeral Ed25519 key per case. The binaries were built from the candidate with these commands.

```text
cargo build --locked --release -j 5 -p toryo-core -p fuzukue-server --bin fuzukue-updater --bin fuzukue-launcher --bin toryo --bin toryo-server --bin fuzukue-server
cargo build --locked -j 5 --manifest-path crates/fuzukue/Cargo.toml --features fuzukue-client --bin fuzukue-client
cargo build --locked -j 8 -p toryo-core --bin toryo --bin toryo-server
```

The Windows client build ran twice with `FUZUKUE_CLIENT_BUILD_ID` set to forty `1`s and forty `2`s as fixture revision labels. The updater executable SHA-256 was `324ff80a4618347f4f55dcfcc0e8b132cddcefd306ce6dd0da2cf4e8ae024555`.

## Packaged receipts

| Operation | v1 receipt transaction ID | Restart nonce | Booted fixture revision | Accepted sequence |
| --- | --- | --- | --- | --- |
| `--apply` | `8d7af0ceb1ca6bb0885065fd43107b31` | `9cbd886b309c342a5df0014712a42d09` | `2222222222222222222222222222222222222222` | 7 |
| `--revert` | `1e72e98162bd839dcc594176f85e078c` | `06ad44350004f67b413cb2a461065d66` | `1111111111111111111111111111111111111111` | 7 |
| `--recover` | `f9ab0d67f0261fa8b141f494e362de0c` | `afbc248b87d4bf153b38ec92133fe993` | `1111111111111111111111111111111111111111` | 7 |

Each valid request received its matching receipt while the departing Windows lease was still held. Each boot trial recorded the expected client connection under its restart nonce, and the Windows and WSL journals matched in the committed phase. Revert and recover restored the prior cohort while retaining sequence 7. Recovery rejected the stale nonce with a nonzero exit and empty stdout, leaving the prepared journal intact before accepting the valid request.

Native updater opt-in remained disabled. The normal launcher still invokes `toryo update start-windows`, which routes to the PowerShell supervisor.

Each case verified removal of its two install roots. Post-run checks found zero remaining trial processes or fixture directories. The detached worktree, Windows NTFS scratch, and Linux scratch were removed and confirmed absent.
