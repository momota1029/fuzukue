# Native Windows Codex sandbox relay investigation

2026-12-05. The experiment used the installed native Codex CLI 0.173.0, Windows PowerShell, and disposable projects under `LOCALAPPDATA`. The installed sandbox users were already available. The probes neither inspected Codex configuration and credentials nor changed Windows firewall or account settings. No model calls were made.

## Network boundary

An earlier elevated probe connected to `1.1.1.1:443` twice, including with `-c sandbox_workspace_write.network_access=false`. Its loopback target had no listener, so it did not establish a loopback policy.

The follow-up started a TCP listener on an ephemeral port bound to `127.0.0.1` in the ordinary Windows host process. The command inside `codex -c windows.sandbox=elevated sandbox -P :workspace` ran as the existing `CodexSandboxOffline` principal. It completed TCP handshakes to both the host listener and `1.1.1.1:443` in two runs. The unelevated command, which reported the ordinary user's identity, completed both handshakes as well. Neither probe sent application data.

Toryo's AppContainer shared-test runner withholds loopback access and grants external network access only when the workspace and the job permit it. The Codex shared-test runner exposes both external and loopback access. These probes do not establish the cause or the coverage of the host's network rules. [Codex Windows sandbox documentation](https://learn.chatgpt.com/docs/windows/windows-sandbox#configure-a-legacy-fallback)

## Relay prototype

The host launched one PowerShell relay through the elevated sandbox. It sent newline-delimited JSON on inherited stdin. The relay started absolute executables in the requested working directory, closed each child's stdin, collected stdout and stderr, and returned them with the native exit code. The host waited for one response at a time. It used an installed absolute toolchain `cargo.exe` and `rustc.exe`, with disposable Cargo and temporary directories. The example used two fresh, dependency-free Rust projects.

| Measurement | First elevated relay | Second elevated relay |
| --- | ---: | ---: |
| Launch to ready | 2,496 ms | 2,752 ms |
| Five `cmd.exe /d /c exit /b 0` round trips | 71, 41, 37, 55, 37 ms | 87, 36, 36, 37, 36 ms |
| Cold `cargo check --offline` round trip | 330 ms | 355 ms |
| `cargo test --offline`, passing assertion | 0 | 0 |
| `cargo test --offline`, deliberate assertion failure | 101 | 101 |

The unelevated relay startup took 738 ms. Its five trivial round trips took 64, 45, 52, 64 and 47 ms. The latency measurements include encoding and transport. The earlier in-process stopwatch measured five elevated child launches at 67, 51, 52, 37 and 38 ms. The separate [resident app-server experiment](toryo-windows-codex-sandbox-latency-2026-12-05.md) measured roughly two seconds for each elevated launch.

The relay started in a common writable root containing tree A. The host created tree B under that root after launch. Cargo compiled and tested both. A command in B read a marker left by A, and a command in A wrote into B. A child-only environment variable set by one invocation was absent in the next. Children also shared the initial Cargo and temp roots. A long-lived relay using one writable root would expose sibling and previous trees to later tests.

Fresh one-shot elevated CLI invocations in a separate fixture returned `0` for successful `cargo check --offline` and `cargo test --offline`, and `101` for a deliberate compiler error and a deliberate test assertion failure. The four invocations took 2,533, 3,071, 2,517 and 2,731 ms respectively, with compile diagnostics on stderr and test output on stdout. Those runs exercised the Codex CLI directly.

## Cancellation and process death

A separate one-shot probe started the elevated Codex CLI in a host Job before resuming it. With the command running, Windows reported the CLI, the command, and its child as members of the same outer Job. On manual cancellation at 2,741 ms and expiry of a 4-second timeout at 4,066 ms, the host confirmed zero active processes in the Job and that all three PIDs were gone. This exercised the native launch and termination mechanism outside Toryo.

The relay test command launched a PowerShell child that would otherwise sleep for 28 seconds. The host observed the parent and child by PID. A first implementation used `taskkill /T /F` from inside the sandbox. It returned access denied and both PIDs were still alive at the end of the cancellation wait. When that relay was killed, the command and its child also survived the observation window, and Codex had not exited. Killing the disposable Codex CLI caused the tested relay and process tree to exit.

The second prototype put the asynchronous command in its own nested kill-on-close Job. It created the process suspended, assigned it to the Job, and then resumed it. Cancel terminated the Job and checked that its active process count was zero. The host confirmed that both PIDs had stopped, and the relay then returned exit code 17 for the next command. The parent and child also stopped when the relay died and when Codex died. These are observations after the command had started. The prototype did not make job assignment atomic with process creation, and it did not apply the nested Job to the synchronous timing samples.

## Toryo acceptance

The native Windows `run_tests` handler ran the same passing and failing Cargo cases using the default elevated runner. The reports preserved exit codes `0` and `101`, separate stdout and stderr, and the active mode and network permissions. The fixture checked that Cargo's `target` directory was absent from the source tree. In the same handler, a PowerShell command connected to a live disposable loopback listener and reported the parent and child PIDs. Both PIDs were gone after the cancellation test and the timeout test. The acceptance fixture uses the installed sandbox and no model calls. It also failed with operator guidance when run with Codex absent from its process PATH or with a disposable Codex home that had no setup marker. A native `toryo-server` and `toryo` client reported the elevated default, the explicit unelevated selection, and the explicit AppContainer selection.

Reproduce the handler check from Windows PowerShell with an existing elevated
sandbox setup and a host that allows the loopback probe.

```powershell
$env:TORYO_TEST_CARGO = rustup which cargo
cargo test --offline -p toryo-core --lib native_codex_runs_configured_cargo_checks_and_tests -- --ignored --nocapture
```

## Recommendation

Keep per-invocation isolation for now. The relay amortized elevated startup, but one writable root across successive test trees allowed cross-tree reads and writes. Correct cancellation required a Job per asynchronous command. A relay confined to one disposable tree could be explored if repeated checks in that tree justify the extra process lifecycle and protocol. The experiment did not run the whole Toryo server inside a sandbox.
