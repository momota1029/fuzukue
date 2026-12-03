# Dogfooding specification — partial reconstruction

This is a reconstruction, not the lost original or an approved specification. Source: recovery inventory `docs/split-recovery-inventory-2026-12-04.md`, and migrated dogfooding thread `thread-74451d8ed610258ca245a1b5a117d71a`, message 162637 / `msg_011Chb7AEKpw2TshiU2omBoi:1`. The original `target/dogfood-spec/spec.md` and a copy have not been acquired. The acquisition ledger is empty. This durable copy exists because `target/` is disposable.

The recorded summary says the original covered the usage flow, a warmed build area, failure diagnosis, switching and rollback, resource limits, the server split, work items, and acceptance criteria. It was a document only; implementation and tests were not reported. Exact procedures, limits, work items, acceptance criteria, and any approvals are unknown.

Recorded recommendations, not decisions:
- Start builds manually; automatic watching is opt-in.
- In the first version reject a build with uncommitted changes and ask for a commit.
- Start bulk switching with the server. The available indexed excerpt truncates the remainder and does not establish the desktop policy or the fourth recommendation.

Further reconstruction requires the full migrated message or the original file, and a check of subsequent decisions. Do not treat this summary as authorization to build, switch, deploy, or roll back.
