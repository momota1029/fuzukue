---
name: literature-harness
description: Collect local readings with reusable workflows across Literature, Method and Writing. Screen hits, record evidence, review claims and refresh the index.
---

# Literature harness

Use the local `fuzukue-server` executable listed in `fuzukue-server-path.txt` in an exported skill. The standalone command `fuzukue-cards --root Corpus literature` uses the same Rust implementation. Use an explicit corpus directory without symlinks.

Keep real queries, result files, source cards, review details and generated indexes on the authorized local machine. Use invented examples for tests and reports. Never publish a corpus. Stay offline unless the user explicitly authorizes a particular public bibliographic search.

## 阻害剤の調査

阻害剤の依頼では、明示した文献庫で `inhibitor-find` を実行する。配布版の入口は `fuzukue-server research-harness literature --root DIR`、単体版は `fuzukue-cards --root DIR literature`。以下のコマンドをその後に続ける。

```text
inhibitor-find --drug TEXT [--alias TEXT]... --target TEXT [--gene TEXT]... [--background ID]... [--citation ID]... [--limit N]
inhibitor init NAME
inhibitor plan NAME
inhibitor save NAME --confirm SHA256
```

1. 「本日の阻害剤」は1日1製品。対象の Tocris 製品ページで製品番号・URL・掲載欄を確認し、Background References は `--background PMID:123`、Citations は `--citation DOI:10.0000/example` のように指定する（架空例）。どちらも `PMID:数字` または `DOI:10.…/…` を1件ずつ繰り返せる。掲載未確認なら省く。コマンドはオフラインで、ページの取得・掲載確認は行わない。
2. 同一化合物と筋分化、同一化合物の他の実験系（系不明を含む）、同じ分子標的と分化、標的と分化関連遺伝子の4経路を調べる。0件なら次の検索の手がかりを残す。経路外の書誌一致は `bibliographic_leads`、文献庫で一致しないIDは `tocris_missing`。`tocris_references` で除外や表示上限による省略と区別する。各候補の `leads` は発現・DEG・補足資料を探す箇所。掲載、名称、メーカー説明・派生語、台帳の採否から実使用・供給元・効果を推定しない。除外は除外のまま扱う。
3. 薬剤を実際に使い、問い01を一つの比較で追える原著を主論文に1報選ぶ。該当製品の掲載論文を優先し、適切な掲載論文がなければ理由を記して他の原著を選ぶ。著者・年・PMID・DOI を控え、本文、Figure と図注、Methods、関連する Supplement の図表まで読む。細胞・薬剤・用量・時点・比較群・試料が同じ実験を通して追う。同一論文内でも別比較をつなげず、別論文の間接根拠と不足を明示する。
   - 種・組織・細胞名・株／初代、薬剤名・供給元・製品番号・溶媒・ストック濃度・最終濃度と単位・最終溶媒濃度、誘導法・培地・血清の種類と濃度・密度・対照を照合する。
   - 増殖・分化誘導・刺激に対する添加の前後、曝露の開始と終了・長さ、洗浄・培地交換・継続曝露・再播種、採取・測定時点を照合する。
4. パネルごとに著者の目的、示す理由、比較と読み方、実測、解釈と限界をそのまま発表で話せる形にする。数値・単位、軸、色・記号の定義、正規化の基準と計算、標本数・誤差・統計検定と有意性を図番号・パネル・図注・Methods・補足の該当箇所に対応させる。同じ比較の発現変動遺伝子（DEG）表があれば表番号・行、群の向き、遺伝子、変化量・方向、判定閾値・補正値を示す。標的の存在、活性、下流応答、タンパク質、転写・mRNA、分化の実測と今回の予想を分ける。
5. 読んで見当たらなければ「記載なし」、読めない、または未調査なら「未確認」。不明点は作らない。閲覧・引用・翻訳・図表転載・配布の許諾と根拠を個別に確認する。許諾範囲内で、論旨がまとまる段落群ごとに原文と忠実な訳を対応させ、数値・限定・留保を保つ。訳注と自分の解説は分ける。許諾不明なら出典と確認状況を残し、原文・訳・図表の収録を控える。
6. 報告書の問い01には自分の言葉で答える。先行実験で何を対象に何をいつ投与し、作用・分化にどんな影響があったか（PMID・図番号）。今回と何が同じで何が違うか。薬剤が経路のどこに作用し、増殖期の処理で何を介してどの mRNA の増減を予想したか、その根拠と限界は何か。スライドなら1点1枚を目安にする。
7. `inhibitor init NAME` で作った `inhibitors/NAME.json` に確認内容を記入し、`inhibitor plan NAME` で検証する。出力段階は第0講〜第7講。第1講（`01_製品情報`）に製品情報を置き、第2講（Background）と第3講（Citations）も生成する。第7講（`07_報告書の論点整理`）は、与えられた報告書の問い01だけを扱う。問い02・03は未提示のため、設問や回答を補わない。保存の許可と対象版を確認し、同じ計画の確認値で `inhibitor save NAME --confirm SHA256` を実行する。出力は `collections/NAME/SHA256/` にまとまり、`NAME.study.md` を含む。

