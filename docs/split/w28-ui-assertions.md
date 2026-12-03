# W28 UI assertions

Which W28 results were asserted through the desktop, and what in `3e165c3` can
express them. Sources: the
[recovered report](w28-rehearsal-report.md) (item numbers `P…`) and the source.

The driver scripts, scenario files, logs and the 15 screenshots are lost, and no
split scenario JSON is tracked in the repository. The report states outcomes, not
the individual checks. **The mapping from a result to a desktop action, element and
expectation below is reconstructed.** Exact scenario steps, screenshot names,
expected IDs and expected error codes are unrecovered.

## What the revision can drive

| Mechanism | Detail (`3e165c3`, `crates/fuzukue/src/`) |
| --- | --- |
| `split_rpc` screenshot step | `shot.rs:104`, `:751-759`. Waits for enrollment, sends a framed request over the desktop's split connection and checks the reply. It does not click the panel's controls |
| Allowed operations | `ReadHistory`, `GetApproval`, `OpenArtifact`, `SetFocus` (`shot/split.rs:8-14`) |
| Expectations | `Error(code)`, `History(texts)`, `Approval(id)`, `Artifact{size, digest}`, `Focus{folder, revision}` with a resolved focus (`shot/split.rs:16-61`). `History` accepts inline text items only |
| Panel elements | `split-conversation`, `split-thread`, `split-history`, `split-history-older`, `split-focus-folder`, `split-focus-path`, `split-focus-revision`, `split-focus`, `split-approval-id`, `split-approval`, `split-owner`, `split-artifact-id`, `split-artifact-revision`, `split-digest`, `split-artifact`, `split-result`, `split-save` (`split_conversation.rs`) |
| Error text | Not found and permission denied both show `split-conversation-inaccessible`; conflict shows `split-conversation-conflict` (`split_conversation.rs:111-120`) |

Settings capture: `scripts/shot.sh --split-settings`
(`docs/split-release-preflight.md`).

## Assertions made through the desktop

| ID | Assertion | Report | Reconstructed check |
| --- | --- | --- | --- |
| U1 | Two synthetic users enroll their desktops | P6 | Connection reaches connected after a pairing-code `Register` (`conn/split.rs:66-150`) |
| U2 | Migrated history is visible to its owner | P7, with the migration items | `split-history` → `History(texts)` |
| U3 | `SetFocus` moves one conversation from alpha revision 1 to beta revision 2 | P7 | `split-focus` → `Focus{folder: beta, revision: 2}` |
| U4 | History is unchanged after the focus change | P7 | Same `History(texts)` before and after |
| U5 | Cross-user and ungranted access is refused | P7 | `Error(not found or permission denied)`; panel shows `split-conversation-inaccessible` |
| U6 | The scoped approval is still reachable after the focus change | P8 | `split-approval` → `Approval(id)` |
| U7 | The work artifact opens after the focus change | P8 | `split-artifact` → `Artifact{size, digest}` |
| U8 | The PDF built by a local `pdflatex` edit opens as a fixture artifact | P10 | `split-artifact` → `Artifact{size, digest}`. The edit and build happen outside the split desktop |
| U9 | The desktop keeps working across a front-only restart | P11 | Reconnect, then repeat a read |
| U10 | Access is refused after a grant is revoked | P12 | `Error(…)` on a read that succeeded before |
| U11 | The desktop reuses its saved credentials | P13 | Connect without a pairing code (saved device file) |

P9 (migrated approval is audit-only) is observable in the desktop only as a lookup:
the split panel has no decision control, so the audit-only property itself must be
asserted at the store or protocol level. The report does not say how it was checked.

## Results outside the desktop UI

P1 to P5 and P14 to P19 concern release preflight, invitations, upload replay,
backup and restore, cutover, rollback and stored bytes. They are operator, server
or store assertions. P20 is the lost screenshot evidence.

## Assertions that did not pass

| Report item | UI assertion still owed |
| --- | --- |
| Not passed 1 | The owner downloads a migrated attachment in the desktop and the digest matches; another user is refused by ID and by handle |
| Not passed 2 | An edit saved and built from the split desktop produces a published work artifact that the desktop opens |

## Reusing these as regression assertions

A rebuilt scenario should drive the panel controls as well as `split_rpc`, assert
the error code and not only the refusal, and keep the scenario JSON tracked under
`tests/shots/` with synthetic users and fixtures.
