# fuzukue-server on Windows

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

The Windows server runs its desk through a resident native Codex app-server.
It calls the Toryo agent API on Windows or in WSL for project work.
Build `fuzukue-server` from the workspace with the Windows Rust toolchain.
Start it with `fuzukue-server.exe serve` or point it at an isolated directory with
`fuzukue-server.exe serve --home DIRECTORY`. The positional JSON fixture invocation
documented in [the protocol contract](fuzukue-server-protocol.md) is still available.

The server listens on IPv4 loopback. An explicit `--home` takes precedence.
Otherwise the server uses `~/.fuzukue-server` on Unix or
`%USERPROFILE%\.fuzukue-server` on Windows. If that path is absent and
`.tebunko` exists as a directory under the same user home, the server opens the
existing directory in place. The conversation database is
`conversations.sqlite3`. Reuse the same home to recover threads, subscriptions,
pending conversation questions, and in-flight jobs after restart. The desk
also keeps the conversation ID, agent runtime, model provider, model, and
reasoning effort in the database for each thread. New conversations use the
current configuration.

## Stored records

- SQLite recognizes application ID `0x5445424b` (`TEBK`) and existing
  conversation schemas and event tags. The config loader still accepts
  `toryo.desk_workspace` and `toryo.desk_snapshot` in older homes.
- Delegated jobs keep a stable submission ID and replay saved Toryo progress after
  reconnecting. The upgrade retains older transcripts and result links and marks
  in-flight turns from the former handoff format failed.

Set `FUZUKUE_SERVER_CODEX` to override the Codex executable.

## Native Windows route

Set `toryo.management_directory` to the directory passed to the native
`toryo-server.exe`. Omit the four WSL fields (`distro`, `user`, `bridge`,
and `socket`). fuzukue-server reads the published endpoint on each connection and
checks the local pipe owner using the same client code as `toryo.exe`.
Both routes require an owner key. Set `owner_key_file` to a file path, or to
`'-'` to supply one line on standard input when starting fuzukue-server. Relative
paths resolve from the configured fuzukue-server home.

### Try fuzukue-client

Put `toryo-server.exe`, `toryo.exe`, `fuzukue-server.exe`, and `fuzukue-client.exe`
in one directory. The client binary and its Cargo feature are both named
`fuzukue-client` in `crates/fuzukue/Cargo.toml`. From Windows PowerShell, run
the launcher with the path to that directory.

```powershell
.\scripts\start-fuzukue-client-windows.ps1 -Bin C:\path\to\bin
```

Each launch creates a Git project, conversation home, and Toryo management
directory under `%LOCALAPPDATA%\Fuzukue-Stage3\runs`. The launcher accepts the
native runner's weak-isolation policy for the disposable project and
removes the temporary owner key before starting fuzukue-server. It uses the Windows
user's signed-in Codex session. Use `-DisposableProject` to work on an existing
disposable Git clone. Use `-Port` or `-Model` to override the defaults
(`127.0.0.1:49943`, `gpt-6.2-sol`).

Set the disposable project's test command with `-TestArgv` and optionally
`-TestTimeoutMs`. This launcher command uses a checked-in `verify.cmd`.

```powershell
.\scripts\start-fuzukue-client-windows.ps1 -Bin C:\path\to\bin -DisposableProject C:\path\to\disposable-clone `
    -TestArgv @('cmd.exe', '/d', '/c', 'verify.cmd') -TestTimeoutMs 120000
```

The equivalent configuration is `argv = ["cmd.exe", "/d", "/c", "verify.cmd"]`
under `[toryo.test]`. Toryo runs configured shared tests in a disposable copy
of the tree. The Windows default is the elevated Codex sandbox with the
`:workspace` permission profile. It permits external TCP and host loopback
access. Toryo reports the selected runner and these permissions in workspace
execution capabilities and in each shared-test result. The native probes
observed both connections in elevated and unelevated modes.
[Windows sandbox experiment](../experiments/toryo-windows-relay-2026-12-05.md#network-boundary)

Choose another runner with the launcher's `-WindowsTestRunner unelevated`
or `-WindowsTestRunner appcontainer`, or start `toryo-server` with
`--windows-test-runner elevated|unelevated|appcontainer`. AppContainer uses
the existing workspace and job network policy, a System32 PATH and a temporary
home. Ordinary Windows command jobs use AppContainer.

For Codex, make `codex.exe` available on the Toryo server's PATH and complete
Windows sandbox setup for the selected mode in Codex. An absent executable,
an absent elevated setup marker, or a sandbox launch failure fails the
configured test and reports diagnostics. Toryo checks the marker's presence
and leaves setup to Codex. Stock Codex may attempt repair when an existing
setup is damaged, which can prompt for UAC. Complete setup in Codex or select
AppContainer when elevated setup is unavailable.
Use an absolute executable path for Cargo, such as the path from
`rustup which cargo`. Bare names resolve from the server's PATH and an explicit
relative path resolves within the copied tree. For a dependency-free Cargo
smoke test, configure `argv` with the absolute executable, `"test"`, and
`"--offline"`.

Enter a thread title, press Enter, type a message, and click **Send**. **Get
result** opens the project job's saved result. Edits are saved in Toryo's output
snapshot. Closing the fuzukue-client stops the session's fuzukue-server and Toryo
processes.

## WSL route

Build `toryo-server` from the same checkout in WSL. Start Toryo as the selected WSL user.

```sh
toryo-server /path/to/management fuzukue-server --agent-owner --owner-key-file /path/to/owner-key
```

Register and open a WSL workspace under that actor for the project worker.
Use model IDs supported by each host's Codex installation. fuzukue-server starts
the candidate's `--bridge` child with
`wsl.exe --distribution DISTRO --user USER --exec` and authenticates to the
Toryo instance using its existing owner API.

Save `config.toml` in the fuzukue-server home. The bridge receives requests on stdin and
writes responses on stdout. Use the socket printed by the WSL Toryo instance or
a stable WSL path that resolves to that socket. The owner key file is read on
each connection, so a new key at the same file path can be picked up without
restarting fuzukue-server.

```toml
port = 7878
max_active_jobs_per_thread = 4