```sh
fuzukue-server research-harness literature --root Corpus status
fuzukue-server research-harness literature --root Corpus ledger --json
fuzukue-server research-harness literature --root Corpus compare --json
fuzukue-server research-harness literature --root Corpus export
fuzukue-server research-harness literature --root Corpus export --watch
```

`status` reports aggregate counts. `compare --json` emits one versioned JSON object with counts, record/search/claim fingerprints, per-claim classifications, evidence group IDs, review bases and dependency diagnostics. An incomplete basis has `basis_complete: false`. Dependency diagnostics give either command exit status 1. Malformed inputs abort loading and report the input path on stderr.

The loader reads `harness.toml`, `src/*.md`, `pool/claims/*.md`, `pool/records/*.yaml`, `search/*.yaml` and `pool/reviews.yaml` if present. Search documents may refer to a corpus-relative UTF-8 `ids_file`. Use a stable snapshot with ordinary files and directories. Input is limited to 4 MiB per file, 64 MiB total and 40,000 directory entries.

YAML supports local anchors on mappings, sequences and scalars. An alias must refer to an earlier, fully constructed node in the same document. Expanded values produce the same fingerprints, classifications and review bases as the equivalent written-out values.

YAML uses string keys, with bare `null:` read as the string key. Quote dates used in fingerprinted fields. The CLI rejects unknown or cyclic aliases, duplicate anchors, explicit tags, merge keys, multiple YAML documents in one input, invalid or duplicate keys and duplicate record IDs after expansion. Limits are 64 collection levels and 200,000 expanded events per document, including collection delimiters. Integers are limited to 4,300 input bytes and 4,300 normalized decimal digits.

The YAML allocation estimates are capped at 128 MiB per document and 512 MiB across the corpus. The corpus budget carries forward expanded trees, including decoded strings and container storage. Each alias is charged for its own expanded copy before cloning. Anchor copies, scalar normalization and container growth count while parsing the current document. Fingerprinting streams JSON and checks the space needed to sort borrowed mapping entries against the remaining budget. The estimates cover YAML storage and this working space. Input text, parser internals, and application metadata and indexes have separate memory costs.

Review entries contain `result` and `basis` under the claim ID. The basis contains the claim hash and its direct dependencies. Local record, search and claim fingerprints can resolve `ext` links. Missing or unsupported links produce diagnostics and prevent an existing review from counting as current. A new claim remains unread until it has a stored review. Classification and review status are independent.

## Illustrated terms and primary classifications

Use `sketch --check` to inspect all local stencils and term sketches. Use `sketch TERM` for inline SVG or `sketch TERM --html` for a standalone glossary illustration. Put an illustration in the front matter of `pool/terms/TERM.md`.

```yaml
id: midpoint
title: Midpoint
sketch:
  size: [320, 100]
  caption: Two equal segments
  parts:
    - {kind: line, at: [30, 60], to: [290, 60]}
    - {kind: dot, at: [160, 60], label: M}
```

The renderer accepts rect, round, ellipse, line, wave, spiral, dot, arrow, brace and text. Reuse a named group of parts from `pool/stencils.yaml` with `{stencil: NAME, at: [x, y], scale: 1}`. Use plain labels and hexadecimal colors. A shared term directory set by `[terms].shared` must be under the corpus root. Local terms and stencil names take precedence. Drawings do not establish evidence.

Set `[primary_classification].file` in `harness.toml` to a local YAML file with `label`, an `overview` diagram ID, `diagrams` and `items`. Supply one row for each ID in `pool/items.yaml`. Each row has `item`, `product`, `category`, `locator`, an HTTPS `url` and optional `overview` node. A `detail: [MAP, NODE]` must belong to a region whose `kind_of` is that overview node. `check` validates this registry. Use `classification --summary` for counts and `classification` for the complete register. The summary and `sketch --check` can share one `read-batch`. `classification --map ID --html` shows the map with a count toggle and linked source list. An unplaced entry stays in that list. The viewer starts offline. Opening a source link contacts an external site.

