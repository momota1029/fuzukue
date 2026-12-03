# Two-job launcher storage baseline

Status: **not run**. Toryo does not yet exist. The worker preparing this protocol could not invoke `delegate`, `codex_run`, `job_status`, or `list_jobs` under its tool policy. This document is a workload and evidence protocol, not a measurement of the current launcher. Run it through the current normal job launcher; later run the identical workload through toryo's normal entry point. A direct `codex exec` run, if made, must be labelled separately and must not be represented as launcher evidence.

## Workload

Use a fresh, dedicated Git repository, with a single tracked file `isolation.txt` containing `base` followed by a newline. Commit it with fixed author and committer identities and timestamps, and record the full commit ID, Git version, filesystem, launcher/server build, Codex version and model. No network, build, dependency fetch, credential changes, or existing checkout modifications are part of the workload. Record the launcher settings, especially concurrency limits, isolation and cleanup settings. Use the same fixture and settings for comparisons. The front desk should create the fixture in a new disposable directory it controls; do not prune existing worktrees or delete unrelated paths.

Submit both jobs to the normal launcher without waiting for the first to finish. Configure each as an isolated Codex job based on the same fixture commit. Give both the same touched path `isolation.txt`; record if scheduling rules prevent overlap. Use these exact prompts, substituting only the job letter:

> In your isolated checkout, replace the entire contents of `isolation.txt` with exactly `job-A` followed by one newline. Do not edit other files or commit. After writing, wait 45 seconds, then report the file contents and your checkout path.

> In your isolated checkout, replace the entire contents of `isolation.txt` with exactly `job-B` followed by one newline. Do not edit other files or commit. After writing, wait 45 seconds, then report the file contents and your checkout path.

Capture enqueue, actual start, edit, completion, and cleanup timestamps and job IDs from launcher records, and preserve the raw logs. Verify that both active intervals overlap; the 45-second wait alone does not prove concurrency. If they do not overlap, report the scheduling reason and do not claim concurrent isolation.

While both jobs are active after their edits, independently read each checkout's `isolation.txt`, Git status and diff, and the original fixture file and status. Expected contents are `job-A`, `job-B`, and `base` respectively. Capture paths, outputs and timestamps. Repeat after either finishes if the checkouts still exist. Record whether the launcher preserves or removes edits, checkouts, registrations and temporary directories on success and on any failure; do not assume cleanup or forcibly clean them before measuring. Record the observed cleanup time and residual paths. Preserve evidence outside the directories being cleaned.

## Disk accounting and sampling

Before launch identify and record every relevant storage root: fixture/source, shared Git object database, launcher state and logs, and each per-job checkout and temporary directory. Record which paths share a filesystem, devices, hard links, reflinks, or Git alternates. Use allocated bytes (`du -s -B1`) and apparent bytes (`du -s -B1 --apparent-size`) for each identified root at baseline, at both jobs active, after each job exits, and after launcher cleanup. A combined `du -s -B1` over all non-overlapping roots in one invocation deduplicates hard links across those roots; individual totals can count them more than once. State the treatment of shared files and avoid adding overlapping directory totals. Reflink extents and unrelated activity make `du` and filesystem-free-space deltas imperfect estimates of physical allocation; identify the filesystem and report that limitation. Measure log and evidence storage separately, or include it consistently in both runs.

For sampled peak allocated bytes, start before enqueue and sample the same complete, non-overlapping roots at a fixed interval (suggest 1 second) until cleanup is complete, logging UTC timestamps, missing paths and command errors. Retain every sample and report the maximum as a **sampled lower bound**, with interval and coverage, not an exact instantaneous peak. Include creation and deletion intervals and any temporary roots outside the main tree. Report baseline and peak for the combined roots and per-job roots, and shared storage separately. If paths are not observable, mark that component unknown rather than zero. As an example, for known disjoint roots on GNU/Linux, an operator can take timestamped allocated and apparent snapshots with:

```sh
date -u +%FT%T.%NZ
du -s -B1 -- "$FIXTURE" "$SHARED" "$JOB_A" "$JOB_B"
du -s -B1 --apparent-size -- "$FIXTURE" "$SHARED" "$JOB_A" "$JOB_B"
du -s -c -B1 -- "$FIXTURE" "$SHARED" "$JOB_A" "$JOB_B"
```

Set each variable to an independently identified non-overlapping path. Missing paths before creation or after cleanup must be recorded rather than silently omitted; if the common Git directory is nested under the fixture, exclude it from the separate shared argument and report it separately without adding it twice. Store timestamps and raw command output in a run-specific evidence directory outside the measured roots. Preserve launcher metadata, final diffs, exit statuses and cleanup observations alongside the samples. Do not record credentials or environment dumps.

## Available observation, 2026-12-04

The preparing worker was running against repository HEAD `929e42314f6ab12bf47b02c343b0bd1f9328003f`; installed server build reported `985a873b676aac17f083fe0f8fc0246ce8c4204a`. A single read-only `du -s -B1 "$TMPDIR"` returned **4096 allocated bytes** for its own scratch directory before this document was written. This is one instant of scratch usage, not a checkout size, total per-job footprint, peak, cleanup measurement, or a two-job baseline. Listing other worker state was denied; no inference about its size is warranted. The front desk has the job-status and audit tools needed to inspect permitted job records.
