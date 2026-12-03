# Split front and work servers: recovered documents

The design and inventory for the split under `target/` were lost. These documents
rebuild them from source, from surviving excerpts, and from a W28 report recovered
from a copy.

| Document | Content |
| --- | --- |
| [design.md](design.md) | Decision, topology, `SetFocus` and the focus fence, stages, race tests |
| [routes.md](routes.md) | Matrix of the 152 `ClientMsg` variants and the HTTP routes |
| [events.md](events.md) | Matrix of the 183 `ServerEvent` variants and 2 server-to-client commands |
| [desktop-paths.md](desktop-paths.md) | Desktop edit, save, PDF build and view, from UI entry points to dispatch |
| [android.md](android.md) | Legacy Android operation inventory reconciled with split routes/events, implementation gaps, and proposed device assertions |
| [parity.md](parity.md) | What works, what is server-only, missing or discarded, and drift from main |
| [w28-rehearsal-report.md](w28-rehearsal-report.md) | W28 report, recovered from a copy; original evidence lost |
| [w28-ui-assertions.md](w28-ui-assertions.md) | Which W28 results are desktop assertions, and how the revision can express them |

## Revisions

| Short | Commit | Role |
| --- | --- | --- |
| `ae2a59c` | `ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995` | Live legacy baseline |
| `3e165c3` | `3e165c3aa149d1b8e441102b53aaf62c685f4a6b` | Split candidate (branch `split-w28-cpu-integration`) |
| `1bcc0b4` | `1bcc0b412b9e45d51d1a6e19b7e60c43daaee5bb` | Sudare editor integration; same server and protocol crates as `ae2a59c` |
| `fa3e05a` | `fa3e05ac0e6294c0bc5cb6b02ddba04ee346df9f` | Merge base of `ae2a59c` and `3e165c3` |

A citation such as `front/public.rs:271` refers to the revision named by its
document, section or column. Line numbers are valid only at that revision.

## How far to trust each part

| Kind | Where |
| --- | --- |
| Read from source | Variant lists, line citations, dispatch coverage, desktop paths |
| Recovered from excerpts | The decision, route legend, `SetFocus` rules, stage names, race sequences, the parity classification |
| Recovered from a copy | The W28 report |
| Reconstructed or proposed | Per-variant route, authorization, split carrier and stage; exit criteria; race outcomes; the mapping of W28 results to desktop checks |

No code under `crates/` was changed, and no test suite was run. The one executable
check is variant coverage:

```sh
python3 -I scripts/split-matrix-coverage.py ae2a59cfe21a7fe4cecd3c5921e160f2dafcb995
```