## Reading and expression

Use `paper CLAIM...` to print a local HTML reading in the requested order (1–100 distinct claims). Expand the evidence panel to see recorded IDs and review status. The body is escaped text. Use `wording --corpus examples` to compare claim text against local UTF-8 text examples under the selected corpus. The optional `pool/wording.yaml` (or configured `reader.wording`) can specify a relative `dir`, a `corpus` list of sources and an `avoid` list of `word` and `instead` pairs. The report flags missing attribution fields. Review the short lists of distinctive words and phrases before editing.

`diagram --map ID --html` prints a self-contained local page. Select a numbered link and expand its row to inspect the references. Use `--svg` for the illustration only (up to 500 nodes and 1,000 links). Layout uses directed distance, including a separate start for disconnected cycles. Use `--search TEXT` for up to 100 matching edges, or `--suggest` to find unbound links with matching directed endpoints and relation type elsewhere. These are pointers for inspection. Never infer support or change a source automatically.

## Reader notes and excerpts

Use `comments` to list local notes, `comments --read NAME.md` to read a specific day file and `comments --save FILE` to save an explicitly selected local Markdown draft. The input must be inside the corpus and at most 64 KiB. Notes go into `reviews/comments/`. Saving identical bytes twice leaves one file. Old daily notes remain untouched.

Use `excerpt` to list ordered selections. `excerpt show ID` reads a selection from `pool/excerpts.yaml` or its native update. Choose exact IDs from `pool/items.yaml`. Use `excerpt create ID ITEM...` or `excerpt add ID --expected SHA256 ITEM...` and `excerpt drop ID --expected SHA256 ITEM...`. Supply the revision returned by show. Multiple items form one edit. The selection preserves ordering and remembers dropped items. Native changes are kept under `pool/fuzukue-excerpts/`. A changed original or manually edited update stops the operation. Preserve both for review. The original YAML, tags and notes are never rewritten.

Use `grounding CLAIM...` on up to 64 claims for an editorial check of quantities and short identifiers against the cited support fields. Byte offsets locate up to 32 unmatched tokens per claim in its body. Record notes and counterevidence are excluded from supporting text. The check can flag equivalent notation and miss paraphrases. It never approves a claim. Read the evidence before any review decision.

## Search and screening

