# fuzukue-server protocol and first fixture

2026-12-04. The user decided that fuzukue-server owns thread IDs and runs on Windows,
fuzukue-client is its first GUI, the first execution route is Codex in WSL, and a
real interactive console comes later. Toryo remains a separate service. This
slice starts independently of pilot fixes. The protocol and fixture are a
starting contract, not a Toryo integration or a finished production server.

The Windows server uses the same wire contract. See [fuzukue-server on Windows](fuzukue-server.md)
for configuration and restart verification.

## Wire contract

`fuzukue-server-protocol` defines UTF-8 JSON objects, one per line. Connect to the
fixture at TCP 127.0.0.1:7878. Requests and responses use `op` and `type`
tags respectively; types in the shared crate are authoritative. A connection
may issue sequential requests. `subscribe` dedicates its connection to event
delivery; use another for commands. `get_thread` returns the full event
history and pending prompt, and `list_threads` returns summaries. Server IDs
are opaque to clients.

The shared crate also defines [source references](../source-reference.md)
for selections in saved editions. This independent format adds no request,
capability or access grant.

`post_message` requires a nonempty client-generated request ID unique within
the thread. Repeating the same ID and text returns the original acceptance
cursor, including after restart; reuse with different text is a conflict. One
turn may be active per thread; a different request while active returns busy.
An accepted command and its observable state must be persisted before its
acknowledgement. A question or approval includes a prompt ID; answer or decide
that pending prompt once. Stale or duplicate decisions return conflict. Cancel
acts on the active turn and produces a terminal event; disconnect never
cancels work. Real cancellation requires confirmation from Toryo before a
terminal outcome; the fixture completes cancellation immediately.

Event cursors are per-thread, strictly increasing integers starting at 1.
`subscribe {thread_id, after}` replays events strictly after the supplied
cursor, then follows new events; 0 means from the beginning. On reconnect the
client supplies its last *applied* cursor and discards duplicate cursors. A
cursor ahead of history is an error; the fixture retains all events. Production
retention, paging, and cursor expiration must be specified before pruning.
A server must atomically bridge replay to live events without gaps.
`worker_status` identifies the server job and workspace before Toryo accepts the
submission. `result_linked` identifies the result and the Toryo host and job.
Historical `job_linked` events remain readable. See the production recovery
contract in [Asynchronous delegation](../stack-async-delegation.md).

### Production desk activity and pending messages

The `desk_activity` capability adds a transient `activity` to `open_work.work.desk`
while the desk runs a tool. Match the desk cursor to the active turn. Use the
pending prompt and open jobs to show approvals separately. Activity disappears
when the tool finishes and never becomes a conversation event.

With `chat_followups`, the same desk object includes an ordered `followups`
array. Each command connection must negotiate this capability too. For example,

```json
{"op":"change_followup","thread_id":"thread-1","turn_cursor":7,"id":"draft-a","change":{"action":"queue","text":"Use the second edition."}}
{"op":"change_followup","thread_id":"thread-1","turn_cursor":7,"id":"draft-a","change":{"action":"edit","revision":1,"text":"Use the third edition."}}
{"op":"change_followup","thread_id":"thread-1","turn_cursor":7,"id":"draft-a","change":{"action":"cancel","revision":2}}
```

Use a fresh ID for each message. The receipt echoes the active turn cursor.
The queue accepts optional `attachment_ids` within the combined message limit.
Edits preserve position and attachments. A changed revision or a finished turn
rejects the operation. Clients retain unconfirmed drafts and never automatically
resubmit them. Answer an open question with `answer` and decide approvals with
`approve` as before.

The active turn cannot read the queue. On completion, failure or cancellation,
the server appends the terminal event and admits one user message containing
the remaining entries in order, separated by blank lines, in a single transaction.
Only this delivery enters the transcript. A pending receipt makes no claim
about what the model has read or applied.

## Fixture

Run `bash scripts/worker-cargo.sh run -p fuzukue-server -- /path/to/fixture-state.json`.
Without an explicit path the fixture uses `fuzukue-server-fixture.json`.
The state path must be writable. This unauthenticated loopback fixture is for
local development only. It saves a JSON snapshot before responding; it is not
a production database, power-loss guarantee, or concurrent multi-process
store. Scripted messages emit a fake job, progress and reply chunks, then a fake
result. Include `[question]` or `[approval]` to pause until the corresponding
response or cancellation. No provider or Toryo is invoked. Stop and restart
with the same state path to exercise replay and idempotence.

Example request lines, each followed by Enter:

```json
{"op":"create_thread","title":"Example"}
{"op":"post_message","thread_id":"thread-1","client_request_id":"example-1","text":"hello [question]"}
{"op":"get_thread","thread_id":"thread-1"}
{"op":"answer","thread_id":"thread-1","prompt_id":"question-1","text":"yes"}
```

