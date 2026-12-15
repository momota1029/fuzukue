# Local Codex desk turn measurement

Set `FUZUKUE_TRACE_MS=1` before starting the server to opt in. The server writes one record when a Codex desk turn ends, including failed or interrupted turns, to `<server home>/diagnostics/codex-desk-turns.json`. The file keeps the latest 64 records, newest first. It contains fixed labels and numeric fields only. No message text, model name, thread ID, host path, or token stream is stored. No extra Codex calls are made.

To inspect records without changing them, run:

```sh
jq '.' '<server home>/diagnostics/codex-desk-turns.json'
```

`wall_ms` starts immediately before the `turn/start` request and ends when desk turn handling returns. It includes approval waits and interruption cleanup. `first_response_ms` uses the same start and ends at the first nonempty agent message delta or completed agent message on the matching turn; null means none was observed. It measures response content, not the first protocol event.

`last_input_tokens`, `last_cached_input_tokens`, and `last_output_tokens` are the most recent complete `tokenUsage.last` report explicitly tagged with that turn ID. `usage_scope` is `last_reported_invocation` when input and output are available, otherwise `unknown`. Any missing field remains null. These values may describe only the last model invocation; they are not per-turn totals. `tokenUsage.total` is cumulative for the thread and is deliberately excluded. Context window percentage is separate and never used as token consumption. Untagged updates are excluded because their turn attribution is uncertain.

`steers_submitted` counts follow-ups passed to the Codex transport. `steers_confirmed` counts those for which the matching RPC reply and user item were both recorded. `max_steer_confirm_ms` is the longest time between these two stages, or null when none was confirmed. This interval excludes any queue wait before submission, model response time and forwarding to a project worker. Acknowledgment by itself does not establish that the model acted on a correction. Older records have nulls for the new fields.

Writes happen once at turn exit. A failed local diagnostic write does not fail the desk turn. The file is intended for one server process. Concurrent independent server processes sharing a home can overwrite each other's recent records.