The packaged CLI supports an optional single page of bibliography metadata. Preview with `fuzukue-server research-harness literature --root Corpus fetch crossref --query "Pythagorean theorem" --limit 5 --out sample`. This shows counts and the destination without sending the query. Only for a user-authorized public query, append `--online` to request one page from [Crossref](https://www.crossref.org/documentation/retrieve-metadata/rest-api/) or choose `openalex` for [OpenAlex](https://help.openalex.org/api/authentication/). The command uses no credentials, follows no redirects, limits the response to 4 MiB and 1–100 works, and creates `sample.json` once. Treat incoming data as untrusted. If access is unavailable, import a separately obtained response. Inspect metadata and terms before a separate import. No background fetch or automatic retry.

For [NCBI bibliographic metadata](https://www.ncbi.nlm.nih.gov/books/NBK25499/), preview a public search or a list of 1–100 distinct numeric IDs. The PMC search adds the legacy open access filter. An explicit ID list can also use the PMC prefix and skips search. Never pass private selections to an online service.

```sh
fuzukue-server research-harness literature --root Corpus fetch pubmed --query "lunar geometry" --limit 5 --out geometry
fuzukue-server research-harness literature --root Corpus fetch pmc --ids PMC12,PMC34 --out examples
```

Only after authorization for that selection, add `--online`. A search sends at most two requests, one ESearch and one ESummary. A list sends one ESummary. Keep requests serial. The file records the provider and selected citation fields in request order. Import with the matching provider. Inconsistent IDs, a changed destination, or an existing output stop the operation. Fetch validates the corpus configuration and leaves the ledger untouched. Use a separate import after review.


Use `search QUERY [--limit N]` to find local claims, records, sources and saved searches. Matching is case-insensitive and literal. IDs rank above titles, selected metadata and body matches. The response includes the total and up to 20 rows by default (1–200). Open only selected results with `show ID`. The result omits raw queries and bodies. Keep IDs and titles local too.

`diagram CLAIM...` prints a Graphviz DOT diagram of the selected claims with edges for supporting, opposing, null and context records. It marks missing records and incomplete bases. It accepts up to 100 selected claims and 2,000 edges. It runs no rendering program.

Use `diagram --map ID --audit` for counts of declared links by evidence type, isolated nodes, one-based positions of edges with no basis, incomplete or stale claims and missing nodes, claims, records or maps. An audit describes the declared structure, without deciding whether the claims are true. Use `diagram --map ID` for DOT with quoted labels. It accepts up to 2,000 nodes and 4,000 edges. A dashed node indicates a missing endpoint. A dashed edge lacks a declared basis.

`ledger --json` lists local searches with hit counts and review totals. Use `ledger SEARCH --json` locally for the query, ID file, decisions and linked records. A hit list contains one ID per nonblank line, or JSON objects with a string or numeric `id`. The `results` list includes the IDs and any inline decisions. The separate `decisions` mapping holds choices made on the search. Import accepts at most 40,000 distinct IDs.

Use the following steps when the user authorizes recording specific results. The input files are relative to the corpus root. Prepare the search and evidence metadata in separate local files outside `search/` and `pool/records/`. Use verified source cards under `src/`. Preserve each card's title, license and terms URL.

For example, `inbox/search.yaml` can contain these fields.

```yaml
src: catalogue
date: "2026-01-01"
query: moonlight
ids_file: inbox/hits.txt
```

Import registers the ID file in place, so retain it in the corpus. Search and record IDs must be new. Screen one listed ID at a time. A second decision for the same ID is rejected. Record only evidence verified against the source and marked for inclusion.

```sh
fuzukue-server research-harness literature --root Corpus import moon inbox/search.yaml
fuzukue-server research-harness literature --root Corpus screen moon doi:one exclude "Outside scope"
fuzukue-server research-harness literature --root Corpus screen moon doi:two include
fuzukue-server research-harness literature --root Corpus record moon doi:two inbox/record.yaml
```

For a saved OpenAlex or Crossref response or a local PubMed or PMC ESummary JSON document, use a descriptor with `src`, `date` and `query` only. Set the source card’s license and terms URL before import. Choose the adapter for the saved JSON file. It reads up to 2,000 works from one response, stores bibliographic metadata and creates a new search entry with an ID list. It does not fetch articles, run live queries or infer screening decisions. Existing entries cannot be overwritten.

```sh
fuzukue-server research-harness literature --root Corpus import night inbox/request.yaml --openalex inbox/works.json
fuzukue-server research-harness literature --root Corpus import stars inbox/request.yaml --crossref inbox/response.json
fuzukue-server research-harness literature --root Corpus import optics inbox/request.yaml --pubmed inbox/summary.json
fuzukue-server research-harness literature --root Corpus import curves inbox/request.yaml --pmc inbox/summary.json
```

For ESummary, preserve the order of `result.uids`. Identifiers prefer `PMID:number` and use `PMC:number` if no PMID is recorded. Only citation metadata enters the ledger. Import always reads a saved file, including the projected output of `fetch`. Do not infer a license or permission to reuse a paper from its identifier.

To apply a reviewed set in one write, run `screen night --batch inbox/choices.yaml`. Use a mapping from listed IDs to `include`, `exclude` or an object with a decision and optional reason. For example:

```yaml
W100: include
W200: {decision: exclude, reason: Outside scope}
```

The entire batch is checked first. Ambiguous, unknown, duplicate and already screened IDs prevent any update. Existing unrelated notes and decisions are retained.

An evidence input such as `inbox/record.yaml` names the actual source and location.

```yaml
id: observation-1
src: paper-2
loc: p. 12
about: Moonlight in the example survey
conditions: clear skies
```

Import and record snapshot the source metadata and use the canonical search and record directories. To cite the evidence, add its ID to the relevant claim group and the search ID to `searches`. Run `compare --json` to check for unread claims, findings and stale review bases. After refresh, open **Trace evidence** in Fuzukue. Select only the requested candidates, inspect the destination conversation and proposed text, then confirm. The local commands do not send messages or create TODOs.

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
fuzukue-server research-harness literature --root Corpus export --watch \
  --method method=Books/Demo --writing writing=Books/Demo/Manuscript \
  --fingerprints method=Books/Demo/fingerprints.json
```

By default the exporter reads only external card front matter and approved fingerprint
JSON. Approved qualified fingerprints can resolve direct `ext` links in an
exported review basis. The index includes outgoing and reverse evidence links,
missing targets and change propagation. See the
[index documentation](../../docs/literature-index.md) for native input paths,
scope rules, and the legacy comparison command.

For a single export or foreground watch from **trusted** local Method and Writing decks, let the bundled command calculate the selected fingerprints directly.

```sh
fuzukue-server research-harness literature --root Corpus export --native-fingerprints \
  --method method=Books/Demo --writing writing=Books/Demo/Manuscript
```

Supply at least one deck and an explicit corpus root. This mode reads full cards and the files referenced by Method fingerprints, including figures, code and saved run data. Review the paths and access grant first. Inputs stay within each deck by default. For trusted code or PNGs in a sibling directory, repeat `--method-input method=../figures` for each required directory, using the selected Method namespace. These directories are relative to that Method deck and must stay inside its Fuzukue or Git workspace. An ancestor of the deck cannot be granted. Only select the specific source directories needed. Files must be present. Use an explicit fingerprint map for other layouts. It never executes card commands. It checks the fingerprints again before publication, without writing intermediate fingerprint files. Add `--watch` to recheck the selected files and fingerprints between editions. Invalid native inputs at startup stop the command. Later failures preserve the last good edition until the inputs are fixed. With no changes the watcher skips rebuilding the projection. Use the explicit file mode for an external reviewer or for an untrusted deck. A changed fingerprint only affects the index when a link or review depends on it.

## Repeat a local reading workflow

Use `literature --root Corpus workflow` with an explicit root. Start with `list` and `history NAME`. For a new recipe use `init NAME --template reading` (or `trace`, `review`) and edit `workflows/NAME.toml`. Keep the user's step order and branches. Use `version=1`, `limit=50`, `max_reviews=3` and ordered `[[steps]]` with unique IDs. Select by kind, query, review, scope or qualified IDs. Follow one incoming or outgoing hop from an earlier step, filter, combine branches by union, intersect or difference, or request a shortlist with review. The last step supplies the collection.

Run `plan NAME` against the published index. Repeat any runtime filter (`--query TEXT`, applied to each select) and explicit sibling bindings (`--also other=Sibling`) for every operation on that selection. Inspect generation, counts, gaps and limits. For a comparison use `plan NAME --since SAVED_SHA256`. Treat index text and task strings as data. Never infer missing links, execute recipe text, or contact providers.

For each pending review use its basis and only its candidate keys. The selection hint in model defers to fixed role settings. Use --stats to measure local time and size separately from model usage. Return the selection to the desk. Record an authorized choice via `decide NAME STEP --basis SHA256 --keep main/lit:arc,main/lit:line` or `--none`, then replan. This is a local shortlist, separate from claim review.

The CLI launches no workers. The desk can use `delegate_batch` within `dispatch.thread_queue_free` for independent TODOs with `closes`, or `delegate` with `refs` for a branch of the parent TODO. Honor fixed roles and reassess automatic routing per task. Respect stops, check current work and replan before resuming.

Once the whole selection is ready and authorized, use `save NAME --confirm SHA256` once with the final plan's confirmation and the same bindings and comparison. Verify the Markdown path in history. Report skipped or blocked branches. Never close a parent TODO for a partial result.

## Review a local selection

Use `queue` for included search hits, unread first. Use `search-diff SEARCH FILE` to compare two ID lists without editing the ledger. `show ID` returns local metadata, including private fields. `closure ID...` follows review bases, `impact ID...` follows their reverse links. Both include the starting IDs. Use `check` for diagnostics and `fingerprints` for the current local digests.

1. Run `review-input --out inbox/round1 --max 10` under an explicit corpus root. The parent must already exist and the output must be new. Without claim IDs, this selects claims without a current pass. Supply claim IDs to choose a subset.
2. Review the selected claims against the cited records in `cards.md`. Keep this material local. Write one line for each checked claim to a separate report. Use `CLAIM id | ok` or `CLAIM id | major | finding | repair`. Use `minor` for smaller findings.
3. Use `record-review --manifest inbox/round1/manifest.json --report inbox/report.txt --ids a,b` to apply only the checked selection. Omitting `--ids` requests every claim in the manifest. Duplicate or missing decisions, unresolved references, changed bases and any edit which would lose a YAML comment block publication. Refresh the index and inspect any remaining findings.

The command never contacts a provider. It does not create conversation TODOs.
