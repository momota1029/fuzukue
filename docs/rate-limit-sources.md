# Rate-limit sources for the title bar

Research snapshot: 2026-12-11. This describes locally observed files and source code; it is not a guarantee that either vendor will keep an undocumented format stable. No private web pages were scraped. The examples below are reduced or synthetic, with account identifiers and credentials removed.

## Findings

| Source | Five-hour and weekly coverage | Refresh and reliability |
| --- | --- | --- |
| Claude Code status-line stdin `rate_limits` | Installed usage-limits plugin says session and shared week; model-specific weeks require the usage response/cache | During status-line updates after API responses; actual payload not captured in this investigation. Version-dependent and may be unavailable before a request. The title bar uses the stream instead. |
| Claude `/usage` | Both, according to the locally installed plugin; interactive UI | On demand; human-readable UI, not a stable machine interface. `/status` coverage was not verified. |
| Claude stream JSON | `rate_limit_event.rate_limit_info` can carry a window or a `unifiedWindows` map. `result.usage` contains token counts. | Streamed during a request. The implementation uses the shape already parsed by secretaire, with fixtures for individual and unified windows. |
| Claude local cache / plugin | `cachedUsageUtilization` is described by the installed plugin; plugin live cache observed with both windows and scoped limits | Cache depends on Claude or plugin activity; may be stale, absent, or from another account. Plugin files are not a Claude Code contract. |
| Codex app-server `account/rateLimits/read`, `account/rateLimits/updated` | `primary` and `secondary` can describe both windows; inspect `windowDurationMins`, not position | Explicit read and server notifications; may be absent for a provider/account or return only one window. Protocol version and actual delivery must be verified. |
| Codex local rollout JSONL | Observed `event_msg` / `token_count` with `rate_limits`; example had only a seven-day primary window | Written as session events occur; stale when idle, incomplete and internal. Useful diagnostic fallback, not a global authoritative cache. |
| Codex `exec --json` | Rate-limit snapshots in exec output were not verified here | Do not assume `turn.completed.usage` includes account windows. |

## Claude Code

WSL has `/home/momota1029/.local/bin/claude` version `2.1.335`. Windows has `C:\\Users\\momot\\.local\\bin\\claude.exe`; its version and behavior were not run or compared. The restricted job PATH omits both CLIs; use their installed absolute paths or restore the normal user PATH. A login, network access and an eligible subscription affect available data.

For stream inspection, run `claude -p 'Reply OK.' --verbose --output-format stream-json --include-partial-messages` and inspect one JSON object per line. This sends a model request and consumes usage; it may expose prompts, responses and session IDs. `system`/`init`, `assistant`, `stream_event`, and `result` are the frame types handled in Toryo. A reduced result shape, based on Toryo's fixture, is:

```json
{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":2,"output_tokens":3,"cache_read_input_tokens":4,"cache_creation_input_tokens":5},"total_cost_usd":0.5,"num_turns":1}
```

Those are per-run usage/cost fields, not a remaining percentage or reset. No live request was run for the research snapshot. Secretaire already parses `rate_limit_event.rate_limit_info.unifiedWindows` with fractional `utilization`, Unix-second `resetsAt`, and a `status`. The title bar also accepts a single window identified by `rateLimitType`. Unknown `system` messages may contain additional fields and should be inspected with redaction rather than assumed absent. For the interactive CLI run `claude`, then enter `/usage` or `/status`; these commands were not exercised in this environment, so do not parse their screen text as a stable API.

The locally installed `usage-limits` plugin's `skills/usage-limits/references/how-it-works.md` describes Claude's status-line input as containing `rate_limits` derived from response headers for session and shared week. Configure a status-line command in Claude Code settings and capture only the sanitized `rate_limits` object from its stdin to verify the exact installed-version schema and cadence. The plugin describes model-scoped weekly limits as coming from the usage response/cache instead. A status line is a single user configuration: do not silently replace an existing command; handle disabled status lines and concurrent sessions. This finding is plugin source evidence, not an independently captured Claude event.

The same plugin says Claude caches `cachedUsageUtilization` and describes an OAuth usage request used by `/usage`. Its own `~/.claude/usage-limits-live.json` was observed, with `fetchedAtMs`, `utilization.five_hour`, `utilization.seven_day`, and `utilization.limits` including scoped weekly limits. Reduced example (values illustrative):

```json
{"fetchedAtMs":1796950082064,"source":"api","utilization":{"five_hour":{"utilization":10,"resets_at":"2026-12-11T03:20:00Z"},"seven_day":{"utilization":15,"resets_at":"2026-12-16T00:00:00Z"},"limits":[{"kind":"weekly_scoped","percent":2,"scope":{"model":{"display_name":"Fable"}}}]}}
```

