---
name: lab-layout
description: Check the fuzukue lab workspace structure or migrate a labo-style or loose LaTeX/PDF project when the user asks to migrate from labo, move to lab, or check lab layout. Preview and get approval before copying.
---

# Lab layout and migration

Use this skill for requests such as 「labo から移して」. Read `command.md` beside the staged skill for the shell-quoted absolute path to the running server and the `tolab` subcommand. Use that command prefix even when `secretaire` is absent from PATH. The installed server includes the converter.

## Target

- The workspace is marked by `fuzukue.toml` and contains `research/<slug>/`, `papers/<slug>/`, and `books/<slug>/` decks as needed. Each deck has `deck.toml` with the appropriate kind. A paper or book declares the manuscript entry point with `[build].tex_root` and existing PDFs in `outputs`, normally `build/<stem>.pdf`. The directory arrangement of chapters and other manuscript dependencies is free. Do not require a `source/` directory for existing projects.
- References are shared at workspace-level `references/`. The application owns workspace `.fuzukue/`, including inbox and records. `tolab` writes the layout version `1` to `.fuzukue/layout-version` and adds `.fuzukue/` to `.gitignore`. Never place or migrate app records to another workspace path. Personal memos and diary belong under the user's home `~/.fuzukue/`, not in the workspace; do not move or inspect them as part of migration.
- Cards are optional. If used, use `cards/<kind>/<id>/card.md` with accompanying TeX and `structure.yaml` when needed for card assembly. Writing rules belong in `AGENTS.md` only when needed. Never create `CLAUDE.md`.
- Check actual `deck.toml`, output existence, and source entry points; distinguish missing optional items from defects. Check whether references are shared and records ignored, and whether dependencies escape the manuscript. Never assume an existing PDF has SyncTeX or that a build succeeds.

## Migration mode

1. Identify source and a new destination outside it. Do not modify the source, including its skills and settings. Do not read recorded conversation data or home state. Use the command prefix from `command.md` with the quoted source and destination as separate arguments. Run without `--apply`.
2. Present a read-only dry-run table with columns action, source, destination, and reason/status. Include every copy, generated file, unresolved candidate, unmapped item and skill mapping from the output. Preserve its plan ID and both absolute paths. Explain that the original remains authoritative, builds and SyncTeX are unverified, and unmapped files remain in place. Ask for explicit approval of this exact plan; wait for the answer. A request to migrate alone is not approval of an unseen plan.
3. After approval, run the same command with `--apply --plan <plan-id>` appended. If the plan changed or the destination exists with different content, stop and show a fresh preview; never infer renewed approval. Do not execute old project scripts.
4. Report three groups: moved (actually copied), not moved, needs attention. Read `tolab-manifest.json`, verify the output paths and hashes, and distinguish detected PDFs from successfully rendered PDFs or successful builds. Confirm that book-harness and reading-proof-review map to fuzukue versions with behavioral differences and narrower coverage; other old skills are manual. Do not transfer old skill contents or claim semantic equivalence from a name alone.
5. For undo, use the manifest and verify every recorded hash. If the destination has edits or extra files, do not delete it; ask the user how to preserve them. Otherwise removal of the newly created workspace restores the prior state without touching the original. Never delete a source.
