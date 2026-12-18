# Textbook comparison with synthetic fixtures

This offline test exercises [textbook authoring](research-desk.md#write-a-textbook). Sol and Luna label two deliberately faulty scripts. There are no providers, credentials, real documents or measured model results. The test does not change role defaults.

## Run

Use a Linux desktop build environment with the dependencies in [headless.md](headless.md). From the repository root run the following with a fresh output directory.

```sh
bash scripts/test-textbook.sh /tmp/tides-a tides-v1
bash scripts/test-textbook.sh /tmp/tides-b tides-v1
cmp /tmp/tides-a/review.json /tmp/tides-b/review.json
cmp /tmp/tides-a/operator.json /tmp/tides-b/operator.json
```

With no arguments the script makes a fresh directory under the worker target and uses the seed `tides-v1`. Use a private seed for a new blinded session. The script also runs the focused client, course and localization tests. Files are created exclusively. Reuse of a populated output path fails.

Give reviewers only `review.json`. It contains the common brief, approved lines, rubric and four anonymous outlines with their drafts. Keep `operator.json`, the seed, the scripts and the scoring rules away from reviewers until they finish. The operator file contains the assignment key, recorded inputs, limits, usage and scores. Blinding relies on separating the files. The operator can see the mapping.

## Conditions and scoring

The fixture ranks a saved synthetic gauge record with 10,000 irrelevant lines. Each of the four ordered planner/writer combinations receives the same initial material and budget. One outline connects 1.1 Dawn to 1.2 Evening and 2.1 Rise. The harness parses the planner JSON and uses the client’s actual section context, draft, submission and review code. A synthetic checkpoint accepts each section so the next one sees its upstream text, including injected errors. Production acceptance remains manual.

Each trial permits one planner output and three writer outputs. Each scripted call has a 12 KiB JSON input limit and an 8 KiB UTF-8 output limit. The input meter counts the textbook payload, excluding the worker transport envelope. Going over budget fails the fixture. Sorting by the SHA-256 of the seed and pairing assigns anonymous candidate numbers deterministically.

| Measure | Fixture rule |
| --- | --- |
| Factual errors | One per single-line answer that differs from the expected observation or rise. |
| Citation errors | One per answer whose marker differs from the expected line in the approved edition, even if another marker resolves. |
| Sequencing errors | Count prerequisites absent from prior knowledge and accepted ancestors. |
| Consistency errors | Count duplicate claims, notation drift and conflicting assignments. One line can trigger more than one finding. |
| Cost | Record actual input and output bytes. Synthetic units equal input bytes plus twice output bytes. There are no token counts or monetary charges to infer from this run. |
| Human repair | Optional elapsed seconds for all three sections of a candidate. Missing is null. Zero is an explicit observation. |

The scripts plant an omitted introduction, a wrong value and a misplaced citation. The test asserts the resulting counts, budget enforcement, repeatability, label removal and the distinction between zero and missing repair time. These assertions only test the harness.

## Add actual repair times

If a reviewer timed corrections, save a separate JSON file with the SHA-256 of the original `review.json` bytes and the elapsed whole seconds keyed by blind ID. Omit untimed candidates. The shape below illustrates the fields only.

```json
{"review_sha256":"<digest of review.json>","seconds":{"C2":125}}
```

Run `bash scripts/test-textbook.sh /tmp/tides-scored tides-v1 /path/to/times.json` with the original seed. A different review digest or an unknown candidate ID fails. The reviewer file remains unchanged. The new operator file includes the recorded seconds.
