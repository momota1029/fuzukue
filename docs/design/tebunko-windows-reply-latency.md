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

## What remains on the reply path

The Windows launcher observes the read-only desk workspace once and seeds
tebunko's cache. Toryo still verifies and pins that desk input at job submission.
Tebunko replaces a stale or expired observation when Toryo rejects it. A
project workspace observation occurs only after the desk's acknowledgment and
the project command's decision to start a worker.

Toryo checks the native Codex model catalog at submission and starts an app
server for the isolated job. Its conversation recovery applies to interrupted
jobs. A successful desk job ends with its turn, so tebunko supplies the recent
conversation events to each new desk job.

## Writable project request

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
