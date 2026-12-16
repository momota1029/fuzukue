# The method harness: cards, checks and the reader

The method harness keeps a paper as cards for claims, code steps, figures, runs and the
connections in each reading route. It uses the ideas of `book-harness` (a shared pool, routes,
fingerprints, STALE). The native reader opens the declared route and its evidence, or assembles
a paper-order edition with appendices when the project declares a translation manifest.

Use `fuzukue-server research-harness method --root DIR` for these commands. Run
`fuzukue-server research-harness method --help` for the command list.

```text
init
check [--route R] [--info]
status [--route R]
anchor ID [--to X Y] [--all]
set-status ID STATUS
run RUN-ID [--preview | --approved-plan SHA256]
html --route R [--name N] [--out PATH]
reader --route R [--out DIR | --plan-pins | --pin-new SHA256] [--figure-root DIR ...]
textbook --route R [--prerequisites | --blind STEP [--after STEP] | --trace STEP | --plan-pins | --pin-new SHA256] [--figure-root DIR ...]
textbook --route R --lecture [--plan-pins | --pin-new SHA256] [--figure-root DIR ...]
excerpt --route R --target QUERY (--suggest | --plan | --reader PLAN_ID | --bundle PLAN_ID) [--mode MODE] [--max-cards N] [--with-sources] [--check] [--compare-output RUN=FILE]
excerpt --route R --catalog TEXTBOOK_PIN EDITION... [--check]
rounds --job DIR [--next [--assist locate|compare] | --start PDF [--meter FILE] | --plan-file FILE | --accept RECEIPT] [--confirm SHA256]
list [--kind KIND] [--route R]
search QUERY [--kind KIND]
show ID...
closure ID...
impact ID...
graph [--route R]
new KIND ID --title T [--area A] [--route R] [--decision reuse|variant:<id>|new] [--reason REASON]
fingerprints
```

Set `project` to the harness root.

```sh
m() { fuzukue-server research-harness method --root "$project" "$@"; }
m status --route R
m reader --route R
```

Project layout: `pool/<area>/` (facts), `src/` (sources), `route/<slug>/` (route files, connective
cards and source maps), `runs/` (run records), `harness.toml`.

The reader uses local inputs and saved run records. The separate `run` command
executes the selected run card. Inspect its source, working directory and inputs
before invoking it. Keep generated pages with the local research materials.

## Preview and approve one run

`m run "$run_id" --preview` prints JSON with `id`, `argv`, `cwd` and `token`. It executes no project commands and changes no run record. Check the selected card, command arguments, executable, working directory, declared input files and any existing `runs/$run_id.json`. List all relevant scripts and data under `files`. The preview cannot discover undeclared dependencies or predict the effects of arbitrary code.

After the user approves the exact plan, use `m run "$run_id" --approved-plan "$token"`. The command rechecks the plan before execution. Changed inputs or a replaced run record invalidate that preview. If the record changes during execution, the other record is preserved. Check the result before retrying, since the command may already have run. Reopen the reader to see the new record and revisit stale evidence. The legacy unflagged `run RUN-ID` executes immediately and does not verify a preview.

## Read an existing route

With `[reader].translation` absent, `m reader --route R` writes the route-only edition
under `out/R-route-only`. Read `index.html` in the declared section and item order.
Included routes appear in their listed order before the route that includes them.
`code.html` contains the linked cards and evidence. Maps and findings carry their
card paths, recorded source locations and available proof and code details. Saved run
states describe record freshness. Translation and paper coverage require the full edition below.

Figure cards use `image` paths relative to the method harness root. By default these
paths must stay inside the harness. To permit PNGs in specific sibling directories
for a route-only reader or rendered textbook, repeat `--figure-root DIR` for each directory.

```sh
m reader --route R --figure-root ../figures --figure-root ../../../plots
m textbook --route R --figure-root ../figures --plan-pins
```

Pass an existing directory relative to the method root, or an absolute directory
inside the same local workspace. The workspace is the nearest ancestor (including
the method root) with `fuzukue.toml`, or the nearest ancestor with `.git` when there
is no Fuzukue marker. Without either marker, the method root is the boundary.
Each flag permits PNGs in that directory and its descendants. A workspace marker
alone grants no figure access. Card paths must be relative, with every component
inside the workspace and free of symlinks. The reader checks paths across the
harness and opens image files only for cards reachable from the selected route.

