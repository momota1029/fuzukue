# Workspace release verification — 2026-12-08

## Earlier verification and baseline

The earlier workspace report recorded 1,763 passed, 6 failed, and 37 ignored. Five failures passed in focused reruns. The retained summary identifies the i18n test by name. The other five results survive as an aggregate count.

A fresh pre-fix workspace run identified the i18n failure and two Toryo publication failures:

| Test | Fresh pre-fix result | Classification |
| --- | --- | --- |
| `fuzukue-i18n::tests::catalogs_parse_and_match_code_and_each_other` | Failed in the full run and independently on clean `95eecde2e83eab06f284d72352b47638e5511106` with the same 23 unused keys and zero missing keys. | Reproducible baseline catalog failure. |
| `update_channel_publishes_verifies_switches_and_holds_after_revert` | Observed `Busy` where it expected `Ready`. Passed alone and in a serialized updater group. An instrumented parallel run also observed false contention during rollback. | Updater lock lifetime race. |
| `update_channel_self_build_retries_a_signed_revision_at_the_same_sequence` | Reported that the installation was busy. Passed alone and in a serialized updater group. An instrumented parallel run reproduced the error on the second publication. | Same updater lock lifetime race. |

## Lock lifetime

Each fixture passes its own temporary root directly to the updater, independent of `HOME`, `XDG_STATE_HOME`, and `APPDATA`. The lock file is `installation.lock` under the root passed to the operation.

On Linux, the pre-fix seven-test updater group passed in serial. In 8 of 24 plain parallel repeats, the launcher lease test received contention after dropping its shared lease. A syscall trace of the ten-test group, with a 7 ms delay before each `execve`, reproduced both publication failures in five runs. The trace showed the feed descriptor closing and the next exclusive lock on that feed returning `EAGAIN`. In the other fixture, successful apply closed the apps installation lock, then the status probe and revert both received `EAGAIN`. A Git child forked by another test can retain a close-on-exec descriptor until it executes. Closing the original descriptor during that interval leaves its Unix lock active.

The updater and supervisor now use a lease guard that explicitly unlocks at the end of its scope. The regression test keeps a duplicate descriptor open and verifies that each shared or exclusive lease blocks a contender while held and releases the lock when dropped.

In real use, two updaters targeting the same root still contend while one holds the exclusive lease. An active managed process can also block updates with a shared lease. The nonblocking exclusive acquisition continues to report `Busy` in those cases. The fix removes the extra contention after a lease ends, including when the updater is called from a process that spawns concurrently.

## Verification after the fix

All post-fix results below were obtained in `/home/momota1029/fuzukue-isolated-95eecde`, with `CARGO_TARGET_DIR=/home/momota1029/fuzukue-isolated-95eecde/target` and `TMPDIR=/tmp/fz-verify`.

- The Cargo workspace filter `update_channel` passed all 10 tests. The same 10 tests passed in one serialized run and in 24 parallel repeats.
- The instrumented group passed all 13 tests in three runs with the same 7 ms `execve` delay. The group included both publication tests, the lease regression test, and the three neighboring tests used in the pre-fix reproduction.
- The first `cargo test --workspace --no-fail-fast` completed with two failures. All updater tests passed. The i18n catalog check emitted `missing: []` and the same 23 unused keys as the baseline. The Toryo lifecycle test `mcp_configuration_is_pinned_to_job_and_request` received `AlreadyInUse` when opening its management store.
- The lifecycle test then passed a focused Cargo run, 24 direct repeats with the same workspace test binary, and five repeats in a parallel three-test group. Its persistence check drops the last test handle and immediately reopens the store. The dispatcher can still hold a reference during that interval. The adjacent persisted-job test explicitly waits for the dispatcher to release `core.lock`. This points to a test timing issue on the separate management lock.
- The second `cargo test --workspace --no-fail-fast` also passed every updater test and reproduced exactly the same two failures. Both workspace runs exited 101. The lifecycle failure is reproducible under full-workspace conditions and its standalone reruns remain green. The i18n failure is reproducible on the clean baseline.
- Full logs are at `/home/momota1029/fuzukue-release-records/2026-12-08/workspace-release-verification.NLwsJpuB` and `/home/momota1029/fuzukue-release-records/2026-12-08/workspace-release-repeat.BmdkagOY`. Both runs reused the focused build profile with `CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0`, and `CARGO_PROFILE_TEST_DEBUG=0`.

