# Native Windows reply latency

The baseline used `b4fbdc0`, the Windows mini client and tebunko, native
Toryo over a named pipe, and the signed-in Codex profile with `gpt-6.2-sol`.
The launcher created a separate desk and an empty disposable project on
`127.0.0.1:49951`. A Windows loopback client subscribed before posting
`テストです` twice to the same fresh thread.

Times are milliseconds from sending the message to receiving each event at
the subscriber. “Preparing” follows the workspace observation. “Queued”
includes submission and may be delivered after the job has already started.
The reply becomes available to mini fuzukue at the reply event.

| Event | First turn | Second turn |
| --- | ---: | ---: |
| Message accepted | 4 | 4 |
| User message received | 7 | 6 |
| Project command preparing | 1,155 | 1,436 |
| Project command queued | 2,820 | 3,031 |
| Project command running | 2,825 | 3,037 |
| Project command started | 2,857 | 3,107 |
| Project command succeeded | 7,144 | 9,032 |
| Front desk preparing | 8,136 | 10,640 |
| Front desk queued | 9,507 | 12,634 |
| Front desk running | 9,513 | 12,642 |
| Front desk started | 9,568 | 12,801 |
| Front desk succeeded | 15,231 | 19,120 |
| First reply | 15,236 | 19,124 |
| Turn finished | 15,237 | 19,125 |

## Reply-first build

On the final Windows build, mini fuzukue sent the same message twice in a
fresh thread on `127.0.0.1:49956`. Times are milliseconds from the GUI send
action to the corresponding subscriber event.

| Event | First turn | Second turn |
| --- | ---: | ---: |
| User message received | 6 | 8 |
| Front desk preparing | 11 | 12 |
| Front desk queued | 2,981 | 1,667 |
| Front desk running | 2,990 | 1,676 |
| Front desk started | 3,047 | 1,743 |
| Front desk succeeded | 10,527 | 8,924 |
| First reply | 10,534 | 8,928 |
| Turn finished | 10,534 | 8,928 |

Toryo recorded two jobs in the desk workspace and one desk observation,
shared by both jobs. The native turn events contained no tool calls.

An earlier run encountered `SaveFailed` after a successful Codex turn.
The job's empty working directory remained and Toryo quarantined its slot.
`CopyBackend::discard` now uses the existing Windows cleanup retry. The
Windows regression test held a file open without delete sharing and verified
that cleanup succeeded after the handle was released.

## Resident desk

The same two messages, `テストです`, were sent through native Windows mini
fuzukue with `gpt-6.2-sol`. The loopback subscriber measured from the GUI send
action. These are individual runs, in milliseconds.

| Event | Reply-first turn 1 | Resident turn 1 | Reply-first turn 2 | Resident turn 2 |
| --- | ---: | ---: | ---: | ---: |
| First reply | 10,534 | 4,239 | 8,928 | 1,794 |
| Turn finished | 10,534 | 4,239 | 8,928 | 1,794 |

The two resident turns reused the same app-server process and Codex
conversation. The disposable Toryo store contained zero job directories
after both turns. The first turn included starting Codex. Two earlier
resident runs measured 4,710/1,462 ms and 4,471/1,717 ms and also recorded
zero Toryo jobs.

| Completed conversations | Codex working set (MiB) | Codex private bytes (MiB) |
| --- | ---: | ---: |
| One | 97.0 | 34.0 |
| Three | 105.5 | 42.8 |

The two added conversations ran concurrently in the same process and returned
their respective unique markers.

Tebunko starts a single native Codex app-server on the first desk turn and
shares it across conversations. Each tebunko thread has its own persisted
Codex ID, model provider, model, and reasoning effort. A restarted app-server
resumes each conversation when it is needed. If Codex rejects the resume,
tebunko opens a replacement and supplies recent conversation events.

The front desk and project planner use the tebunko home as their read-only
working directory. The planner uses temporary conversations. The front desk
publishes the acknowledgment before planning. Toryo observes the project and
prepares an isolated work copy when the planner dispatches a project worker.

