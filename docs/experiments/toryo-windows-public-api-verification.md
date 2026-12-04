# Toryo Windows public API verification

The 2026-12-04 native runs used Windows build 26300, x86-64 MSVC Rust 1.98.1, offline locked Cargo and synthetic fixtures. The WSL interop launcher had a high-integrity token with Administrators enabled. Explorer used a medium-integrity token with Administrators deny-only from the same signed-in account.

| Transcript label | Source commit | Observation |
| --- | --- | --- |
| `base-high.log`, `base-explorer.log` | `0e17e298d7a67f4db4bbfb71503aeaf14000dc4a` | 28 passed in each launcher context. |
| `optin-high.log` | `84895e38a442686ef7944d9f53cfc00653fbc6e4` | Build stopped at the Windows SDK attribute constant type. |
| `fixed-high.log`, `fixed-explorer.log`, `local-tcp-high.log` | `2b1a18d541380f35b51824c5a46cf3927c806250` | Build stopped at a fixture process-token import. |
| `retest-high.log`, `retest-explorer.log` | `9e4131a981dfe057728bffea38d3e223e0aa4ae3` | 28 passed in each context, including profile cleanup. |
| `public-tcp-high.log`, `public-tcp-explorer.log` | `9e4131a981dfe057728bffea38d3e223e0aa4ae3` | One exact public API test passed per context. The default denied the public TCP connection and the approved `internetClient` connection succeeded. No application data was sent. |
| `local-tcp-retest.log`, `local-tcp-reuse.log` | `9e4131a981dfe057728bffea38d3e223e0aa4ae3` | The first listener expired before the second host control. The repeat got both host controls and denial from both AppContainer policies to the private WSL listener. |

The archive headers and transcript ledger are recorded in report commit `588fdb9a3bf7c8750b18ee76f87688ace5a8e151`. That commit records tests at the revisions in the table. The candidate requires its own native run.

The baseline files `src/windows.rs`, `src/windows/launch.rs`, `tests/common/windows_native.rs`, and `tests/platform.rs` under `crates/toryo-core` are byte-identical at `c0b637559653c06419016fc559262cd3185112ab` and `0e17e298d7a67f4db4bbfb71503aeaf14000dc4a`. The candidate carries the Windows correction through `8c1a3789f2cd6cf76fe7c6eddd8987b0f51c0487`. The intentional changes are the capability wiring and exact token capability verification, the opt-in check in the public API fixture, the shared policy and launch context, and the addition of macOS tests to the platform test file.

## Boundaries observed

- The AppContainer denied access to a synthetic Credential Manager entry. The child decrypted a readable same-user DPAPI fixture, and Toryo retained its bytes in the saved output and logs. Credential protection outside the workspace is limited. The read-only fixture checked denial of reads and writes to the source repository, its metadata and a sibling repository.
- The launch gate checked the suspended child’s AppContainer identity and Job Object membership. The cancellation gate verified that a direct descendant had stopped before result publication and slot reuse. The restart gate replayed a sealed cancellation. A supervisor crash before cleanup, Job-external broker launches, and general descendant termination beyond the enforced boundary remain unverified.
- The default grants zero network capabilities. `internetClient` grants outbound public TCP subject to host firewall and AppContainer policy. Direct host IPv4 loopback was denied in both settings. The shipped profile excludes the private-network capability for WSL and LAN access. The measured private WSL connection was denied even with `internetClient`.
- A separate loopback experiment on a disposable copy based on `9e4131a` used an adapted fixture to check its own IPv4 and IPv6 listeners. Both same-process and child-process clients connected with networking off and with `internetClient`. With an IPv4-only listener, an IPv6 attempt failed and an explicit IPv4 attempt succeeded. The temporary addition of `privateNetworkClientServer` reached one private WSL listener and was excluded from the candidate. UDP, named pipes and general LAN behavior remain unverified.
- The Windows standard-user interactive desktop remains unverified. An older secondary-logon report has no surviving native logs or confirmed executable revision. Its related source commit `c0b6375` identifies the code under discussion.