`usage-limits-fetch.json` recorded a successful attempt and `delayMs: 120000`; this is a plugin policy, not a guaranteed update interval. `usage_state.json` was also present with `captured_at`, `five_hour.used_percentage`, `seven_day.used_percentage`, and Unix `resets_at`; its writer and freshness are unverified. These files may be missing, stale or tied to another account; avoid reading credentials or assuming their writers are Claude itself. The plugin documents `GET https://api.anthropic.com/api/oauth/usage` using Claude's login token and beta header; this is an undocumented internal integration, not recommended as the first implementation because of credential handling, account eligibility, compatibility and throttling. Never log or persist the token. The exact Claude-owned cache location, schema and update cadence require separate verification.

## Codex

WSL `/home/momota1029/.local/bin/codex --version` reported `codex-cli 0.173.0`. A Windows Codex executable/version was not established. For app-server use `codex app-server` over stdio, send JSON-RPC `initialize`, wait for its response, send `initialized`, then request `account/rateLimits/read` with an ID. Observe `account/rateLimits/updated` notifications as well. The following is a **schematic, unverified wire example**; generated schemas or an actual server response must establish exact fields for the deployed version:

```json
{"id":2,"method":"account/rateLimits/read","params":{}}
{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":32.0,"windowDurationMins":10080,"resetsAt":1796888280},"secondary":null}}}
{"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":32.0,"windowDurationMins":10080,"resetsAt":1796888280},"secondary":null}}}
```

Treat `resetsAt` as Unix seconds only after confirming the local schema. The read gives a point-in-time snapshot; notifications depend on server activity and are not a periodic heartbeat. The desk reads once when it starts or reconnects, then listens for updates. An idle account may emit no updates. `primary` is not necessarily five hours: the observed local example below is a week. Preserve null, unknown durations and any additional limit identities separately.

For exec, `codex exec --json 'Reply OK.'` produces JSONL and sends a real request. No such live run was performed, so whether this version exposes rate limits there is unresolved; token usage in turn completion alone is not a rate-limit snapshot.

Local `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` contains persisted session events. A reduced actual observation, with values rounded and credits/account data omitted:

```json
{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":32.0,"window_minutes":10080,"resets_at":1796888280},"secondary":null}}}
```

This is snake_case, unlike the schematic app-server JSON above. It was observed with only the weekly window; other sessions/accounts may have two windows or none. The JSONL can contain sensitive conversation text and is per-session, not a supported cross-account cache. Do not ingest whole transcripts merely to get a rate limit. Local state databases and other files were not established as a reliable current quota source; `auth.json` is credentials, not a quota API.

## Title-bar data flow

* The fuzukue desk captures Claude stream events and Codex account snapshots. It makes one bounded Codex account read when connecting and handles subsequent account-level notifications before routing turn events.
* Toryo captures Claude rate-limit events before decoding the conversation. Its Codex transport also captures account notifications received during startup calls and before the thread filter. Toryo sends normalized windows over the existing job event stream for the OpenAI Codex provider and for Claude. Fuzukue records these observations without adding them to conversation history.
* For each provider, the server selects the freshest current desk or worker observation, with the desk winning ties. It can accumulate separate windows from partial updates from the same source. Worker sources are grouped by configured Toryo host so windows from different hosts do not get combined.
* With no current live data for a provider, the server checks the local profile. Claude uses the freshest usable `usage-limits-live.json` or `usage_state.json` under `CLAUDE_CONFIG_DIR` or `~/.claude`. Codex checks the tails of up to twelve recent rollout files under `CODEX_HOME/sessions` or `~/.codex/sessions` and uses the session with the newest usable quota event. The reader only decodes lines containing the quota field and retains window data. Cache reads are shared across clients and limited to once every 30 seconds.
* Fuzukue clients request `get_rate_limits` on connection and every 15 seconds. A provider appears when at least one window has a percentage and a future reset. The title bar floors the remaining percentage of the tightest window and uses the warning color below 20%. The popover shows every current window from the selected source with its observation time and local and relative reset times. The client removes windows at reset even if it cannot reach the server.

The fallback files do not establish account identity. A login change can leave previous observations visible until a fresh observation or reset. Scoped windows with a percentage and a known reset are shown independently. An undated window cannot establish current headroom. The title bar does not contact undocumented OAuth endpoints or use conversation token counts to infer quotas. Windows provider versions and live payloads were outside the original investigation.