On native Windows, Codex CLI 0.173.0 acknowledged two conversations with
different working directories in a single process. One used `gpt-6.2-sol` with
`low` effort, and the other used `gpt-6.2-astra` with `medium` effort. Both
confirmed read-only sandboxing, approval policy `never`, and network access
disabled for tools. The signed-in profile had one registered MCP server.
Thread startup verified that the desk had zero available MCP servers. The
executable, signed-in profile, and CLI feature overrides are process-wide.

Tebunko unsubscribes from a desk conversation after five minutes of inactivity,
and from a temporary planner conversation after use. A standalone Windows
probe with `thread_unload_delay_secs = 0` confirmed that unsubscribing reduced
the loaded count from two to zero. The native process took 316 ms to respond to
`initialize` in that probe. [Codex 0.173.0 configuration schema](https://github.com/openai/codex/blob/rust-v0.173.0/codex-rs/core/config.schema.json#L9371)

## Reply-first writable project request

In a separate native Windows session, mini fuzukue asked the worker to add
`probe.txt` with the line `REPLY_FIRST_MCP_PASS` and call Toryo's configured
`run_tests` tool. The disposable repository's test checked the new file from
the worker's current tree.

| Event | Elapsed time (ms) |
| --- | ---: |
| Front desk acknowledgment | 5,247 |
| Project command preparing | 5,258 |
| Project worker preparing | 12,143 |
| Project result linked | 68,674 |
| Final reply and turn finished | 119,440 |

The native agent event recorded `toryo.run_tests`. The independently retrieved
Toryo report contained `Exit(0)` and `TORYO_MCP_TEST_PASSED`. The linked result
and the final front desk reply appeared in mini fuzukue.

## Resident writable project request

The native Windows mini client sent the writable request after the two plain
messages. The acknowledgment arrived before the server began routing the work.

| Event | Reply-first build (ms) | Resident build (ms) |
| --- | ---: | ---: |
| Acknowledgment | 5,247 | 2,011 |
| Project result linked | 68,674 | 88,000 |
| Final reply and turn finished | 119,440 | 95,217 |

Toryo recorded one project job and saved a `run_tests` report with `Exit(0)`
and `TORYO_MCP_TEST_PASSED`. The output snapshot contained the exact 20
requested bytes. Both the registered project and the pinned job input lacked
`probe.txt`, so the passing test exercised the worker's current files.
Mini fuzukue displayed the final reply with the successful test outcome.
After a forced app-server exit, tebunko started a new process and resumed
the same Codex ID. Restarting tebunko resumed that ID again, and Windows
confirmed that the old app-server exited with its parent.

## Windows test fixture and failure reporting

The initial resident work run called `toryo.run_tests` and received
`Exit(1)` with empty test output. The worker had written the requested
20 ASCII bytes without a line ending. A standalone native Windows check
reproduced `findstr /x` exiting 1 for those bytes with no terminator or with
LF, and exiting 0 with CRLF. A PowerShell-based correction returned
`Exit(9009)` because the Windows shared-build environment sets `PATH` to
System32. The final fixture uses `cmd.exe` built-ins to check the exact
20 bytes requested in the prompt. A direct check using the same restricted
PATH passed the exact-content, wrong-content, and missing-file controls.

The Windows preparation change in `bf6d5d5` speeds up pinning and copying.
When the worker calls `run_tests`, Toryo copies the worker's current `work`
tree into a fresh shared-build test directory. The native runner stages
that copy into its AppContainer workspace. See
[`build_mcp.rs`](../../crates/toryo-core/src/build_mcp.rs#L101) and
[`shared_build.rs`](../../crates/toryo-core/src/shared_build.rs#L82).

Tebunko records the configured tool outcome with its progress cursor. When
the worker finishes with a failed or unverified test result, the server emits
a fixed final reply and marks the turn failed. The linked Toryo job remains
available through **Get result**. A native Windows negative control saved
`Exit(1)`, emitted “Toryo's configured run_tests failed (Exit(1))”, and
finished the conversation turn as failed.
