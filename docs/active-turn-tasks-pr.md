# Show current tasks while a chat reply is in progress

## Issue

The native chat composer shows that a reply is active, but gives users little basis for a correction before that reply arrives. A synthetic turn that reports two plan steps in progress and a third pending reproduces the gap. While the turn is still active, type a follow-up and send it. The user should see the separate tasks and be able to steer the same turn.

## Pull request

- Show public desk plan steps and typed activity alongside same-conversation worker titles and milestones above the composer. Label task states in Japanese and English and retain the generic activity indicator if details are unavailable.
- Carry desk tasks on the existing OpenWork subscription. Check provider thread and turn IDs, then match the local conversation, request and start cursor. Keep activity out of history and clear it on cancellation or completion.
- Preserve active-turn follow-ups, stop, approval controls and the final reply. Scope the extra display data to public labels and allowlisted activity types.

## Verification

The synthetic Codex fixture publishes concurrent tasks before its reply, accepts a correction during the turn, and checks that mismatched scopes and private payload fields stay out of task snapshots. A subscription test checks cursor stability, cancellation and completion. Client tests cover request matching, task states, localized labels and steering. The narrow composer scenario is part of the default Linux client shot described in [headless.md](headless.md).

- Locked offline tests on Rust 1.98.1 passed for 80 server cases and 13 native client cases. The targeted Cargo commands took 10.12 s and 6.52 s respectively, including incremental build time.
- In the in-process subscription test, one update took 0.288 ms from publication to receipt. The task object added 83 bytes before the surrounding OpenWork envelope. This sample excludes provider and network latency.
- The configured Toryo suite stopped before compilation because its offline build copy could not resolve the locked tojihimo dependency. The macOS host stopped the shot script at its Linux check. No PNG was produced.
- Desk task detail comes from the main Codex turn when it emits supported public signals. The generic indicator remains available for other providers and for turns without a public plan or supported activity.

## Changed files

- Protocol under *crates/fuzukue-server-protocol/src/* includes *lib.rs* and *turn_tasks.rs*.
- Server under *crates/fuzukue-server/src/* includes *desk/codex.rs*, *desk/codex/turn_tasks.rs*, *desk/codex/steering_tests.rs*, *service.rs*, *service/tab_tests.rs*, *store.rs*, *store/todos.rs* and *store/turn_tasks.rs*.
- Native client under *crates/fuzukue/src/client/* includes *main.rs*, *progress_data.rs*, *transcript.rs*, *turn_tasks.rs* and *shot.rs*.
- Localization updates *locales/en/fuzukue-client.ftl* and *locales/ja/fuzukue-client.ftl*. Verification notes update *docs/headless.md* and this summary.