[models]
front = "FRONT_MODEL_ID"

# chat_title = "gpt-6-luna"

[toryo]
host = "wsl-local"
distro = "Ubuntu-26.04"
user = "WSL_USER"
bridge = "/home/WSL_USER/bin/toryo-server"
socket = "/home/WSL_USER/run/toryo.sock"
owner_key_file = '\\wsl.localhost\Ubuntu-26.04\home\WSL_USER\run\owner-key'
project_workspace = "PROJECT_WORKSPACE_ID"
project_model = "PROJECT_MODEL_ID"
project_skills = 'C:\path\to\project\skills'
writable = false

[[recurring]]
name = "Check project"
text = "Summarize the current state of the project."
interval_seconds = 3600
```

Set `models.chat_title` in the server's `config.toml` to choose the independent
chat title model. The server uses the configured desk adapter with `gpt-6-luna`
for Codex or `haiku` for Claude Code by default. After the first completed chat
exchange, the server makes one background attempt using the two messages.
Existing chat titles and manually assigned titles are preserved.

Use a distinct `toryo.host` value for each Toryo management store. Pending
jobs keep the host and the exact request they were prepared with. The optional
`project_skills` directory must be readable from Windows. The project worker
uses a Toryo snapshot. With `writable = true`, Toryo can save changes from its
working copy as an output snapshot.

Each `[[recurring]]` entry gets a persistent thread named after the entry.
Its first occurrence is due on startup. Each subsequent occurrence is due one
interval after the previous admission. An active turn delays the next
occurrence. After downtime, fuzukue-server admits one overdue occurrence and resumes
the cadence from there.

## Roles and skills

- Put shared desk instructions in `AGENTS.md` and front-desk instructions in
  `front/AGENTS.md` inside the fuzukue-server home. Codex and Claude Code use the
  same delegation tools. The desk chooses the workspace and skills when needed.
  Job notifications get their own desk reply, and native worker questions and
  approvals appear in the transcript. Set `models.front_effort` to select the
  reasoning effort for new desk conversations.
  [Asynchronous delegation](../stack-async-delegation.md)
- Put user skills in `skills/NAME/SKILL.md` and their supporting files alongside
  it. The configured project directory takes precedence for matching names.
  Include `target_os: linux` in the skill front matter for WSL scripts. fuzukue-server
  includes the selected folder contents, relative paths, and OS labels in the
  worker's pinned Toryo request. Binary files are encoded as base64. This
  candidate carries snapshots as developer-instruction data. Installing them
  into Codex's native skill directory is follow-up work.
- Toryo owns the project's execution policy. With `writable = true` and a
  `[toryo.test]` table, fuzukue-server submits project work using Toryo's `develop`
  operation. The project worker can call `run_tests` on its current edits
  during the request. The table contains `argv` (an array of strings) and
  `timeout` (milliseconds) as shown here.

  ```toml
  [toryo.test]
  argv = ["cargo", "test", "--locked"]
  timeout = 120000
  ```

## Read after restart

Use `list_threads` to discover a scheduled thread and `subscribe` to follow
its progress. Use `get_thread` to retrieve the same ID, full event history,
and the front desk result in `reply_delta`. The `result_linked` event gives the
Toryo host, job ID, and result ID. The candidate fetches its native result by job
ID. `get_result` takes `thread_id` and `result_id` and returns `type: result`
with the native result in `result`, fetched through the configured bridge:

```json
{"op":"get_result","thread_id":"thread-1","result_id":"agent-1"}
```

Only results linked to that thread and the current Toryo host can be fetched.
An unknown link returns `not_found`; an unavailable Toryo returns
`toryo_unavailable`. A new subscription can resume after the last applied cursor.

On Linux, run
`python3 crates/fuzukue-server/tests/resident_desk.py /path/to/fuzukue-server` with a
disposable `TMPDIR`. The fixture exercises simultaneous desk turns,
cancellation, app-server death, conversation resumption, replay of recent
events when resumption is rejected, and process cleanup after fuzukue-server exits.
The [native Windows latency measurements](tebunko-windows-reply-latency.md)
cover mini fuzukue and a writable Toryo job.

## Scope of the first route

The acceptance run used native Windows tebunko, Toryo `65b3b77` in WSL
Ubuntu 26.04, and Codex 0.173.0 with a local Responses fixture. It exercised
read-only project work. Live model service use, writable output application,
and recovery with a restarted Toryo process are separate checks. Workspace
selection across multiple projects, project records, and history retention
remain follow-up work.
