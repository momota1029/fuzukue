---
name: literature-harness
description: Inspect classification and review status, compare fingerprints, and export or refresh a local Fuzukue literature index.
---

# Literature harness

Run the installed `fuzukue-cards` binary from the workspace containing the corpus. Use a relative corpus root, or omit `--root` when already in the corpus.

```sh
fuzukue-cards --root Corpus literature status
fuzukue-cards --root Corpus literature compare --json
fuzukue-cards --root Corpus literature export
fuzukue-cards --root Corpus literature export --watch
```

`status` reports aggregate counts. `compare --json` emits one versioned JSON object with counts, record/search/claim fingerprints, per-claim classifications, evidence group IDs, review bases and dependency diagnostics. An incomplete basis has `basis_complete: false`. Dependency diagnostics give either command exit status 1. Malformed inputs abort loading and report the input path on stderr.

The loader reads `harness.toml`, `src/*.md`, `pool/claims/*.md`, `pool/records/*.yaml`, `search/*.yaml` and `pool/reviews.yaml` if present. Search documents may refer to a corpus-relative UTF-8 `ids_file`. Use a stable snapshot with ordinary files and directories. Input is limited to 4 MiB per file, 64 MiB total and 40,000 directory entries.

YAML supports local anchors on mappings, sequences and scalars. An alias must refer to an earlier, fully constructed node in the same document. Expanded values produce the same fingerprints, classifications and review bases as the equivalent written-out values.

YAML uses string keys, with bare `null:` read as the string key. Quote dates used in fingerprinted fields. The CLI rejects unknown or cyclic aliases, duplicate anchors, explicit tags, merge keys, multiple YAML documents in one input, invalid or duplicate keys and duplicate record IDs after expansion. Limits are 64 collection levels and 200,000 expanded events per document, including collection delimiters. Integers are limited to 4,300 input bytes and 4,300 normalized decimal digits.

The YAML allocation estimates are capped at 128 MiB per document and 512 MiB across the corpus. The corpus budget carries forward expanded trees, including decoded strings and container storage. Each alias is charged for its own expanded copy before cloning. Anchor copies, scalar normalization and container growth count while parsing the current document. Fingerprinting streams JSON and checks the space needed to sort borrowed mapping entries against the remaining budget. The estimates cover YAML storage and this working space. Input text, parser internals, and application metadata and indexes have separate memory costs.

Review entries contain `result` and `basis` under the claim ID. The basis contains the claim hash and its direct dependencies. Local record, search and claim fingerprints can resolve `ext` links. Missing or unsupported links produce diagnostics and prevent an existing review from counting as current. A new claim remains unread until it has a stored review. Classification and review status are independent.

## Fuzukue index

`export` builds a v1 manifest and generation beside the corpus. Open the
`Corpus.fuzukue-literature.json` entry in Fuzukue Files. Use **Refresh** or
reopen the tab after a new edition is published. The foreground watcher
requires an explicit `--root` and checks the selected inputs every two seconds.
A failed refresh preserves the last published edition. Treat generation files
as immutable and keep them local.

Supply cross-corpus bindings explicitly, with paths relative to the literature
corpus's parent directory.

```sh
fuzukue-cards --root Corpus literature export --watch \
  --method method=Books/Demo --writing writing=Books/Demo/Manuscript \
  --fingerprints method=Books/Demo/fingerprints.json
```

The exporter reads only external card front matter and approved fingerprint
JSON. Approved qualified fingerprints can resolve direct `ext` links in an
exported review basis. The index includes outgoing and reverse evidence links,
missing targets and change propagation. See the
[index documentation](../../docs/literature-index.md) for native input paths,
scope rules, and the legacy comparison command.