The route-only reader accepts regular files up to 16 MiB, with dimensions up to
8192 pixels on either side and 16,777,216 pixels total. Sibling images must be
static PNGs with a `.png` extension. A missing permitted image is shown as
unavailable. A selected PNG with invalid data aborts the build before publication.
The reader uses saved run records and writes its generated pages and assets under
`out/`. Figure grants apply to this edition only.

## Build the source-ordered reader

Set the outline under `[reader]` in `harness.toml`:

```toml
[reader]
translation = "translation.yaml"
appendices = true
paragraph_ledger = "paragraphs.yaml"
```

`translation.yaml` lists `id`, `title` and `file` for each section and subsection
in source order. Keep IDs as strings, for example `"1.2"`. Each file is a local
balanced HTML fragment relative to the outline, with top-level `<p>` elements for the
paragraphs. Use pre-rendered MathML for equations. Run `m reader
--route R` to validate the locators and paragraph ledger and create `index.html`
(the reading and appendices), `faithful.html` (the translation) and `code.html`
(the route's code and referenced evidence cards) under `out/R-reader`.
Use `--out DIR` to choose a destination. The reader publishes the complete edition
together. On Linux and macOS, it can replace its own previously generated edition
if the files still match its manifest. Use a fresh directory for a legacy edition,
a directory containing other files, or a platform without atomic replacement.

The reader reports unsupported features and unsafe paths. In the full edition, cards,
translation and figure inputs stay within the method root. Source files, code and registered proof
decks can also use sibling paths inside the detected Fuzukue workspace. Local
raster formats are PNG, JPEG, GIF and WebP. Translation fragments accept safe
links and static markup. Card TeX displays as escaped source, with a diagnostic.

Use a list of arguments for a run card's `command`. Existing quoted argument
strings also work. For pipelines or shell constructs, use a checked local script
as the command's entry point.

## Cards

Facts (`pool/<area>/`): `claim` (`form: notation|convention|…`), `step` (a code step; another language
is `variant_of`), `figure` (`page` required), `term`, `api`, `run`. Connective cards
(`route/<slug>/card/`, per route, no facts): `ask`, `bridge`, `preview`, `recap`, `entrance`.
Ledgers: `source` (`src/`; `code_root`, `sha256`), `map`, `finding`. Common front matter:
`id kind title status origin requires references sources relations anchors`, with
`origin = original | ai-written | ai-standin | reader`.

A figure card may carry `image` (a PNG under the project) and `alt`; the PNG is embedded in the
generated HTML (rendering figure cards needs Pillow). Rendering linked book cards needs Pandoc on
`PATH` to convert their Markdown and mathematics to HTML and MathML. When a source card's `file` is a local PDF and a card's `sources` entry has
`pdf_page` (counted in the file), the page is linked; `loc` holds the reader-facing locator.

## Status ladder and staleness

`stated` (copied) → `traced` (matched with the source) → `reproduced` (run) → `checked`
(independently confirmed). `reproduced` and above need `evidence` (run cards) with a valid record.
A step stores the fingerprint of its code lines (`code.fp`): a change gives `CODE-CHANGED`, cards
anchored to the step become `STALE`, and its run records `STALE-RUN`. A run's fingerprint includes
its record (exit code, output fingerprint, file fingerprints, whether the record still matches the
code), so rerunning with a different result makes citing text `STALE`. `anchor` and `run` clear them.

## Routes

`route/<slug>/route.yaml`: `order: strict | free`, `includes`, `sections[].items` (an id or
`{card, show: gist|full}`). In a `strict` route a prerequisite placed later is `FORWARD` (error); in a
`free` route (code order and the like) it is `FORWARD-OK` (`--info` lists them). The route HTML
switches between overview, reading and full views and carries the shared comment layer.

## Source passages

A `map` card may carry `passages`: each has a stable `id`, `at` (the section and one of
`heading: true`, `paragraph`, `equation`, or `algorithm` with `step`), a `summary`, `links` to
figures, mathematics, code, runs, claims, book cards and open sources, and `reading`, the order in
which they are read: `{text: …}` and `{ref: key}` (`{ref: key, part: code}` for the code part of a
mathematical card). Paragraphs are counted from 1 over the top-level paragraphs of the translation.
Figures carry panels and crops, code links carry `line` and `through`, and local cards are anchored
in `anchors`. Mathematics uses `namespace:fact-id` of a `writing-harness` registered under
`[writing_harnesses]`, with that harness's fingerprints. `source_note` records an error or remark on
the source text; `probe` holds a hand calculation for the reader. After rereading a correspondence,
`anchor MAP-ID` records the fingerprints.

`[reader]` options in `harness.toml`: `inline_figures`, `ordered_reading`, `structured_facts`
(`## Setup`, `## Proof`, `## In code` with `reader_code` on writing-harness facts), `fold_evidence`,
`code_proofs`, `source_regions`, `claim_readings`,
`require_code_walkthroughs`, `appendices`, `require_points`, `require_realizations`,
`max_main_per_section` (default 2), `require_lineage`, `paragraph_ledger`.

## Statements of each passage

`[reader].claim_readings` names a YAML file mapping each passage ID to its statements. Each has `id`,
`kind`, `title`, `statement` and `reason`; `requires` lists earlier statements of the passage and
`basis` the keys of its links; unfinished justification is `status: open` with the remaining work in
`reason`. Kinds:

- `definition`, `math`: textbook statements with a closed formula in `formula` and a `point`.
- `cost`: a complexity statement. `model` states what counts as a step, the input sizes, the algorithm
  and whether the bound is upper, lower or tight. When the source states a cost without fixing the
  algorithm, split it by algorithm and separate what holds for the method itself.
- `observation`: what a figure or run shows, with the figure or run in `basis`.
- `cited`: a statement whose support is cited work rather than a proof here; needs `origin`.
- `code`: what lines of code do, with the code link in `basis`.

`point` is one or two sentences that read as the outline of the proof (for a definition, its role).
`main: true` marks the key statements of a section (checked `definition` or `math` only, at most
`max_main_per_section`); they appear numbered in the main text.

### Origin: comparing the source with the original work

Any statement may carry `origin`: `{src: source card or cite: bibliographic text, loc, pdf_page,
relation, note, substitute}`. `relation` is `agrees`, `hypotheses` (agrees once hypotheses are added),
`stronger` (the source says more than the original), `weaker`, `differs` or `unchecked`; any relation
other than `agrees` and `unchecked` needs a `note`. When the original is paywalled or the source gives
no citation, use an openly accessible substitute that states the result and cites the original (a
survey, a later paper, the library's code) as `src`, and write in `substitute` why it replaces the
original; the pages mark it as a substitute. Only when no substitute exists, use `unchecked` and keep
the statement `open`. Errors in the source's own text go to the passage's `source_note`.

### Statements in textbook form

`statement` is the text the reader sees: sets and map types, ranges of variables, hypotheses and
conclusion in one piece; quantifiers may be written in words; central equations displayed. `reason`
holds the proof. `definition`, `math` and `code` statements also carry the closed formula `formula`,
which the harness checks for notation and variable scope:

```yaml
statement: >-
  Let $a,b\in\mathbb R$ with $a\le b$. Then
  $\{x\in\mathbb R:x\le a\}\subseteq\{x\in\mathbb R:x\le b\}$.
formula: 'a:\mathbb{R}; b:\mathbb{R} :: @a\le @b\implies \setof{x}{\mathbb{R}}{@x\le @a}\subseteq\setof{y}{\mathbb{R}}{@y\le @b}'
```

Before ` :: ` come the outer universal bindings `name:set` separated by semicolons (`X:*` for an
arbitrary set); variables are referred to as `@name`. Inner bindings: `\all{n}{S}{P}`, `\some`,
`\one`, `\setof{n}{S}{cond}`, `\sumover`, `\limto`, `\fn`; operators `\op{rank}`, predicates
`\pred{Open}`. Whether the formula matches the statement is checked by reading.

## Code walkthroughs

A code link may carry a `walkthrough`, read in execution order:

```yaml
role: code
card: step-toy-square
key: square
line: 2
through: 3
text: Returns the square.
walkthrough:
  claim: multiply-entry          # a kind: code statement of the passage; its basis contains this key
  bridge: If $x$ is a real number, the returned product is $x^2$.
  math: [square-nonnegative]     # kind: math statements in dependency order
  realization:
  - math: the square $x^2$
    code: line 2, \texttt{x * x}
    kind: equality               # equality | approximation (needs error) | numerical | choice
    holds: \texttt{x} holds a finite real number.
    outside: rounding.
```

`bridge` proves that what the lines do becomes the mathematical object or hypothesis used by the
statement. `realization` is the table between theorem and computation; it is part of the
walkthrough's fingerprint, so a change gives `STALE-PASSAGE`. `require_code_walkthroughs` and
`require_realizations` make them mandatory.

## Lineage of code cards

A step card carries `lineage`; `require_lineage` makes it mandatory for code used in walkthroughs:

```yaml
lineage:
  proposal: {src: src-primary, loc: "§7, eq. (7.18)", pdf_page: 13}   # the work that proposed the step
  intent: "Why the proposers chose this step, paraphrased from that passage."
  code: ai              # author | library | reader | ai
  follows: "The implementation followed (optional)."
  differences: "Departures from the proposal: defaults, omitted steps, regularization, stopping rules."
  status: checked       # open when the proposers' words have not been checked
  substitute: "Why a substitute replaces a paywalled or missing original (optional)."
```

The lineage is not part of any fingerprint. The reader shows it at the head of each code card in
Appendix B and tables it by proposing source in Appendix D.

## Main text and appendices

With `[reader].appendices = true` the reader follows the order of a method paper, with the section
order taken from the `structure.yaml` of the registered writing harness. Each source section or
subsection folds under its heading, nothing deeper; the main text starts open, the appendices closed,
and a link opens its target's section. Each long text lives in one place, other pages carry a short
guide and a link:

| Content | Place | Guide elsewhere |
| --- | --- | --- |
| Key statements with their point | Main text | "proof outline in the main text, Proposition 4.7" at the head of the Appendix A item |
| Proofs | Appendix A | the proof outline (`point`) and the number |
| Computation and code | Appendix B | the code flow (the titles of the Appendix B steps in order) |

- Main text: the translation with figures in place and the `main: true` statements after their
  paragraph or equation, numbered by chapter in text order (`PassageViews.set_text_order`), each with
  its proof outline and the passage's code flow. Algorithm steps get "▷ Proposition 4.3 · B.10.1".
- Appendix A (`proofs_sections`): per passage, its code flow, the reading (figures, book cards, open
  sources, mathematical cards, step numbers) and all its statements, numbered (main ones keep their
  number; others are Lemma A.n), each with a lead, the statement, premises, proof, origin and where it
  is used.
- Appendix B (`methods_sections`): per source section, each code card used there (B.k) and its steps
  (B.k.j): proof outlines of the statements used, the code claim, the correspondence table, the
  bridge, alternative derivations and the code. `outside_theory` lists every row that is not an
  equality.
- `relink` sends in-text links (`\href{#…}`) to the page that now holds the target;
  `lineage_table`, `origins_html` and `coverage_html` render the Appendix D tables.

## Paragraph coverage

`[reader].paragraph_ledger` names a YAML file; the build then checks every paragraph of the
translation. A paragraph is read in a passage (`at.paragraph`, or `at.equation` for the paragraph
holding the equation) or recorded in the ledger; figure and caption positions are skipped.

```yaml
"4.2.1":
  2: {none: "Heading of the algorithm.", fp: 6ebf0a44}
  1: {passage: toy-estimate, fp: deaf176c}
```

`none` gives the reason the paragraph holds no claim; `passage` names the passage that handles its
claim. `fp` is the fingerprint of the paragraph text, so a changed translation reopens it. A ledger
entry for a paragraph that has a passage, or for a missing paragraph, is an error.
The full edition validates paragraph coverage against the translation. A route-only reader
displays the recorded reasons, fingerprints and links to included passages. Without a translation
it cannot check the fingerprints or certify that every paragraph was covered.

## Reverse staleness

`m fingerprints` prints the current fingerprint of every card. A writing harness lists cited code,
runs and figures under `evidence: [ns:id]` and registers
`[evidence.ns] method_root = "<project>"`,
so that its prose becomes `STALE` when the cited code or result changes (see the writing-harness
`references/cards.md`).

## Book cards and open sources

Search fuzukue's book decks for a matching definition or result. Register
`[book_harnesses.<ns>]` with `root`, a path to the owning fuzukue deck relative
to the workspace. Put `role: book`, `card: <ns>:<card-id>`, `key` and `text` in the
passage and run `anchor MAP-ID` to record its `version: sha256:…`. The reader
shows the statement and proof from the native card graph at the point of use.
A change to that card, its selected proof or a local prerequisite gives `STALE-PASSAGE`. For a source
checkout, set `FUZUKUE_SERVER_BIN` to the built executable or put it on PATH.

New sources are adopted only when the text can be opened at the official host and the terms fit the
use. Paywalled, private, login-gated or unclear sources are not taken in. An open source is a local
`source` card with `access: open`, `edition`, `url`, `license`, `license_url` and `checked`, linked
with `role: source` and `loc`. Original PDFs, OCR and page images stay in local storage outside every
Git.

## Source facsimiles per section

`[reader].source_regions` names a JSON file: `source` (the source card), `sha256` of the local PDF,
and `sections` mapping each section ID to regions `[PDF page, left, top, right, bottom]` in PDF points
from the top left, in reading order. Use physical page numbers starting at 1 and keep continuations
on the same or later pages. Section IDs are dotted numbers or lowercase words like `abstract`.
The manifest and source card must pin the same SHA-256 as the PDF. Resolve the source card's
`file` relative to the method root, inside the local workspace, without symlinks. Keep the
manifest inside the method root.

The full edition checks the section set against the translation and the first page against
each recorded `pdf_page`. Route-only readers include the facsimiles when the selected route
references the source. Textbook and excerpt builds omit this paper-wide appendix. Each included
page is rasterized once at 144 dpi without annotations. Ordered PNG crops link back to the local
PDF and are included in the edition hashes. Keep both the originals and rendered copies local.

If a configured manifest or PDF is absent, inspect `READER-UNAVAILABLE` and restore the file
before relying on the images. Invalid coordinates, mismatched fingerprints and exceeded limits
stop publication. Limits include 1 MiB for the manifest, 2,048 regions, 128 MiB each for the PDF
and combined PNGs, 16,777,216 pixels per page and 268,435,456 pixels each for all pages and crops.
A source locator with `pdf_page` can link to a physical page even without a manifest.

## Selection and review planning

The planning commands read local files and emit JSON to stdout. They need no Python, network service or model session.

### Plan a focused reading

Use `method --root PROJECT excerpt --route NAME --target QUERY --suggest` for up to eight matching names. For a selection use `--plan` instead. Select an exact card ID or unique title, a section (`sec:ID` or the title), a proof (`proof:ID`), a declared equation label (`eq:ID`), a code range (`file.rs:12-14`) or an exact goal registered in `route/NAME/excerpts.yaml`. The following example registers one goal.

```yaml
topics:
  Check the estimate: [definition, estimate]
```

Lecture aliases include `§7`, `第7節`, `定理7.2`, `定理7.2の証明`, `式(7.1)`, equation captions and the reading, term and English name in each `terms` triple. Section numbers follow `textbook.start`. Card numbers follow item order. Explicitly labelled equations count separately in reading order within each section. For routes with `textbook.paper`, use registered IDs or titles. The planner cannot infer the original paper's numbering. Check `target.focus` and the owning card IDs before sharing a plan.

Use a project-relative path such as `left/src/sum.rs:12-14` when two source directories contain the same file. A path must identify one source before checking line numbers. To identify a single line in overlapping steps, use `[[code:line-STEP_ID-12]]` or `line-STEP_ID-12`. Endpoints must be nonblank and covered by the step's 行別解説 or 擬似コード if present. A step without either uses its declared span. Suggestions are based on metadata. Planning checks the selected source on disk.

The route order includes prerequisites from included routes. Ambiguous selections and missing required cards stop the plan. For the default `--mode standard`, a selected claim brings in directly linked steps through `realizes`. Mode `summary` starts from the target alone. Mode `detailed` also follows references and explicit card mentions. Mode `implementation` requires a directly linked step. All modes follow `requires` and include the claim behind a selected step. The optional positive `--max-cards N` sets `over_limit` if exceeded and never truncates the reading.

The `method-route-selection-v1` plan lists the reasons for selection, omitted cards, evidence locations and the digest of each selected code span. Check `plan_id` again after edits. It identifies this native selection only. It does not certify a typeset parent, publish TeX or HTML, refresh reviews, or validate an external lecture's publication receipt. Inspect the parent and reconcile evidence before sharing any excerpt.

Repeat the query and options with `--reader PLAN_ID` in place of `--plan` for a reading copy. The command checks the selection ID, including the prerequisite files, and refuses an over-budget reading. It writes `selection.json`, the focused `index.html` and supporting `code.html` together in a fresh `out/R-excerpt-PLAN_ID-pinned/` directory. The evidence page may include other cards reached through references. Inspect it before sharing. The selection ID covers the plan only.

### Prepare a lesson

Use `textbook --route R --prerequisites` to print the dependencies, assumed background, teaching cards and future topics as JSON. The combined route must have unique cards with each `requires` and `realizes` target before its use. For a preparation guide, set `textbook: {prerequisites: true, reading: "例題を手で解く。"}` in the route and put the following structure in its own `route/R/prerequisites.yaml`.

```yaml
assumed: {vectors: ベクトルの加法}
needs:
  - {topic: 線形性, use: estimate, assume: vectors}
  - {topic: 内積, use: estimate, teach: [inner-product]}
later:
  - {topic: 射影, where: 応用編, lookup: [直交射影]}
```

Each use names one declared assumption or an ordered list of earlier claims. A teaching claim needs a nonempty 内容 or Statement and a chain of cited `requires` links (`[[ID]]`, `[[proof:ID]]` or `[[eq:LABEL]]` with an `equations` entry). A card marked `supplement: true` needs a registered use. The report keeps lookup terms for a subsequent book search. Lookup terms alone never adopt a card. Limit each preparation file to 1 MiB and 2,048 uses, and the course to 4,096 cards.

#### Include a reviewed Book supplement

Use a registered `[book_harnesses.<namespace>]` entry and the selected route's proof-sensitive
version. Review the exact statement, proof and prerequisites first. In a course with a preparation
guide, add `book_basis` only to the specific claim that needs the source. An example for an A2 theorem follows.

```yaml
form: theorem
book_basis:
  ref: linear:projection
  mode: inline
  reason: Use the reviewed projection theorem with its original hypotheses.
  version: "sha256:<reviewed 64-digit digest>"
  bridge:
    vector-addition: vectors
```

For `inline`, put only `{{book:statement}}` in the 内容 or Statement section. Include
`{{book:proof}}` alone in 証明 or Proof if a proof was selected. Routed A1, A2 and A4 cards
need the corresponding definition, theorem environment or example form. The bridge covers each
direct requirement of the statement and selected proof. Map it to a declared assumption or an
earlier card named by `requires`. Omit the bridge when there are no direct requirements.
An unmapped Book mention stops inline expansion. The lesson accepts up to 8 MiB of expanded text.

For `specialize`, write the adapted local statement and its own proof when applicable. An A1
definition may justify a narrower assumption with `{restrict: reason}`. An A2 claim with a
local proof may justify a replacement derivation with `{instead: reason}`. For `compare`, write
a local statement and an explicit 注意 or Note section. Neither mode accepts inline markers.

Inspect `books` in the prerequisites JSON for references, versions, selected proof IDs and bridge
decisions without copying the source text. Only selected lesson cards are expanded in memory.
Review the rendered lesson before sharing. A changed version blocks publication, and the command
never refreshes a pin or writes an adopted statement back to a card.

Use `--blind STEP` to read the prerequisites and the calculation's 導入 and 説明 without opening the code file or showing saved results. Check author-provided explanations for spoilers. With `--after EARLIER_STEP` the reader skips covered dependencies while retaining direct requirements other than that step.

Use `--trace STEP` for the proof, walkthrough or pseudocode, and numbered source lines. The source card's `code_root` is relative to the Method harness, and `code.file` is relative to that directory. For example, `code_root: ../v2` works when both directories share the enclosing workspace. As in `reader`, the nearest ancestor with `fuzukue.toml` sets the boundary, falling back to an ancestor with `.git` and then to the harness directory. Paths must stay inside that boundary at every step and contain no symlinks. Keep the regular code file within 16 MiB and the trace within 4,096 lines. An existing code fingerprint must match. Both modes print text and never execute a card.

Run `textbook --route R` for the local HTML lesson in `out/R-textbook/`. This uses the route reader, including evidence, diagnostics and TeX fallback. Inspect diagnostics before relying on a result. The command does not typeset a PDF or verify paper numbering.

### Keep a reading edition

Run `reader --route R --plan-pins` or `textbook --route R --plan-pins`. Compare the returned file hashes with the reviewed HTML and assets. Use `--pin-new PIN_ID` on the same command with the same figure options. A change to a rendered file invalidates the ID. Publication creates `out/R-KIND-PIN_ID-pinned/` once and records `edition.json`. A subsequent build cannot replace that directory. Original cards, anchors and review receipts stay unchanged. Independently verify the versions of PDFs and other resources linked from the pages.

### Lecture and verified excerpts

Use `textbook --route R --lecture` to read a continuous numbered course with prerequisite links, proofs and an index of terms and equations. This has its own output and pin. Check the section order and the linked evidence before pinning. For adopted Book cards with unlabelled displays, supply `book_displays: [first, second]` in display order, omitting the `eq:` prefix. Check the resulting labels. Existing labels keep their names. Incomplete or unused mappings require review.

Repeat the reviewed selection options, replacing `--plan` with `--bundle PLAN_ID` to package the selected code spans, their hashes, a reading guide and `code/checks.json`. For complete local Python sources, request `--plan --with-sources` separately. Check the file list, distribution rights and digests including any lines outside the excerpts. Use its new ID with `--bundle PLAN_ID --with-sources`. Only tracked files and current saved JSON results for supported runs qualify. This operation never executes a calculation. Keep the workbook local until reviewed.

Repeat a reader or bundle publication with `--check` to rebuild in memory and verify the saved files. For a full source bundle add `--compare-output RUN=FILE` to that check to compare an independently obtained JSON result under the project root. The comparison uses absolute tolerance 1e-14 or relative tolerance 1e-12 for floating point numbers and compares integers exactly.

Use `excerpt --route R --catalog TEXTBOOK_PIN PLAN_ID workbook:OTHER_PLAN_ID` to link a pinned textbook and the reviewed excerpts in that order. Supply one to 32 IDs. Prefix each workbook with `workbook:`. Repeat the same figure roots if needed for publication and verification. Check the catalog with the same command plus `--check`. Missing, modified or stale editions must be resolved before the catalog can be used. Keep linked directories together.

### Inspect a local review job

Use `method --root WORKSPACE rounds --job RELATIVE_JOB_DIR` for the workspace containing the PDF, existing job and outputs. The job's `source.json` must supply `pdf`, `sha256` and `pages`. A missing `plan.json` yields stage `plan`. Its `units` must cover the original pages in order, with each row naming a unique `id`, a nonempty `goal` and inclusive `first` and `last` pages.

The command checks the original PDF digest and the saved file hashes and review chain in `accepted/UNIT/STAGE.json`. It returns the earliest outstanding `write`, `review`, `assemble` or `inspect` stage with its basis, or `checked` for a complete chain. A changed deliverable makes the relevant stage pending. Invalid worker identities or reviews by the author are errors. This default inspection is read-only and does not require a meter. No review command launches a worker, authorizes publication or infers success from the existence of a file.

Existing jobs can use absolute paths within the current workspace. Each inspection rechecks the saved receipts. Worker IDs must be nonempty and free of control characters and surrounding whitespace. The job's source, plan and receipt history cannot count as deliverables. Each file in a receipt must be distinct, including files opened through hard links. Keep the original job intact when a legacy path or identity fails validation.

**Propose an assignment.** Add `--next` to read the shared weekly meter, current stage and live matching local drafts. A reply of `CHECKED` means that the saved chain still passes the local checks. A reply of `HOLD` means do not assign new work. For `READY`, inspect the reasons and coverage first and propose only the listed unit. The queue issues no reservation. Recheck before dispatch, especially when other jobs share the meter. For a bounded lookup or mechanical comparison add `--assist locate` or `--assist compare`. Assistance never substitutes for the responsible worker's result.

The meter is a local JSONL file. Each line has `at` and `reset` in Unix seconds and `used` in weekly percentage points from the same account, in chronological order. The Method standard profile considers one-hour and ten-hour windows, gaps, rounding, a reserve for work in flight and the weekly reset. An observed or possible point in the most recent hour triggers a hold. Missing, invalid, expired or stale data also holds assignment. Never invent observations to get past a hold.

Inspect `budget.windows` for each window's `cutoff`, last reading at or before that boundary (`baseline_at`), first reading inside it (`first_inside_at`) and longest gap (`max_gap_seconds`). A charge between the baseline and the first reading inside the window counts toward `possible_points` even when `observed_points` is flat. A null value means the readings cannot establish that measurement. Weekly deadlines within 60 seconds of each other share the earliest boundary. A new cycle starts only with a reading from the next week.

The assignment proposes `role`, `task_class` and `family_hint`. Respect a fixed role setting. In automatic mode reassess the current task and select the newest available version within the appropriate family. Substantial writing or assembly suggests Astra, analysis and independent checks suggest Sol, and light location or comparison suggests Terra or Luna. The recorded model on an older receipt is historical evidence only.

**Prepare a job and its plan.** All paths stay within the workspace. Keep the job in its own subdirectory. Use `--start PDF` to inspect a local PDF or a directory with exactly one PDF. The meter defaults to `local/review/book-pace.jsonl`. Pass `--meter FILE` at creation to use another local file. Preview the source hash, page count, related reading projects and destination. An existing job resumes with `--next`. To inspect a proposed plan use `--plan-file FILE` with the source `sha256` and the ordered `units` above. The source and plan are create-only.

**Record an independently verified outcome.** Use `--accept RECEIPT` only with an actual worker's JSON result. It must provide the exact pending `stage`, `basis` and `unit` ID, the real `worker` and `model`, an explicit passing `result` of `pass`, a `report` path and a distinct list of workspace-relative `files` including the report. For writing include the text as a second file. Assembly requires distinct paths in `faithful`, `reader`, `appendices`, `lecture` and `checks`, all listed separately from the report. The reviewer must differ from the author. The final inspector must differ from the assembler. Confirm their identities and the contents independently. The CLI validates the declarations and hashes, not personal identity or the truth of a report.

All three operations preview by default. Inspect the inputs, destination, proposed bytes or digests, and any previous receipt. Only after explicit authorization for this exact proposal, repeat the same command adding `--confirm SHA256` using the returned `confirmation`. A changed version requires a fresh review. Never automate confirmation or pass receipt operations to `read-batch`. A replaced stale receipt is preserved beside the current receipt under its digest. After recording, run the default inspection again.

### Local literature links and a print edition

Only qualified `references` and `evidence` may select a literature collection. Declare it inside the same workspace, for example in the Method harness.toml

```toml
[literature_harnesses]
lit = "../Lantern"
```

With this entry, `references: [lit:reader]` is checked in Lantern. A missing mapping yields UNVERIFIED-LITERATURE. A missing registered card yields MISSING-LITERATURE. A local prerequisite must still resolve in the course. This check never searches a remote service.

Use `textbook --route R --paper-report` to inspect the numbered card list, section headings, dependencies and print labels. `textbook --route R --tex` writes a plain-text LuaLaTeX edition to stdout. Keep it in a separate new directory under the Method root. After reviewing the file, compile it there with `lualatex --no-shell-escape lesson.tex` and check `textbook --route R --verify-paper DIR/lesson.aux`. Missing, duplicate, reordered or changed entries invalidate the check. It checks this edition's section numbers and page order. It does not assert agreement with an original publisher's pagination. Card content, including TeX snippets, is printed literally. Use the HTML reader for the figures, stored results and interactive details. Only the optional typesetting step needs TeX Live with LuaTeX-ja.
