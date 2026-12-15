# W28 synthetic fixtures

This is a historical replay of retired readers, including the classic desktop and Android clients. The runner exports the pre-retirement tree at `545fd01b6` and overlays these fixtures. All inputs are synthetic. The work reader is based on `48a6f4f`. The runner stages the historical split reader from `3e165c3` with test-only overlays for D13.

```sh
run_dir="$(mktemp -d "${TMPDIR:-/tmp}/w28-parent.XXXXXXXX")/run"
tests/fixtures/w28/run.py prepare "$run_dir"
tests/fixtures/w28/run.py work "$run_dir"
tests/fixtures/w28/run.py desktop "$run_dir"
ANDROID_HOME=/path/to/android-sdk tests/fixtures/w28/run.py android "$run_dir"
tests/fixtures/w28/run.py split "$run_dir"
```

Use a fresh directory outside a Git checkout. The runner needs Git and Python 3.12 or later. The work and split suites need Rust and the repository's normal build dependencies. The desktop suite uses the Linux headless build dependencies documented in [docs/headless.md](../../../docs/headless.md). On systems that only supply versioned XCB and xkbcommon libraries, use the linker aliases from `scripts/shot.sh` via `LIBRARY_PATH`. If the desktop run directory contains `%`, set `W28_DESKTOP_TMPDIR` to a real directory whose resolved path contains no `%`. For example, create one with `mktemp -d /tmp/fuzukue-w28-desktop.XXXXXXXX`. Clang uses this path when linking. The Android suite uses the installed SDK and cached Gradle dependencies. Each Cargo invocation checks available memory with `free -g` and uses two build jobs.

`prepare` copies the baseline sources and current fixture changes. It writes byte lengths and SHA-256 hashes to `evidence/inputs.json` and checks separate input, baseline, working, and restore copies. Current reader tests stage their own temporary roots from those same source inputs and run without launching an agent or reaching a remote service. D04 files are installed with mode `0600`. D05 includes a legacy map and patch copied into `D05/` from the original Tojihimo fixture. D06 and D10 derive path-bound workspace IDs after staging. D08 generates its append log against the actual base inode. D09 generates a local Git OID. D13 creates SQLite, witness, blob, enrollment, and cursor state through the historical writers.

| Case | Reader, interruption, and restore coverage |
| --- | --- |
| D01 | Desktop TOML readers for two devices, plus server import A twice, restart, import B, and restart. The isolated tests do not exercise a real desktop session. |
| D02 | Server draft store round-trip with a live owner and missing owner. Both drafts retain their routes and are visible in the owning workspace's recovery feed. |
| D03 | Six legacy/current mode encodings, disk write/reopen, a settings protocol round-trip, and restore from the original settings. |
| D04 | Legacy-only migration, shared-file precedence, and legacy snapshot read. Shared precedence leaves the conflict silent at this revision. |
| D05 | Real map/patch composition and matching card IDs after relocation. A child exits with status 85 after a durable map publication. Retry and re-read an independent input copy. Different map bytes produce an explicit conflict. |
| D06 | Legacy and current paths, link and memo provenance, tar verification, retry, and inverse layout migration. A child exits with status 86 after the first durable move. |
| D07 | Both JSONL names, Markdown, generated segment, digest-backed tool output, page boundary, damaged checkpoint restored from its previous file, and negative variants for a missing sidecar and malformed journal. A malformed line is detected by fixture preflight. The live reader skips malformed journal lines. |
| D08 | Real append writer, disabled-feature reopen, fold, corrupt frame, and restore of the copied binary log and its matching Markdown. A child exits with status 87 after the folded Markdown is synced and before log cleanup. |
| D09 | Watch JSON migration, local cursor, an already-delivered ID, one pending ID, and a fresh snapshot replay. The existing kill hook interrupts the live delivery after committing its note and before acknowledging delivery. |
| D10 | Legacy-only and current-only configurations, both together, legacy trial precedence, and workspace registration reopened from a snapshot. The WSL test checks portable argv generation. Windows process launch needs a Windows run. |
| D11 | Deck discovery and selection path resolution for plan, cards, harness, current, and mixed manifests. Local link destinations are synthetic. |
| D12 | Android framework preferences through Robolectric, including two isolated draft keys, writer round-trip and a second snapshot read. Device upgrade and matching signed APK restore need device execution. |
| D13 | Historical public history and bulk readers, owner and second-user checks, attached SQLite record, saved view, backup/restore, and current and stale pagination. The public history projection omits attachment discovery. The restored generation preserves the blob but drops old download handles. The stream checkpoint can be read from history. Public stream replay is absent. |

Each run writes its exit summary and command output under `evidence/`. The native tests also retain generated D07 and D08 input snapshots and D13 backup bundles under `evidence/generated/`, with a digest inventory alongside each suite log. A parser check, a copy comparison, and a product reader test provide different evidence. See the [storage trace](../../../docs/split/w28-storage-trace.md) for the reader and writer behind each format. These tests cover synthetic inputs and do not establish rollout acceptance.
