# 211p recovery checkpoint — 2026-12-09

Status: incomplete. The full `211p` result and host-specific acceptance evidence have not been acquired. Do not treat missing observations as successful tests.

## Observations

- At 2026-12-09 05:42 JST the worker ran on `HNO3`, Linux WSL2 (`6.18.58.1-microsoft-standard-WSL2`). `toryo status` exited 127 with `toryo: command not found`; no Toryo status response was obtained. The documented command is `toryo status [--job JOB_ID] [--language LANGUAGE] [--port PORT] [--owner-key-file PATH]` (see `toryo-status-command-spec-2026-12-08.md`). Its existence in the specification is not a test result.
- A direct `git ls-remote --heads origin main dev/v11` returned only `b2a4cbf97fa42a5fae37836196b39e9b089bd749 refs/heads/main`, exit 0. GitHub's main commit listing independently returned the same SHA, subject `Merge EXE migration stage 1: updater carrier and compatibility contracts`. At this observation the remote had no exact `refs/heads/dev/v11`; this says nothing about host-local branches or past deletion events.
- Local checkout HEAD was `a671a643a73324c1be07acfd5d63654407ed593a`; local `origin/main` was `b2a4cbf97fa42a5fae37836196b39e9b089bd749` and was an ancestor of HEAD. The checkout had substantial pre-existing modifications and untracked files.
- The installed server reported by `app_help` was Linux build `4fa65278ef7c03f238e7765eef9f90fd2807a703`; this does not establish the SHA used by a specific ordinary startup or any other host.
- Library and docs searches returned no `211p` hit. The acquisition ledger was empty. Access to the Fuzukue state directory through `fs_list` was refused with the instruction to ask the front desk to use `job_status` or `job_write_audit`. A front-desk request for the full result, host identities/access, and Toryo records was made.
- `native-remote-enrollment-review-2026-12-09.md` records a static finding at `df6f3430c26dad3ef42e6e3dd95055a636efd6ed` that native startup did not reach the authenticated listener, and states that normal launch and discovery were not established. This is a separate local revision and is not a live acceptance test or proof of current behavior.

## Evidence still required, separately per host

- Complete `211p` result and its originating job ID, source and timestamp; compare exact claims with current host and Toryo records.
- Effective model and effort for each of the five identified roles, including source, overrides and time of observation. The supported front-desk operation is `get_server_settings` with `{"models":true}`; the worker cannot call it.
- Tested Toryo status command, exit status and output on each host; ordinary startup executable/source SHAs, job IDs and timestamps.
- Direct host-local `dev/v11` state and, if deletion itself is claimed, deletion event evidence. The remote query above proves absence of the exact remote branch at query time only.
- Native Windows ordinary startup and update observed independently on each applicable host: launcher and executable identity/hash, before/after version or SHA, job IDs and update result, plus direct process/window evidence that no console or PowerShell was used. No such acceptance test was performed in this checkpoint.