On a second connection send `{"op":"subscribe","thread_id":"thread-1","after":0}`.
The protocol also carries progress, prompts, job links, and turn completion.

## Run fuzukue-client

From the checkout root, start a fixture in one terminal and the client in another.
Both commands use loopback TCP. Choose an available port and a writable state path.

```sh
state_dir=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-client.XXXXXXXX")
FUZUKUE_SERVER_FIXTURE_ADDRESS=127.0.0.1:17878 FUZUKUE_SERVER_FIXTURE_EVENT_INTERVAL_MS=400 \
  cargo run --locked -p fuzukue-server -- "$state_dir/state.json"
```

```sh
RUST_FONTCONFIG_DLOPEN=1 cargo run --locked --manifest-path crates/fuzukue/Cargo.toml \
  --features fuzukue-client --bin fuzukue-client -- 127.0.0.1:17878
```

On Debian and Ubuntu, direct client builds need the linker files from
`libxcb1-dev`, `libxkbcommon-dev`, and `libxkbcommon-x11-dev`. The headless
capture below can use the installed runtime libraries.

Enter a title and choose **New thread**, or choose an existing thread in the
sidebar. Use **Send** or the Workbench send shortcut (Ctrl+Enter on Linux and
Windows, Command+Enter on macOS). The fixture interval in the example spaces
out streamed events so individual reply chunks are visible. The client loads
each selected thread's history and resumes its dedicated subscription from
the last cursor it applied. It keeps unsent drafts in memory while switching
threads. The conversation header shows the desk turn's progress. Delegated jobs
have status rows, result links, and optional question or approval cards in the
transcript. A `worker_event` begins a new desk turn. Answer a worker question
from its card and use the same composer for the answer. Approve or decline from
the approval card. Stop reply cancels the desk turn. The desk's `cancel_job`
tool cancels a delegated job.

The server integration ending at `7c0dd59` adds an additive `get_result`
request and response. The GUI still needs to send `get_result` with the
thread and result IDs, handle the JSON `result` response and errors, and
present the retrieved content; this slice only displays the result link. No
server integration or restart recovery behavior is implemented here.

The Linux capture starts its own fixture on an OS-assigned loopback port and
uses a temporary state file. It checks thread switching, history, Japanese
marked-text handling, partial and completed replies, pending prompts, decisions,
cancellation, and replay of job and conversation events after disconnect.

```sh
bash scripts/shot.sh --fuzukue-client "${TMPDIR:-/tmp}/fuzukue-client-shots"
```

## Windows to WSL channel and probe

Proposed minimal first connection: Windows fuzukue-server starts a fixed WSL bridge
with `wsl.exe --exec`, using inherited stdin/stdout pipes to exchange framed
requests. The Windows process selects the distribution and WSL user explicitly;
the WSL service must expose its real job operations to that bridge under the
same user. The OS process/pipe handles are the local access boundary, not an
unauthenticated WSL TCP listener. A per-launch random secret and challenge on
the inherited pipe bind the bridge handshake to that launched process; never
put the secret on the command line or in logs. This does not independently
authenticate an already-running Toryo service, and a hostile same-user
process or compromised WSL account is outside this minimal boundary. The
bridge-to-service peer identity and reconnect mechanism still need design;
a successful probe is not evidence that Toryo is authenticated or reachable.

Run `py scripts/fuzukue-server-wsl-probe.py` on Windows with WSL and Python 3
installed in the selected default distribution. It starts a WSL child, sends
a random secret and challenge only through stdin, and verifies its HMAC on
stdout. Run `python3 scripts/fuzukue-server-wsl-probe.py --local` to exercise the
same handshake entirely in the current environment. The probe does not change
accounts or settings and does not contact the running server. Windows launch,
distribution/user selection, real Toryo handshake, service restart, and
disconnect/reconnect remain to be verified on the Windows machine. On 2026-12-04
the local-only command passed in Linux/WSL; the Windows command was not run.

## Gaps against [skills and MCP settings](skills-mcp-settings.md)

- Provider: implement the Codex-in-WSL adapter, streaming, failure and job
  recovery, and explicit model/role configuration. The fixture has no model.
- Skills: Windows fuzukue-server selects project/user skill folders (project wins),
  sends complete OS-labelled skill snapshots with the job, and Toryo pins
  them for retries and deletes them with the job. None is wired here; tone
  instructions stay outside those snapshots.
- Job-scoped MCP: define how registered servers and credentials are made
  available to an individual Toryo job without exposing unrelated tools.
  Registration location and approval authority remain undecided and are not
  prerequisites for this fixture. Existing approval events do not settle them.
- Console: a real interactive console is deferred; it needs separate session,
  input, resize, output and lifetime semantics. Reply/progress events are not
  an interactive terminal.
- Workspace selection and durable project records remain open work; thread to
  workspace is many-to-many and the selected job workspace needs recording.
