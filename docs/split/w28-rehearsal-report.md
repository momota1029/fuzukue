# W28 rehearsal report (recovered from a copy)

> **Provenance: recovered from copy.** The original evidence files (reports, logs,
> drivers and screenshots) are lost. This document transcribes a summary of the
> report, including its 2026-12-03 follow-up, as recovered from a surviving copy.
> It was not regenerated or re-run, and none of its results can be re-checked
> against original artifacts. Host names are omitted. All users are synthetic.

Revision under test: `3e165c3aa149d1b8e441102b53aaf62c685f4a6b`.

## Passed

| # | Result |
| --- | --- |
| P1 | Signed same-SHA release preflight |
| P2 | Invitations |
| P3 | `BeginUpload` replay with a single owner receipt on both work servers |
| P4 | Offline backup and generation-2 restore of the front database and both work databases |
| P5 | Interrupted cutover (work B killed after work A's ACK): admission denied, resume under the same cutover ID, durable ACKs, receipt-continuity gate, single admission |
| P6 | Desktop enrollment of two users |
| P7 | `SetFocus` on the same conversation, alpha revision 1 to beta revision 2, with history unchanged, and refusals for cross-user and ungranted access |
| P8 | Scoped approval and work artifact after the focus change |
| P9 | Migrated approval is audit-only |
| P10 | Local `pdflatex` edit, then the fixture artifact opened in the desktop |
| P11 | Continuity across a front-only restart |
| P12 | Refusals after grant revocation |
| P13 | Reuse of desktop credentials |
| P14 | Select-previous rollback |
| P15 | Restore preserved invitation, upload and feed rows |
| P16 | Generation-1 destinations and cursor rejected |
| P17 | Owner-configuration and unfinished-claim controls block admission |
| P18 | Logical outcomes of the uninterrupted, interrupted and control runs are byte-identical |
| P19 | Stored bytes of the migrated front attachment have SHA-256 `496b0335a753c2a0e50f817c5efc8480b2f387fd8e01e42b106e3efc431a3a91` |
| P20 | 15 screenshots (lost) |

## Not run

- Windows, Surface, Android, multi-host, real users, and the Windows admission CLI.
- Production backup retention.
- Replay of non-empty saved views and stream cursors.
- Interruption during import, and the import corruption matrix.

## Not passed

1. **Desktop download of a migrated attachment.** No public RPC issues a front
   handle for a migrated attachment ID, and `ReadHistory` returns no attachment
   references. Minimum to close: attachment references in split history; a
   short-lived front handle after an ownership check; download over the existing
   bulk transfer; verification of the digest for the owner and of refusal for
   another user, both by ID and by handle.
2. **Desktop edit, build and publish.** The split connection drains `SaveSource`
   and `BuildPaper`, and neither the front nor the work dispatch can save, build or
   publish. Minimum to close: a scoped split route that reuses the legacy save and
   build in the destination work server, and publication of the PDF as a work
   artifact.

Source reading at the same revision agrees with both failures: see
[parity.md](parity.md).
