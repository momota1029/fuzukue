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
