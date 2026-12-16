# Asynchronous delegation in the new stack

Codex and Claude Code use the same front-desk MCP endpoint for delegation and memory. The endpoint associates a tool call with its desk thread. The desk uses `delegate`, `list_jobs`, `job_status`, `message_worker`, `answer_worker`, and `cancel_job`. Delegation records a job in SQLite and returns its ID before contacting Toryo. The server limits active jobs per thread with the top-level `max_active_jobs_per_thread` setting, which defaults to 4. Desk turns produce ordinary replies and finish independently of the workers.

The server runs and resumes each delegated job independently. It persists Toryo's submission key and event cursor, along with the remote job ID when known. It commits prompt and terminal notifications with the job checkpoint to the existing external-event inbox. Stable event IDs and atomic inbox admission give each notification one transcript turn across reconnects and restarts. An interrupted desk response can be retried from that turn. Toryo determines the outcome of interrupted worker commands. The desk receives typed job events with worker text as reference data. A completion can summarize results and surface any decision needed from the user.

The transcript shows queued and finished jobs and retains Toryo result links. Native worker questions and approvals keep their existing cards and can coexist with desk turns. A desk may relay an answer or an explicit user approval to a worker. Follow-ups use the worker conversation after the current run. Attachments, configured test results, and worker-shareable memory follow the existing job preparation paths.

The upgrade preserves threads and historical transcript events. Active turns using the former fixed-format handoff end with an upgrade message so the user can decide whether to resubmit.

## Corrections and recovery

Use the job ID returned by `delegate` for `message_worker` and `cancel_job`. Each native approval or answer uses the prompt ID from that job. An open card leaves the other jobs available. A chat correction queued while the desk is reporting becomes a user turn before the next automatic notice.

`message_worker` returns a local `input.message_id`. Look it up in `job_status.inputs`. The request key associates a bridge call with the corresponding Toryo input ID within that job. The same numeric input ID can occur on other jobs.

| Input state | Evidence |
| --- | --- |
| `queued` | The desk stored the correction. |
| `unconfirmed` | The server reserved the call and has no receipt yet. |
| `acknowledged` | Toryo accepted the input. |
| `delivered` | The native worker received the instruction. |
| `applied` | The matching instruction finished with exit code zero and its own success or no-change report. For answers and approvals the native prompt accepted the response. |
| `undelivered` | The worker closed its inbox or ended before delivery. |
| `failed`, `cancelled` | The worker reported that outcome for the instruction. |

A successful report is evidence from the worker. Review the result and test evidence separately. Each new instruction supersedes the earlier outcome and test verdict when it starts. Milestones remain in the same job history. A correction that arrives after the terminal checkpoint is rejected explicitly.

After a disconnect the server looks up the pinned submission and resumes from the saved cursor. It reconciles input receipts from status and result snapshots without sending the input again. An older host may only confirm delivery. A missing receipt leaves the input unconfirmed and can require review. Only an explicit, successful outcome with no unresolved inputs permits successful completion. An expired or unverified result is `stale`. A clean exit without an outcome is `unreported`. These states, `cancelled` and `undelivered` hold dependent jobs. Check the job and its result before deciding whether to issue a new instruction.

The conversation store adds `worker_inputs` on open and retains the version 24 tables and existing message IDs. A previous server can still read the sent flag. Old sent rows have no per-command evidence and remain acknowledged. The new Toryo receipt fields are optional when reading earlier snapshots.
