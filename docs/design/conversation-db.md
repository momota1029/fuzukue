# Conversation database design

> Historical note (2026-12-16 / TODO 204). References to the retired server, client and build paths describe earlier revisions.

## Decisions

On 2026-12-04 the owner decided that the growing conversation-related files should be managed in a database. Continuously updating Markdown is unnecessary. Approval and write audit details have little retention value, and failed jobs are rarely reopened. Export is on demand: both a readable conversation Markdown export and an old-layout export for an older binary are required. This supersedes the earlier proposed 30-day continuously updated Markdown rollback.

## Scope and interpretation

The following is a proposed interpretation of “everything”, pending confirmation: conversations, worker transcripts, tool payloads, job results, approval and invocation records, and plan history belong in the database. Manuscripts, cards, user attachments, and other user-authored files remain files. Import and export must preserve their references and must not silently move or delete those files.

## Proposed storage and access

Use a private SQLite database at `<workspace-state>/conversations.sqlite3`. Stable message and item identifiers, order, revisions, and generation and through semantics must survive import and export. Store large tool payloads as content-addressed BLOBs and read them on demand. Keep the client wire contract unchanged. Bound the process-wide page cache to approximately 32 MiB and evict idle pages after approximately 60 seconds; measure actual memory and tune before rollout.

For substring search, encode overlapping Unicode scalar pairs as ASCII FTS5 tokens, then verify candidates against the original text. Two-character queries must work. Define and test the behavior of shorter queries and normalization explicitly. The index is derived and rebuildable.

## Retention proposal

Expire machine detail, invocation and approval audit records after a short window; use the same short window for failed jobs. Choose an explicit duration and validate it operationally before enabling deletion. Never discard undelivered results, active or resumable work, pending approvals, or material that might be the only copy of work. Retention is separate from migration, requires reachability and delivery checks, and must be observable and reversible through backups. No expiry is enabled in stage 1.

## Stages

1. Implement the schema, resumable import from the existing logical transcript, validation, on-demand exports and search, tested with synthetic data. Existing readers and writers remain authoritative; do not delete real data.
2. Exercise imports against protected copies, including interrupted imports, changing journals, malformed and ambiguous input, large payloads, and old-binary export round trips. Measure disk, peak memory, startup and search costs. Establish backup and recovery procedures.
3. Integrate bounded, on-demand reads and database writes behind a per-workspace gate. Preserve item IDs, generation and through in the wire protocol. Test concurrent writes and crash recovery, then verify the final source watermark while writes are fenced.
4. Cut over each workspace only after verification succeeds. Monitor integrity, correctness, memory, latency and disk use. Enable retention separately only after its duration and safety checks are approved.

## Import, cutover and rollback

Import the existing logical transcript rather than assuming a Markdown file alone is complete. Record a per-workspace journal watermark transactionally with imported content, and resume idempotently. Verify source and destination counts, order, identities, revisions and checksums at a stable watermark. Preserve ambiguous or corrupt inputs and block that workspace's cutover; never infer missing data. Fence source writes for final catch-up and verify again before switching authority. Keep source files untouched during stage 1.

After cutover, generate a Markdown export on request. For rollback, stop or fence writes, export a complete old-layout snapshot to a separate destination, validate it with the older binary and preserve the database and original data until recovery is confirmed. The export must include all legacy state needed by that binary, including journals and referenced payloads, and represent a consistent point in time. Continuous Markdown mirroring is not required.

## Stage 1 offline commands

Use `secretaire conversation-db --help` to see the import, verification, search, payload, and export commands. Import takes a workspace ID, a quiescent project snapshot, a quiescent workspace-state snapshot, and a database path outside both snapshot roots. The two journal byte offsets, highest observed sequence, and source file checksums bind the database to that snapshot. An interrupted import resumes at committed file and conversation boundaries. A newer snapshot requires a separate database during stage 1.

The importer preserves portable thread files, checkpoint and append data, both workspace journals, tool payloads, and selected conversation-related state. Jobs represented in the transcript retain their item IDs and metadata. Other selected machine records, including pending work, approval queues, invocation history, and plans, are archived as their legacy files. The first imported item revision is zero because the legacy format does not persist per-item revision history. An unmatched journal-only session blocks verification when no portable conversation or retirement record identifies it. Search verifies literal, case-sensitive Unicode substrings, with a scan for single-character queries.

Legacy export writes separate `project/` and `state/` trees for an older build that supports the source formats. The exporter recomposes and verifies the relocated snapshot before publishing it. The export is a conversation-state overlay. Workspace configuration, manuscripts, cards, and user attachment files are supplied separately from the original workspace or its backup. Older-binary validation on protected workspace copies is required before cutover.

Stage 1 can increase disk use because it keeps the legacy snapshot and the relational transcript and search index. The legacy archive and tool payloads share identical content-addressed chunks where possible. Measure the steady-state database separately after bounded reads and the final legacy export strategy are established.
