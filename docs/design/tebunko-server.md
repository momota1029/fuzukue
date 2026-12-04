# Windows tebunko server

The Windows server calls the Toryo Codex agent API on Windows or in WSL.
Build `tebunko` from the workspace with the Windows Rust toolchain.
Start it with `tebunko.exe serve` or point it at an isolated directory with
`tebunko.exe serve --home DIRECTORY`. The positional JSON fixture invocation
documented in [the protocol contract](tebunko-protocol.md) is still available.

The server listens on IPv4 loopback. It creates `conversations.sqlite3` in the
configured home, which defaults to `%USERPROFILE%\.tebunko`. It opens only a
fresh database or one it recognizes as its own. Thread IDs are assigned by
tebunko. Reuse the same home to recover threads, subscriptions, pending
conversation questions, and in-flight jobs after restarting tebunko.

## Native Windows route

Set `toryo.management_directory` to the directory passed to the native
`toryo-server.exe`. Omit the four WSL fields (`distro`, `user`, `bridge`,
and `socket`). Tebunko reads the published endpoint on each connection and
checks the local pipe owner using the same client code as `toryo.exe`.
Both routes require an owner key. Set `owner_key_file` to a file path, or to
`'-'` to supply one line on standard input when starting tebunko. Relative
paths resolve from the configured tebunko home.

### Try the mini client

Put `toryo-server.exe`, `toryo.exe`, `tebunko.exe`, and `mini-fuzukue.exe`
in one directory. The mini client is the `mini-fuzukue` binary and feature
in `crates/fuzukue/Cargo.toml`. From Windows PowerShell, run the launcher
with the path to that directory.

```powershell
.\scripts\start-mini-windows.ps1 -Bin C:\path\to\bin
```

Each launch creates a new desk, Git project, conversation home, and Toryo
management directory under `%LOCALAPPDATA%\Fuzukue-Stage3\runs`. The launcher
accepts the native runner's weak-isolation policy for those workspaces and
removes the temporary owner key before starting tebunko. It uses the Windows
user's signed-in Codex session. Use `-DisposableProject` to work on an existing
disposable Git clone. Use `-Port` or `-Model` to override the defaults
(`127.0.0.1:49943`, `gpt-6.2-sol`).

Set the disposable project's test command with `-TestArgv` and optionally
`-TestTimeoutMs`. For a Rust project, use the following PowerShell command.

```powershell
.\scripts\start-mini-windows.ps1 -Bin C:\path\to\bin -DisposableProject C:\path\to\disposable-clone `
    -TestArgv @('cargo', 'test', '--locked') -TestTimeoutMs 120000
```

Enter a thread title, press Enter, type a message, and click **Send**. **Get
result** opens the project job's saved result. Edits are saved in Toryo's output
snapshot. Close the client to stop tebunko, then press Ctrl+C in the separate
Toryo console to stop Toryo.

## WSL route

Use the `toryo-server` binary from candidate `65b3b77` on
`integration/secretaire-toryo` in WSL. Start Toryo as the selected WSL user.

```sh
toryo-server /path/to/management tebunko --agent-owner --owner-key-file /path/to/owner-key
```

The candidate's owner client supports registering and opening two WSL
workspaces under that actor. Use a desk workspace for the two tebunko roles
and a project workspace for the project worker. Use explicit model IDs present
in the WSL Codex catalog. Tebunko starts the candidate's `--bridge` child with
`wsl.exe --distribution DISTRO --user USER --exec` and authenticates to the
Toryo instance using its existing owner API.

Save `config.toml` in the tebunko home. The bridge receives requests on stdin and
writes responses on stdout. Use the socket printed by the WSL Toryo instance or
a stable WSL path that resolves to that socket. The owner key file is read on
each connection, so a new key at the same file path can be picked up without
restarting tebunko.

```toml
port = 7878

[models]
front = "FRONT_MODEL_ID"
command = "COMMAND_MODEL_ID"

[toryo]
host = "wsl-local"
distro = "Ubuntu-26.04"
user = "WSL_USER"
bridge = "/home/WSL_USER/bin/toryo-server"
socket = "/home/WSL_USER/run/toryo.sock"
owner_key_file = '\\wsl.localhost\Ubuntu-26.04\home\WSL_USER\run\owner-key'
desk_workspace = "DESK_WORKSPACE_ID"
project_workspace = "PROJECT_WORKSPACE_ID"
project_model = "PROJECT_MODEL_ID"
project_skills = 'C:\path\to\project\skills'
writable = false

[[recurring]]
name = "Check project"
text = "Summarize the current state of the project."
interval_seconds = 3600
```

Use a distinct `toryo.host` value for each Toryo management store. Pending
jobs keep the host and the exact request they were prepared with. The optional
`project_skills` directory must be readable from Windows. The project worker
uses a Toryo snapshot. With `writable = true`, Toryo can save changes from its
working copy as an output snapshot.

Each `[[recurring]]` entry gets a persistent thread named after the entry.
Its first occurrence is due on startup. Each subsequent occurrence is due one
interval after the previous admission. An active turn delays the next
occurrence. After downtime, tebunko admits one overdue occurrence and resumes
the cadence from there.

## Roles and skills

- Put shared desk instructions in `AGENTS.md` and role instructions in
  `front/AGENTS.md` and `command/AGENTS.md` inside the tebunko home. The front
  desk answers ordinary messages using the conversation. When it decides a
  request needs project work, it sends a short acknowledgment before the
  project command role starts. That role chooses one unit of work and its
  skills, then reviews the worker's report before handing it back to the front
  desk. A conversation question pauses the turn until an answer arrives.
- Put user skills in `skills/NAME/SKILL.md` and their supporting files alongside
  it. The configured project directory takes precedence for matching names.
  Include `target_os: linux` in the skill front matter for WSL scripts. Tebunko
  includes the selected folder contents, relative paths, and OS labels in the
  worker's pinned Toryo request. Binary files are encoded as base64. This
  candidate carries snapshots as developer-instruction data. Installing them
  into Codex's native skill directory is follow-up work.
- Toryo owns the project's execution policy. With `writable = true` and a
  `[toryo.test]` table, tebunko submits project work using Toryo's `develop`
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

The restart exercise lives in
[`restart_client.py`](../../crates/tebunko/tests/restart_client.py). Give it a
fresh isolated home, the Windows executable, and the configured loopback port.
For the bundled [Codex app-server fixture](../../crates/tebunko/tests/codex_fixture.py),
start Toryo with the fixture executable named `codex` at the front of its
`PATH`. Set all three model IDs to `fixture`, use a recurring job named
`Recurring check` every 16 seconds, and supply the role and skill markers that
the fixture asserts. The client restarts tebunko during progress and after
completion, compares replay with history, waits for a second result on the same
thread, recovers a pending question across another restart, and checks that
Toryo confirms cancellation of an active job.

## Scope of the first route

The acceptance run used native Windows tebunko, Toryo `65b3b77` in WSL
Ubuntu 26.04, and Codex 0.173.0 with a local Responses fixture. It exercised
read-only project work. Live model service use, writable output application,
and recovery with a restarted Toryo process are separate checks. Workspace
selection across multiple projects, project records, and history retention
remain follow-up work.