## Dispatcher ownership follow-up

The store belongs to `Inner`. A queued dispatcher wake owns an `Arc<Inner>`, and the dispatch thread drops it after the dispatch pass. `shutdown` stops dispatching and waits for active jobs to commit, but does not join the dispatcher or promise immediate store release. A controlled receiver test held a wake across shutdown and the last public handle's drop: `core.lock` remained unavailable until the dispatcher processed that wake, then became available. The MCP persistence fixture now shuts down and waits for that lock before reopening; the saved-job fixture uses the same wait helper.

The controlled ownership test and focused MCP, saved-job, and shutdown lifecycle tests each passed. A subsequent `cargo test --workspace --no-fail-fast` in the isolated checkout, with the target and temporary directories above and the same focused build profile, passed the lifecycle suite (63 passed, 2 ignored) but exited 101 for two targets. The i18n catalog failure remained the separately established baseline (`missing: []`, 23 unused keys). `fuzukue-server --lib` also failed in the workspace run; its failure details were lost to output truncation. An independent `cargo test -p fuzukue-server --lib` rerun passed 86 tests with 5 ignored, but cannot identify or explain the original server failure. The workspace run is therefore not clean and needs follow-up with a complete captured log.

## Captured workspace follow-up

The full output of the later run with the unidentified server failure was not found. The two retained workspace logs listed above concern the earlier lifecycle failures; neither identifies that server failure. Its cause and test name remain unknown.

A further `cargo test --workspace --no-fail-fast` was run from `/home/momota1029/fuzukue-isolated-95eecde` with `CARGO_TARGET_DIR=/home/momota1029/fuzukue-isolated-95eecde/target` and `TMPDIR=/tmp/fz-verify`, with `FUZUKUE_SERVICE`, `FUZUKUE_SELF_UPDATE_READY`, and `FUZUKUE_SELF_UPDATE_SOURCE` unset. This run used Cargo's default test profile. Across the workspace, 1,785 tests passed, 1 failed, and 37 were ignored. Cargo exited 101 and listed `fuzukue-i18n --lib` as the sole failing target.

- **Previously unidentified server failure:** did not recur. `fuzukue-server --lib` passed 86 tests, with 5 ignored. This does not identify or explain the original failure.
- **Lifecycle and updater:** `mcp_configuration_is_pinned_to_job_and_request` passed; the lifecycle target passed 63 tests, with 2 ignored. Both previously failing updater publication tests passed.
- **Known i18n baseline:** `catalogs_parse_and_match_code_and_each_other` reported the same 23 unused keys and zero missing keys as the clean-baseline run.

The captured stdout, stderr, and exit-status files for this run were lost when the worker-Kede7E scratch directory was cleaned up. The counts and observations above remain recorded here, but the complete output is no longer available. No further regression was identified in this run.

## Audit of retained job lifecycle evidence

The two retained logs are earlier workspace runs, not the lost capture described above. Both contain passing records for each required case:

| Case | Retained passing test | First log line | Repeat log line | Scope |
| --- | --- | ---: | ---: | --- |
| Job failure | `parallel_outputs_and_running_cancellation_are_independent` | 2233 | 2232 | The fixture reports exit 3; the test checks the failed job state and saved output, alongside a separately cancelled job. |
| Forced termination | `job_process::stopping_attempt_kills_its_shell_child_and_disallows_new_processes` | 1118 | 1118 | On Linux the test stops a tracked shell and checks that its child is gone or no longer running, and that new processes are refused. |
| Reconnection | `local_calls::reauthentication_reattaches_and_resumes_after_cursor` | 2213 | 2212 | The test reconnects after a job completes without a subscriber and checks resumption after the saved cursor. |

The line numbers refer respectively to `workspace-release-verification.NLwsJpuB` and `workspace-release-repeat.BmdkagOY` in `/home/momota1029/fuzukue-release-records/2026-12-08/`. These are passing test records, not captured production incidents, and they predate the dispatcher ownership follow-up. No case needed a rerun to recover test evidence. The missing later workspace capture still prevents independent inspection of that run's full output; in particular, it cannot establish the identity or cause of the earlier unidentified server failure. The separately reproduced i18n baseline remains 23 unused keys and zero missing keys.
