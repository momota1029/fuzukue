# Sequence 4 and 5 replay evidence (2026-12-08)

The native updater completed restoration and explicit same-SHA reapplication on isolated Windows and WSL installations. Windows used the retained sequence 3 binaries for `f43b85fac41c3a847491d6c15f697e01902aa17c`. WSL reproduced the outcome first with an archived substitute and then with a clean source rebuild of `f43b85fac41c3a847491d6c15f697e01902aa17c`. The explicit reapplication entry point was the native updater CLI. The [replay journal](release-b-seq4-seq5-replay-journal-2026-12-08.jsonl) records the native command output, exit codes, feed observations, and committed updater state at each step.

## Signed feed inputs

The staged roots are under `/home/momota1029/fuzukue-release-records/2026-12-08/native-091c9d1d5/`.

| Sequence | Staged root | Revision | Channel envelope SHA-256 |
| --- | --- | --- | --- |
| 4 | `dogfood-staged-seq-4` | `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5` | `f94d59120bcdb82b900450f1383d70a1b7df6dc23d38a95e165007e62b448b80` |
| 5 | `dogfood-staged-seq-5` | `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5` | `4cb0c8f65615a98f6d071498402d7e66e350e88b3f83db7087d2bae7e0343551` |

Both decoded envelopes reference release-manifest SHA-256 `10fd134080a02ac9082d84f78936704c18f87d7cabb65440333ece495159d4f5`. A byte-for-byte comparison of the archived release trees returned exit 0 at `2026-12-08T12:55:12Z`. Independent OpenSSL verification accepted both Ed25519 signatures. The verification also checked the signed manifest and the size and SHA-256 of all 13 listed files in each tree, including five Linux and eight Windows files. Each native replay used those same envelope and manifest hashes. For enrollment, the updater used the retained Windows rehearsal's public trust anchor in place. Its 32 bytes matched the fingerprint published in the [archived publication audit](/home/momota1029/fuzukue-release-records/2026-12-08/native-091c9d1d5/publication-audit/README.md), `ab5118ffcd6213555be743aa2c50d1f7f78f1756b4c37e63e91fb1dc75d6fd44`. On both platforms, `update init` accepted the original sequence 4 signature and verified the native artifacts. The original sequence 5 signature was accepted during explicit update.

## Replay observations

Times in the table are on 2026-12-08 in UTC (`Z`). They mark feed reads or committed state observations made by the replay controller. The journal captures the corresponding command start and completion times with explicit offsets.

| Observation | Windows, retained baseline | WSL, substitute baseline | WSL, source rebuild |
| --- | --- | --- | --- |
| Sequence 4 feed read after local atomic promotion | 13:03:48.741Z | 13:03:24.461Z | 13:18:14.379Z |
| Sequence 4 committed, all three roles at `091c9d1d5…` | 13:04:14.128Z | 13:03:25.155Z | 13:18:15.021Z |
| Restoration committed, sequence stayed 4 and held `091c9d1d5…` | 13:04:14.534Z | 13:03:25.172Z | 13:18:15.053Z |
| Sequence 4 feed read after restoration | 13:04:16.144Z | 13:03:25.178Z | 13:18:15.062Z |
| Sequence 5 feed read after local atomic promotion | 13:04:18.153Z | 13:03:25.188Z | 13:18:15.072Z |
| Automatic apply refused while held, sequence stayed 4 | 13:04:18.437Z | 13:03:25.198Z | 13:18:15.081Z |
| Explicit sequence 5 reapplication committed, all three roles at `091c9d1d5…` and hold cleared | 13:04:22.070Z | 13:03:25.363Z | 13:18:15.247Z |
| Sequence 5 feed read after reapplication | 13:04:23.446Z | 13:03:25.370Z | 13:18:15.256Z |

At sequence 4, an explicit retry of the held revision exited 1 with `the held revision requires a higher channel sequence`. After promoting sequence 5, automatic check returned `current` and automatic apply exited 1 with `this revision is held after manual rollback`. An explicit native apply with `FUZUKUE_UPDATE_EXPECT_SEQUENCE=5` exited 0 and cleared the hold. Native output recorded activation in Toryo, server, client order and restoration in client, server, Toryo order. The controller checked all three build IDs after restoration and reapplication, and removed the disposable installation roots.

## Baselines and evidence gaps

- **Windows sequence 3, `f43b85fac41c3a847491d6c15f697e01902aa17c`.** Recovered the installed component files from `C:\Users\momot\AppData\Local\Temp\Fuzukue-Updater-Rehearsal.4bx9gr9f\update-install\versions\<revision>`. The retained state identifies this cohort as the sole predecessor, with manifest digest `33a9191f5d91c16985b27cd7142bbac0977dd626d98a1b08fa114643c4feb4d6`. File hashes are in the journal.
- **WSL sequence 3, `f43b85fac41c3a847491d6c15f697e01902aa17c`.** The original native installation tree is missing. The owner confirmed that its rehearsal directory was removed and that no second archive or paired WSL fixture was known. The initial WSL replay used `6f65d0954564da7cfd7dc5a3157cfe4d09ab7f39` as its starting cohort. Its Linux artifact hashes were checked against its retained manifest, SHA-256 `b56b24d75557e2adab3076fe5879bd5e7a13ca0f704a46f6002fe884e3bf51e6`. The substitute was seeded as local installation state. The substitute's archived channel envelope was previously rejected and played no part in enrollment.
- **WSL source rebuild of sequence 3 revision `f43b85fac41c3a847491d6c15f697e01902aa17c`.** Built from a clean detached checkout outside the main worktree using the revision's native Linux release script, Rust 1.98.1, and the system linker (`ld.bfd`). The build manifest SHA-256 was `9dff854d3027ce073cd0b1e9c4e75a02d38d7efead8930be37e6400efb5acd69`. All five rebuilt Linux files matched that manifest. The rebuilt `toryo` SHA-256 was `598512240c6c61cc3ace3fff1c9f680e8ecf41ce20ca71e57bde6c9b4acbb7c3` and the rebuilt `toryo-server` SHA-256 was `fe9c10ff9297afc36d4b315a95db3fa92c904b91ccdf4b65d3cbd572e6a88b19`. Both reported the requested revision through `--build-id`. The journal records every rebuilt file hash and the restored and reapplied build IDs. These hashes identify the local rebuild. The original signed WSL baseline artifact remains unacquired.
- **Original signed sequence 3 feed, `f43b85fac41c3a847491d6c15f697e01902aa17c`.** Unacquired for either platform. Each replay reconstructed sequence 3 state around its available components after enrolling the disposable root with sequence 4. The reconstructed state started with an empty previous-version slot. The acquisition ledger was empty.

All updater feed, installation, and trust-anchor access was confined to retained archives and disposable roots. The detached checkout and its Cargo outputs were removed after the rebuild hashes and replay journal were saved.

## Historical chronology

The original sequence 4 publication transcript has a UTC timestamp of `2026-12-08T02:15:31Z`. The sequence 5 publication summary gives `2026-12-08T12:05+09:00`, while the reapplication summary gives `2026-12-08T12:00+09:00` and cites a Windows completion at `2026-12-08T02:59:02Z` (`11:59:02+09:00`). The archived publication audit also records feed file metadata during the `11:58:14+09:00` second. For sequences 4 and 5 at `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5`, the original feed-version history and complete historical updater journals remain unacquired. The order of those historical events remains unresolved. The table above records only the new replay. [Archived evidence audit](release-b-archived-evidence-audit-2026-12-08.md)
