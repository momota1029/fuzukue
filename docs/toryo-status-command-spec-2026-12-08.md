# Toryo running-work status command (2026-12-08)

## Owner's decisions

The owner can ask through the Toryo CLI or through the fuzukue-server front desk. The request covers all running jobs or one job by ID. Each summary covers activity since the last successful request for that job, starting at job creation for the first request. It should name the commands, the builds and tests they ran, their results and errors, and any current waits. Use the light-work role (軽い作業) and reply concisely in the owner's language, with Japanese as the default. Tests use fixtures.

## Confirmed behavior at the base commit

- Toryo's authenticated owner protocol has per-job status and event replay. The event cursor is the length of a job's persisted agent event vector. Agent status includes pending questions and approvals. The native Codex adapter records command start and completion notifications, including the output the provider includes in them. It did not record separate command output deltas.
- Claude's decoder persisted the command text for successful Bash calls and the tool completion flag. It discarded the tool result body and the failed Bash command text. Already discarded records cannot be reconstructed from Toryo's event store.
- Ordinary Toryo command jobs store their argv in the job record and write stdout and stderr to files in the job's managed directory. The existing result and artifact operations are for finished jobs.
- fuzukue-server keeps delegated-job IDs, Toryo host and job IDs, and its own event polling checkpoint in SQLite. Direct Toryo jobs can exist without that record. The role settings expose backend, model and effort, with a per-conversation override over the global default.

## Implemented behavior

- Run `toryo status [--job JOB_ID] [--language LANGUAGE] [--port PORT] --owner-key-file PATH`. The key path can also come from `TORYO_OWNER_KEY_FILE`. The CLI connects to the local fuzukue-server on port 7878 by default. Use the default Toryo environment's owner key. The CLI signs the exact query and a one-use server nonce with HMAC-SHA256, and the status RPC accepts loopback peers only.
- The front-desk tool is `running_work_status`, with optional string fields `job_id` and `language`. It is available in user-initiated turns, including plan mode. Desk calls resolve the conversation's light-work override. CLI calls resolve the global light-work setting because there is no conversation context. Both reuse the configured backend, model and effort.
- The server queries the configured Toryo hosts for owner-visible jobs in the Running or Cancelling state. It includes direct agent and ordinary command jobs on those hosts, and accepts either the native job ID or the fuzukue-server delegation ID. A host or job failure appears alongside any successful results.
- Each job supplies a snapshot boundary and a separately paged activity read. Agent pages use the event index. Ordinary jobs use byte offsets for both output streams. New Claude records include shell input and results, including failures, and known execution or test tool calls. New Codex records include command output deltas. Both use the output their adapters actually receive.
- The shared last-asked cursor lives in `conversations.sqlite3`, in `running_work_cursors` keyed by configured host and Toryo job ID. Concurrent requests for the same job serialize in fuzukue-server. A failed activity read or model call leaves that job's cursor unchanged. A successful job advances through its snapshot. Activity appended during summarization belongs to the next request.
- Activity is filtered and paged, then summarized in bounded batches. A very large agent record is shown as a marked head and tail excerpt. First-call summaries flag gaps in older Claude shell history. Requests with no new activity skip the model and can still report a wait or cancellation.

## Open questions

- How long should the additional command output and last-asked cursors be retained, and which kinds of output should be redacted before going to the selected model provider?
- Whether all CLI installations should discover their key path and port automatically, and whether language should be stored as an owner preference. The current design uses an explicit flag or environment variable for the key path, and an explicit language override to the Japanese default. Built-in status messages support Japanese and English.
- Whether the status should also cover work after the Toryo job exits, such as fuzukue-server publication or integration, or Toryo hosts absent from this server's environment list. An older Toryo without the snapshot operations reports as unavailable.
