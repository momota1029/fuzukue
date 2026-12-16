pub(super) mod figures;
mod lecture;
mod original;
mod print;
pub(super) mod paths;
mod route_only;
pub(super) mod textbook;
mod translation;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::legacy_harness_yaml;
use fuzukue_reading::html::escape;

use super::check::{
    self,
    claims::ClaimReadings,
    passages::{writing_fact, Books},
    Level,
};
use super::{
    html::{self, Preview},
    read, sequence, yaml_text, Args, Card, Root, Yaml,
};
use translation::{https, items, Section};

type Artifacts = BTreeMap<String, Vec<u8>>;

pub(super) const ROUTE_CSP: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src 'self' file: data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">";

pub(super) fn load_local(path: &Path) -> Result<Root> {
    let path = path.canonicalize()?;
    paths::local(&path, &path, "harness.toml")?;
    for (dir, depth) in [("pool", usize::MAX), ("src", 1), ("route", 3)] {
        paths::tree(&path.join(dir), depth)?;
    }
    Root::load(&path)
}

// The index needs only fingerprint inputs. Do not load books, reader settings
// or writing decks merely because a Method corpus references them.
pub(in crate::research_harness::native) fn local_fingerprints(
    path: &Path, inputs: &[String],
) -> Result<BTreeMap<String, String>> {
    let root = load_local(path)?;
    let local = |name: &str| paths::local(&root.path, &root.path, name);
    let workspace = if inputs.is_empty() { root.path.as_path() } else {
        check::passages::local_workspace(&root)
    };
    let mut allowed = vec![root.path.clone()];
    for name in inputs {
        let directory = paths::local(workspace, &root.path, name)?;
        ensure!(directory.is_dir() && !root.path.starts_with(&directory),
            "expected a specific Method input directory");
        allowed.push(directory);
    }
    let names = inputs.iter().map(String::as_str).collect::<Vec<_>>();
    let figures = figures::FigureRoots::new(&root, &names)?;
    for (id, card) in &root.cards {
        let code = card.get("code");
        let check_file = |source: Option<&str>, file: &str| -> Result<()> {
            if let Some(dir) = source.and_then(|name| root.card(name))
                .and_then(|source| source.get("code_root").as_str()).filter(|s| !s.is_empty()) {
                let directory = paths::local(workspace, &root.path, dir)?;
                let target = paths::local(workspace, &directory, file)?;
                // A saved run can live in the deck and cite a second,
                // explicitly selected code directory in the same workspace.
                ensure!(allowed.iter().any(|d| directory.starts_with(d))
                    && allowed.iter().any(|d| target.starts_with(d)),
                    "code file outside selected Method inputs");
                if !target.starts_with(&root.path) {
                    ensure!(target.is_file() && target.metadata()?.len() <= 16 * 1024 * 1024,
                        "missing or oversized Method input");
                }
            }
            Ok(())
        };
        match card.kind() {
            "run" => {
                ensure!(super::ID.is_match(id), "invalid run ID");
                local(&format!("runs/{id}.json"))?;
                for file in card.refs("files") {
                    check_file(card.get("src").as_str(), file)?;
                }
            }
            "step" => if let Some(file) = code["file"].as_str() {
                check_file(code["src"].as_str(), file)?;
            },
            "figure" => if let Some(name) = card.get("image").as_str() {
                let target = figures.resolve(name)?;
                if !target.starts_with(&root.path) {
                    ensure!(target.is_file() && target.metadata()?.len() <= 32 * 1024 * 1024,
                        "missing or oversized figure");
                }
            },
            _ => {}
        }
    }
    Ok(root.fingerprints()?.into_iter().map(|(id, value)| (id.to_owned(), value)).collect())
}

pub(super) fn ordered_routes<'a>(root: &'a Root, route: &str) -> Result<Vec<(&'a str, &'a Yaml)>> {
    let mut routes = Vec::new();
    route_only::collect_routes(
        root,
        route,
        &mut HashSet::new(),
        &mut HashSet::new(),
        &mut routes,
    )?;
    Ok(routes)
}

pub(super) fn command(path: &Path, args: &Args<'_>) -> Result<i32> {
    ensure!(
        args.flags.len() + usize::from(args.get("--pin-new").is_some()) + usize::from(args.get("--out").is_some()) <= 1,
        "choose --out, --plan-pins or --pin-new"
    );
    let root = load_local(path)?;
    let route = args
        .get("--route")
        .context("READER-ROUTE: --route required")?;
    ensure!(
        valid_route_name(route),
        "READER-ROUTE: invalid route name {route}"
    );
    let config: toml::Table = toml::from_str(&read(&root.path.join("harness.toml"))?)?;
    let options = config
        .get("reader")
        .map(|value| {
            value
                .as_table()
                .context("READER-CONFIG: [reader] must be a table")
        })
        .transpose()?;
    let edition = if options.is_some_and(|options| options.contains_key("translation")) {
        paths::Edition::Full
    } else {
        paths::Edition::RouteOnly
    };
    let artifacts = match edition {
        paths::Edition::Full => {
            ensure!(
                args.multi.is_empty(),
                "READER-CONFIG: --figure-root requires the route-only edition"
            );
            build(&root, route, &config)?
        }
        paths::Edition::RouteOnly => {
            let figures = figures::FigureRoots::new(&root, &args.multi)?;
            route_only::build(&root, route, &config, &figures, None)?
        }
        _ => unreachable!(),
    };
    publish(&root, route, args, edition, artifacts)
}

fn edition_plan(route: &str, kind: &str, artifacts: &Artifacts) -> Result<serde_json::Value> {
    let files: BTreeMap<_, _> = artifacts.iter().map(|(name, bytes)| (name, super::hash(bytes))).collect();
    let mut plan = serde_json::json!({"schema":"method-edition-v1","route":route,"kind":kind,"files":files});
    let id = super::hash(serde_json::to_vec(&plan)?);
    plan["pin_id"] = serde_json::json!(id);
    Ok(plan)
}

fn publish(root: &Root, route: &str, args: &Args<'_>, edition: paths::Edition, mut artifacts: Artifacts) -> Result<i32> {
    if args.flags.contains("--plan-pins") || args.get("--pin-new").is_some() {
        let kind = match edition {
            paths::Edition::Full => "reader",
            paths::Edition::RouteOnly => "route-only",
            paths::Edition::Textbook => "textbook",
            paths::Edition::Lecture => "lecture",
            paths::Edition::Pinned => unreachable!(),
        };
        let plan = edition_plan(route, kind, &artifacts)?;
        let id = plan["pin_id"].as_str().context("missing pin")?;
        if args.flags.contains("--plan-pins") {
            println!("{plan}");
            return Ok(0);
        }
        ensure!(args.get("--pin-new") == Some(id), "edition changed; inspect --plan-pins");
        artifacts.insert("edition.json".into(), serde_json::to_vec_pretty(&plan)?);
        let out = paths::out_path(&root.path, &format!("{route}-{kind}-{id}"), None, paths::Edition::Pinned)?;
        paths::publish(&out, &artifacts, paths::Edition::Pinned)?;
        println!("-> {}", out.join("index.html").display());
        return Ok(0);
    }
    let out = paths::out_path(&root.path, route, args.get("--out"), edition)?;
    paths::publish(&out, &artifacts, edition)?;
    println!("-> {}", out.join("index.html").display());
    Ok(0)
}

fn valid_route_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':']) && !matches!(name, "." | "..")
}

struct Passage<'a> {
    data: &'a Yaml,
    id: &'a str,
    position: usize,
    end: usize,
}

struct Step<'a> {
    passage: &'a Passage<'a>,
    link: &'a Yaml,
    number: String,
}

struct Renderer<'a> {
    root: &'a Root,
    config: &'a toml::Table,
    preview: Preview<'a>,
    books: Books<'a>,
    claims: ClaimReadings,
    labels: HashMap<String, String>,
    writing_facts: HashMap<String, String>,
    fact_count: usize,
    warnings: BTreeSet<String>,
    figures: HashMap<&'a str, (String, u32, u32)>,
    artifacts: Artifacts,
    route_only: bool,
}

fn build(root: &Root, route: &str, config: &toml::Table) -> Result<Artifacts> {
    let selected = root
        .routes
        .get(route)
        .with_context(|| format!("READER-ROUTE: route が無い: {route}"))?;
    let options = config
        .get("reader")
        .context("READER-CONFIG: [reader] が必要")?;
    ensure!(
        options.get("appendices").and_then(toml::Value::as_bool) == Some(true),
        "READER-CONFIG: appendices = true が必要"
    );
    let manifest = options
        .get("translation")
        .and_then(toml::Value::as_str)
        .context("READER-CONFIG: translation が必要")?;
    paths::preflight(root, config, None)?;
    let mut warnings = BTreeSet::new();
    for issue in check::diagnostics(root, Some(route))? {
        let message = format!("{} {}: {}", issue.code, issue.id, issue.message);
        match issue.level {
            Level::Err => {
                warnings.insert((true, message));
            }
            Level::Warn => {
                warnings.insert((false, message));
            }
            Level::Info => {}
        }
    }
    if warnings.iter().any(|(error, _)| *error) {
        bail!(
            "{}",
            warnings
                .iter()
                .filter(|(error, _)| *error)
                .map(|(_, message)| message.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    let mut warnings: BTreeSet<_> = warnings.into_iter().map(|(_, message)| message).collect();
    if options.get("fact_page").is_some_and(|v| v.as_bool() != Some(false)) {
        warnings.insert("READER-UNAVAILABLE fact_page: 外部の証明ページ指定はこの版で未対応".into());
    }
    let sections = Section::load(&root.path, manifest)?;
    let by_section: HashMap<_, _> = sections
        .iter()
        .enumerate()
        .map(|(index, section)| (section.number.as_str(), index))
        .collect();
    let mut passages: Vec<Vec<Passage<'_>>> = (0..sections.len()).map(|_| Vec::new()).collect();
    let mut passage_ids = HashSet::new();
    let mut ids = Vec::new();
    let mut included = HashSet::new();
    for id in root.route_ids(route) {
        if included.insert(id) {
            ids.push(id);
        }
    }
    // The legacy outlining contract uses every map, even when the code route
    // contains only the implementation cards.
    for (_, card) in root.cards.iter().filter(|(_, card)| card.kind() == "map") {
        for data in sequence(card.get("passages")) {
            let id = string(data, "id");
            ensure!(
                passage_ids.insert(id),
                "READER-LOCATION: duplicate passage {id}"
            );
            let number = yaml_text(&data["at"]["section"]);
            let index = *by_section
                .get(number.as_str())
                .with_context(|| format!("READER-LOCATION {id}: missing §{number}"))?;
            let (position, end) = sections[index]
                .locate(&data["at"])
                .with_context(|| format!("READER-LOCATION {id}: 訳文の位置が見つからない"))?;
            for link in items(data) {
                let target = string(link, "card");
                if root.card(target).is_some() && included.insert(target) {
                    ids.push(target);
                }
            }
            passages[index].push(Passage {
                data,
                id,
                position,
                end,
            });
        }
    }
    let mut index = 0;
    while let Some(&id) = ids.get(index) {
        if let Some(card) = root.card(id) {
            for target in [
                "requires",
                "evidence",
                "produced_by",
                "realizes",
                "shows",
                "references",
                "variant_of",
                "src",
            ]
            .into_iter()
            .flat_map(|field| card.refs(field))
            .chain(sequence(card.get("sources")).filter_map(|row| row["src"].as_str()))
            .chain(card.get("code")["src"].as_str())
            .chain(card.get("lineage")["proposal"]["src"].as_str())
            {
                if root.card(target).is_some() && included.insert(target) {
                    ids.push(target);
                }
            }
        }
        index += 1;
    }
    for section in &mut passages {
        section.sort_by_key(|passage| passage.position);
    }

    let claims = ClaimReadings::load(root, config)?;
    let mut labels = HashMap::new();
    let mut chapters = HashMap::new();
    let mut appendix = 0;
    for (section, passages) in sections.iter().zip(&passages) {
        let chapter = section.number.split('.').next().unwrap_or_default();
        for passage in passages {
            for claim in claims.entries(passage.id) {
                let kind = string(claim, "kind");
                let label = if main_claim(claim) {
                    let count = chapters.entry(chapter).or_insert(0);
                    *count += 1;
                    let label = if kind == "definition" {
                        "定義"
                    } else {
                        "命題"
                    };
                    format!("{label} {chapter}.{count}")
                } else if matches!(kind, "definition" | "math" | "cost") {
                    appendix += 1;
                    let label = match kind {
                        "definition" => "定義",
                        "cost" => "計算量",
                        _ => "補題",
                    };
                    format!("{label} A.{appendix}")
                } else {
                    match kind {
                        "observation" => "観察",
                        "cited" => "引用",
                        "code" => "コード",
                        _ => kind,
                    }
                    .to_owned()
                };
                labels.insert(claim_id(passage.id, string(claim, "id")), label);
            }
        }
    }
    let ledger = options
        .get("paragraph_ledger")
        .and_then(toml::Value::as_str)
        .map(|name| legacy_harness_yaml(&read(&paths::local(&root.path, &root.path, name)?)?))
        .transpose()?;
    if let Some(ledger) = &ledger {
        ensure!(
            ledger.is_mapping(),
            "READER-LEDGER: expected section mapping"
        );
        for (number, entries) in ledger.as_mapping().into_iter().flatten() {
            ensure!(
                by_section.contains_key(yaml_text(number).as_str()) && entries.is_mapping(),
                "READER-LEDGER: invalid or unknown §{}",
                yaml_text(number)
            );
        }
    } else {
        warnings.insert("READER-COVERAGE: 段落表が未指定。段落の網羅性は未検証".into());
    }

    let mut renderer = Renderer {
        root,
        config,
        preview: Preview::offline(root, route, &ids),
        books: Books::new(root, config),
        claims,
        labels,
        writing_facts: HashMap::new(),
        fact_count: appendix,
        warnings,
        figures: HashMap::new(),
        artifacts: BTreeMap::new(),
        route_only: false,
    };
    let originals: HashMap<_, _> = original::render(
        root, config, original::Scope::Translation(&sections),
        &mut renderer.warnings, &mut renderer.artifacts,
    )?.into_iter().collect();
    let title = selected["title"].as_str().unwrap_or(route);
    let mut main = String::new();
    let mut faithful = String::new();
    let mut proofs = String::new();
    let mut methods = String::new();
    let mut outside = String::new();
    let mut origins = String::new();
    let mut coverage = String::new();
    let mut provenance = String::new();
    let mut checks = String::new();
    let mut group_number = 0;
    let mut placed_lineage = HashSet::new();
    for (section, passages) in sections.iter().zip(&passages) {
        let mut groups: Vec<(&str, Vec<Step<'_>>)> = Vec::new();
        let mut group_indexes = HashMap::new();
        for passage in passages {
            for link in items(passage.data).filter(|link| link["walkthrough"].is_mapping()) {
                let target = string(link, "card");
                let group = *group_indexes.entry(target).or_insert_with(|| {
                    groups.push((target, Vec::new()));
                    groups.len() - 1
                });
                let steps = &mut groups[group].1;
                steps.push(Step {
                    passage,
                    link,
                    number: format!("B.{}.{}", group_number + group + 1, steps.len() + 1),
                });
            }
        }
        group_number += groups.len();
        let mut notes: BTreeMap<usize, String> = BTreeMap::new();
        let mut section_proofs = String::new();
        let mut faithful_figures = String::new();
        let mut section_methods = String::new();
        for passage in passages {
            let steps: Vec<_> = groups
                .iter()
                .flat_map(|(_, steps)| steps)
                .filter(|step| step.passage.id == passage.id)
                .collect();
            let flow = renderer.flow(passage, &steps);
            let id = passage.id;
            let mut insert = String::new();
            for link in items(passage.data).filter(|link| link["role"] == "figure") {
                let card = root.card(string(link, "card")).context("figure card")?;
                if card.get("image").is_string() {
                    faithful_figures.push_str(&renderer.figure(
                        passage,
                        link,
                        FigureView::Faithful,
                    )?);
                }
                let inline = link["display"].as_str().map_or_else(
                    || {
                        check::passages::reader_option(config, "inline_figures")
                            || link["inline_image"].as_bool() == Some(true)
                    },
                    |display| display == "inline",
                );
                if inline {
                    insert.push_str(&renderer.figure(passage, link, FigureView::Main)?);
                }
            }
            let note = string(passage.data, "source_note");
            if !note.is_empty() {
                write!(
                    insert,
                    "<aside class=\"passage-source-note\"><b>原文注</b>{}</aside>",
                    renderer.prose(note)
                )?;
            }
            let mut markers = Vec::new();
            for entry in renderer.claims.entries(id).cloned().collect::<Vec<_>>() {
                if main_claim(&entry) {
                    let claim = claim_id(id, string(&entry, "id"));
                    let label = renderer.labels[&claim].clone();
                    markers.push(format!("<a href=\"#{claim}\">{label}</a>"));
                    write!(insert, "<article class=\"main-claim\" id=\"{claim}\"><h4>{label}　{}</h4>{}{}<a href=\"#proof-{claim}\">付録 A の証明</a></article>",
                        escape(string(&entry, "title")), renderer.prose(string(&entry, "statement")), renderer.prose(string(&entry, "point")))?;
                }
                if entry["origin"].is_mapping() {
                    write!(
                        origins,
                        "<li>{}　{}</li>",
                        renderer.claim_link(id, &entry, true),
                        renderer.origin(&entry["origin"])?
                    )?;
                }
            }
            markers.extend(
                steps
                    .iter()
                    .map(|step| format!("<a href=\"#{}\">{}</a>", step.anchor(), step.number)),
            );
            let more = format!("<a href=\"#A-{id}\">この箇所の詳読（付録 A）</a>");
            if passage.data["at"]["algorithm"].is_number() {
                write!(
                    notes.entry(passage.position).or_default(),
                    "<span class=\"algo-ref\" id=\"{id}\">▷ {} {more}</span>",
                    markers.join(" · ")
                )?;
            } else {
                write!(
                    notes.entry(passage.position).or_default(),
                    "<span class=\"passage-anchor\" id=\"{id}\"></span>"
                )?;
            }
            write!(
                notes.entry(passage.end).or_default(),
                "{insert}{flow}<p>{more}</p>"
            )?;
            let summary = escape(string(passage.data, "summary"));
            write!(section_proofs, "<article class=\"appendix-passage\" id=\"A-{id}\" data-comment-label=\"{summary}\"><h3>{summary}</h3><a href=\"#{id}\">通読に戻る</a>{flow}")?;
            section_proofs.push_str(&renderer.reading(passage, &steps)?);
            section_proofs.push_str(&renderer.proofs(passage, &steps)?);
            section_proofs.push_str("</article>");
            if let Some(probe) = passage.data["probe"]
                .as_str()
                .filter(|probe| !probe.is_empty())
            {
                write!(
                    checks,
                    "<li><a href=\"#A-{id}\">{summary}</a>{}</li>",
                    renderer.prose(probe)
                )?;
            }
        }
        for (id, steps) in groups {
            let card = root.card(id).context("step card")?;
            let first = placed_lineage.insert(id);
            let group_anchor = if first {
                format!("B-{id}")
            } else {
                format!("B-{id}--{}", section.number)
            };
            let group_label = steps[0].number.rsplit_once('.').context("step number")?.0;
            write!(section_methods, "<section class=\"method-card\" id=\"{group_anchor}\"><h3>{group_label}　{}</h3><p>{}</p>",
                escape(&card.text("title", id)), card_link(id, "コードカード"))?;
            if first && card.get("lineage").is_mapping() {
                let lineage = renderer.lineage(card)?;
                section_methods.push_str(&lineage);
                write!(
                    provenance,
                    "<li><a href=\"#{group_anchor}\">{}</a>{lineage}</li>",
                    escape(&card.text("title", id))
                )?;
            }
            for step in steps {
                section_methods.push_str(&renderer.step(&step, &mut outside)?);
            }
            section_methods.push_str("</section>");
        }
        let mut body = section.html.clone();
        for (position, insert) in notes.into_iter().rev() {
            body.insert_str(position, &insert);
        }
        let source = originals.get(&section.number).map_or("", String::as_str);
        body.push_str(source);
        faithful.push_str(&fold(
            "sec",
            section,
            &format!("{}{faithful_figures}{source}", section.html),
            true,
        ));
        main.push_str(&fold("sec", section, &body, true));
        if !section_proofs.is_empty() {
            proofs.push_str(&fold("proofs", section, &section_proofs, false));
        }
        if !section_methods.is_empty() {
            methods.push_str(&fold("methods", section, &section_methods, false));
        }
        if let Some(ledger) = &ledger {
            let rows = section.coverage(
                ledger
                    .get(&section.number)
                    .or_else(|| {
                        section
                            .number
                            .parse::<u64>()
                            .ok()
                            .and_then(|n| ledger.get(Yaml::from(n)))
                    })
                    .unwrap_or(&Yaml::Null),
                &passages
                    .iter()
                    .map(|passage| passage.data)
                    .collect::<Vec<_>>(),
                &passage_ids,
            )?;
            write!(
                coverage,
                "<h3>{}</h3><table>{rows}</table>",
                escape(&section.title)
            )?;
        }
    }
    let mut sources = String::new();
    for id in &ids {
        if let Some(card) = root.card(id) {
            match card.kind() {
                "source" => write!(sources, "<li>{}</li>", renderer.citation(id, &Yaml::Null)?)?,
                "figure" | "run" => {
                    let status = if card.kind() == "run" {
                        let state = check::record_state(root, id)?.unwrap_or("missing");
                        format!(
                            " <span data-run-state=\"{state}\">{}</span>",
                            run_label(state)
                        )
                    } else {
                        String::new()
                    };
                    write!(
                        checks,
                        "<li>{}{status}</li>",
                        card_link(id, &card.text("title", id))
                    )?;
                }
                _ => {}
            }
        }
    }
    let code = renderer.preview.evidence_page(title, &ids)?;
    if renderer.preview.used_tex_fallback() {
        renderer
            .warnings
            .insert("READER-MATH: カード内の TeX はソース表記。訳文の MathML は保持".to_owned());
    }
    let mut diagnostics = String::new();
    for warning in &renderer.warnings {
        eprintln!("{warning}");
        write!(diagnostics, "<li>{}</li>", escape(warning))?;
    }
    main.push_str(&format!(
        concat!(
            "<section id=\"proofs\"><h2>付録 A　証明</h2>{}</section>",
            "<section id=\"methods\"><h2>付録 B　実装と対応</h2>{}{}</section>",
            "<section id=\"checks\"><h2>付録 C　検算</h2><ul>{}</ul></section>",
            "<section id=\"sources\"><h2>付録 D　資料</h2><ul>{}</ul>{}",
            "<h3>主張の出典</h3><ul>{}</ul><h3>実装の来歴</h3><ul>{}</ul></section>"
        ),
        proofs,
        methods,
        if outside.is_empty() {
            String::new()
        } else {
            format!("<h3>理論の範囲外</h3><ul>{outside}</ul>")
        },
        checks,
        sources,
        coverage,
        origins,
        provenance
    ));
    if !diagnostics.is_empty() {
        main.insert_str(
            0,
            &format!(
                "<aside class=\"reader-diagnostics\"><h2>診断</h2><ul>{diagnostics}</ul></aside>"
            ),
        );
    }
    for (name, page) in [
        ("index.html", page(title, &main, false)),
        ("faithful.html", page(title, &faithful, true)),
        ("code.html", code),
    ] {
        renderer
            .artifacts
            .insert(name.to_owned(), page.into_bytes());
    }
    Ok(renderer.artifacts)
}

fn string<'a>(row: &'a Yaml, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn claim_id(passage: &str, id: &str) -> String {
    format!("{passage}--claim--{id}")
}

fn main_claim(entry: &Yaml) -> bool {
    entry["main"].as_bool() == Some(true)
}

fn fold(prefix: &str, section: &Section, body: &str, open: bool) -> String {
    format!("<details class=\"section-fold\" id=\"{prefix}-{}\"{}><summary>{}</summary>{body}</details>",
        section.number, if open { " open" } else { "" }, escape(&section.title))
}

fn page(title: &str, body: &str, faithful: bool) -> String {
    const INTERFACE: &str =
        include_str!("../../../../../../skills/method-harness/assets/native-reader.html");
    let (style, script) = INTERFACE
        .split_once("<!-- script -->")
        .expect("reader interface");
    let title = escape(title);
    let nav = if faithful {
        ""
    } else {
        " · <a href=\"#proofs\">証明</a> · <a href=\"#methods\">実装と対応</a> · <a href=\"#checks\">検算</a> · <a href=\"#sources\">資料</a>"
    };
    let page = format!(concat!(
        "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src 'self' file: data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">",
        "<title>{}</title><style>{}</style>{}</head><body><main><h1>{}</h1><nav class=\"view-nav\">",
        "<a href=\"index.html\">通読（詳読つき）</a> · <a href=\"faithful.html\">忠実訳</a>{}</nav>{}</main>{}</body></html>"
    ), title, html::CSS, style, title, nav, body, script);
    fuzukue_reading::html::inject_comment_layer(&page, Some("ja"))
}

fn card_link(id: &str, label: &str) -> String {
    format!(
        "<a href=\"code.html#c-{}\">{}</a>",
        escape(id),
        escape(label)
    )
}

fn run_label(state: &str) -> &str {
    match state {
        "ok" => "現行",
        "stale" => "古い実行記録",
        "failed" => "実行失敗",
        _ => "実行記録なし",
    }
}

impl Step<'_> {
    fn anchor(&self) -> String {
        format!(
            "{}--{}--walkthrough",
            self.passage.id,
            string(self.link, "key")
        )
    }
}

#[derive(Clone, Copy)]
enum FigureView {
    Faithful,
    Main,
    Proof,
}

impl<'a> Renderer<'a> {
    fn prose(&mut self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        self.preview
            .blocks(text)
            .replace("href=\"#c-", "href=\"code.html#c-")
    }

    fn claim_link(&self, passage: &str, entry: &Yaml, proof: bool) -> String {
        let anchor = claim_id(passage, string(entry, "id"));
        let prefix = if proof && main_claim(entry) {
            "proof-"
        } else {
            ""
        };
        let label = self
            .labels
            .get(&anchor)
            .map(String::as_str)
            .unwrap_or_default();
        format!(
            "<a href=\"#{prefix}{anchor}\">{label}　{}</a>",
            escape(string(entry, "title"))
        )
    }

    fn flow(&self, passage: &Passage<'_>, steps: &[&Step<'_>]) -> String {
        let mut links = Vec::new();
        for link in items(passage.data) {
            if let Some(step) = steps.iter().find(|step| std::ptr::eq(step.link, link)) {
                let title = link_title(self.root, link);
                links.push(format!(
                    "<a href=\"#{}\">{}　{title}</a>",
                    step.anchor(),
                    step.number
                ));
            }
        }
        if links.is_empty() {
            String::new()
        } else {
            format!(
                "<p class=\"code-flow\"><b>コードの流れ</b> {}</p>",
                links.join(" → ")
            )
        }
    }

    fn citation(&self, id: &str, locator: &Yaml) -> Result<String> {
        let card = self
            .root
            .card(id)
            .filter(|card| card.kind() == "source")
            .with_context(|| format!("READER-SOURCE: missing source {id}"))?;
        let title = escape(&card.text("title", id));
        let mut text = if let Some(url) = card.get("url").as_str().and_then(https) {
            format!("<a href=\"{url}\">{title}</a>")
        } else {
            title
        };
        for value in [
            card.get("edition"),
            card.get("sha256"),
            locator.get("loc").unwrap_or(&Yaml::Null),
            card.get("access"),
            card.get("checked"),
        ] {
            if let Some(value) = value.as_str().filter(|value| !value.is_empty()) {
                write!(text, " · {}", escape(value))?;
            }
        }
        if let Some(license) = card.get("license").as_str() {
            if let Some(url) = card.get("license_url").as_str().and_then(https) {
                write!(text, " · <a href=\"{url}\">{}</a>", escape(license))?;
            } else {
                write!(text, " · {}", escape(license))?;
            }
        }
        if let Some(file) = card.get("file").as_str() {
            let path = paths::local(
                check::passages::local_workspace(self.root),
                &self.root.path,
                file,
            )?;
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                let page = locator["pdf_page"].as_u64().filter(|page| *page > 0);
                let fragment = page.map_or_else(String::new, |page| format!("#page={page}"));
                let label = page.map_or_else(|| "PDF".to_owned(), |page| format!("PDF {page}頁"));
                write!(
                    text,
                    " · <a href=\"{}{fragment}\">{label}</a>",
                    html::file_url(&path)?
                )?;
            } else if !path.is_file() {
                text.push_str(" · ローカル資料なし");
            }
        }
        Ok(text)
    }

    fn origin(&mut self, origin: &Yaml) -> Result<String> {
        let source = if let Some(id) = origin["src"].as_str() {
            self.citation(id, origin)?
        } else {
            format!(
                "{} {}",
                escape(string(origin, "cite")),
                escape(string(origin, "loc"))
            )
        };
        let relation = match string(origin, "relation") {
            "agrees" => "一致",
            "hypotheses" => "仮定を補うと一致",
            "stronger" => "原典より強い",
            "weaker" => "原典より弱い",
            "differs" => "相違",
            _ => "未確認",
        };
        Ok(format!(
            "<p class=\"fact-source\">{source}（{relation}）</p>{}{}",
            self.prose(string(origin, "note")),
            self.prose(string(origin, "substitute"))
        ))
    }

    fn lineage(&mut self, card: &Card) -> Result<String> {
        let data = card.get("lineage");
        let proposal = &data["proposal"];
        let source = self.citation(string(proposal, "src"), proposal)?;
        let code = escape(string(data, "code"));
        let status = escape(string(data, "status"));
        Ok(format!(
            "<div class=\"lineage\"><p>提案元 {source} · 実装 {code} · {status}</p>{}{}{}{}</div>",
            self.prose(string(data, "intent")),
            self.prose(string(data, "follows")),
            self.prose(string(data, "differences")),
            self.prose(string(data, "substitute"))
        ))
    }

    fn fold_evidence(&self) -> Result<bool> {
        self.config
            .get("reader")
            .and_then(|reader| reader.get("fold_evidence"))
            .map(|value| {
                value
                    .as_bool()
                    .context("READER-CONFIG: fold_evidence は真偽値")
            })
            .unwrap_or(Ok(false))
    }

    fn reading(&mut self, passage: &Passage<'a>, steps: &[&Step<'_>]) -> Result<String> {
        let mut html = self.prose(string(passage.data, "note"));
        let route_only = self.route_only;
        let fold_evidence = self.fold_evidence()?;
        let mut render = |link: Option<&'a Yaml>, code_part: bool, text: &str| -> Result<String> {
            let Some(link) = link else {
                return Ok(self.prose(text));
            };
            let id = string(link, "card");
            if route_only {
                let kind = match string(link, "role") {
                    "code" => "step",
                    "run" => "run",
                    "figure" => "figure",
                    "source" => "source",
                    "claim" => "claim",
                    "math" | "book" => "",
                    role => bail!("invalid passage role {role}"),
                };
                ensure!(
                    kind.is_empty() || self.root.card(id).is_some_and(|card| card.kind() == kind),
                    "missing {kind} card"
                );
            }
            let introduction = self.prose(string(link, "text"));
            let body = match string(link, "role") {
                "code" => {
                    if let Some(step) = steps.iter().find(|step| std::ptr::eq(step.link, link)) {
                        format!(
                            "<p><a href=\"#{}\">{}　{}</a></p>",
                            step.anchor(),
                            step.number,
                            link_title(self.root, link)
                        )
                    } else {
                        let mut code = self.code_excerpt(link)?;
                        if let Some(card) = self.root.card(id) {
                            for section in
                                check::passages::code_reason_headings(string(link, "design"))
                            {
                                if let Some((_, text)) =
                                    card.sections.iter().find(|(name, _)| name == &section)
                                {
                                    code.push_str(&self.prose(text));
                                }
                            }
                        }
                        code
                    }
                }
                "source" => format!("<p>{}</p>", self.citation(id, link)?),
                "figure" => match string(link, "display") {
                    "link" => format!(
                        "<p>{}</p>",
                        card_link(id, &link_title_text(self.root, link))
                    ),
                    _ => self.figure(passage, link, FigureView::Proof)?,
                },
                "run" => {
                    let state = check::record_state(self.root, id)?.unwrap_or("missing");
                    format!(
                        "<p data-run-state=\"{state}\">{}　{}</p>",
                        card_link(id, &link_title_text(self.root, link)),
                        run_label(state)
                    )
                }
                "math" => {
                    let fact = writing_fact(self.root, self.config, id)?;
                    if code_part {
                        let mut code = self.prose(fact.section("In code"));
                        for binding in sequence(fact.get("reader_code")) {
                            code.push_str(&self.code_excerpt(binding)?);
                        }
                        return Ok(code);
                    }
                    let title = escape(string_from(fact.get("title"), id));
                    let note = self.prose(string(link, "note"));
                    let fragment = format!("fact--{}", escape(&id.replace(':', "--")));
                    if let Some(label) = self.writing_facts.get(id) {
                        return Ok(format!("{introduction}{note}<p><a href=\"#{fragment}\">{label}　{title}</a></p>"));
                    }
                    self.fact_count += 1;
                    let kind = if fact.kind == "definition" {
                        "定義"
                    } else {
                        "命題"
                    };
                    let label = format!("{kind} A.{}", self.fact_count);
                    self.writing_facts.insert(id.to_owned(), label.clone());
                    let mut body = format!("<article class=\"reading-fact\" id=\"{fragment}\" data-fact=\"{}\"><h4>{label}　{title}</h4>{note}",
                        escape(id));
                    for (field, label) in [
                        ("Setup", "設定"),
                        ("Goal", "目的"),
                        ("Statement", "命題・定義"),
                        ("Proof", "証明"),
                    ] {
                        let text = fact.section(field);
                        if text.is_empty() {
                            continue;
                        }
                        if fold_evidence {
                            write!(body, "<details class=\"evidence\"><summary>{label}｜{title}</summary><section data-fact-part=\"{field}\">{}</section></details>", self.prose(text))?;
                        } else {
                            write!(
                                body,
                                "<section data-fact-part=\"{field}\"><h5>{label}</h5>{}</section>",
                                self.prose(text)
                            )?;
                        }
                    }
                    if fact.section("Proof").is_empty() && fact.kind != "definition" {
                        body.push_str("<p>証明の記録なし</p>");
                    }
                    body.push_str("</article>");
                    body
                }
                "book" => {
                    let version = self.books.version(id)?;
                    let mut body = format!("<div class=\"book-card\" data-book-card=\"{}\" data-book-version=\"{version}\"><p class=\"fact-source\">{} · {version}</p>", escape(id), escape(id));
                    for (reference, fact) in self.books.excerpts(id)? {
                        let proof = fact["proof"].as_str().unwrap_or_default();
                        write!(
                            body,
                            "<article class=\"book-excerpt\"><h4>{}</h4><p>{} · {}</p>{}",
                            escape(fact["title"].as_str().unwrap_or(&reference)),
                            escape(&reference),
                            escape(fact["proof_id"].as_str().unwrap_or_default()),
                            self.prose(fact["statement"].as_str().unwrap_or_default())
                        )?;
                        if !proof.is_empty() {
                            if fold_evidence {
                                write!(body, "<details class=\"evidence\"><summary>証明</summary>{}</details>", self.prose(proof))?;
                            } else {
                                write!(body, "<h5>証明</h5>{}", self.prose(proof))?;
                            }
                        } else {
                            body.push_str("<p>証明の記録なし</p>");
                        }
                        body.push_str("</article>");
                    }
                    body.push_str("</div>");
                    body
                }
                _ => format!(
                    "<p>{}</p>",
                    card_link(id, &link_title_text(self.root, link))
                ),
            };
            Ok(format!("{introduction}{body}"))
        };
        let mut append = |link, code_part, text| -> Result<()> {
            match render(link, code_part, text) {
                Ok(fragment) => html.push_str(&fragment),
                Err(error) if route_only => {
                    let id = link.map(|row| string(row, "card")).unwrap_or_default();
                    let message = format!("READER-LINK {id}: {error:#}");
                    eprintln!("{message}");
                    if let Some(row) = link {
                        write!(html, "<p>{}</p>", escape(string(row, "text")))?;
                    }
                    write!(
                        html,
                        "<p class=\"reader-diagnostics\">{}</p>",
                        escape(&message)
                    )?;
                }
                Err(error) => return Err(error),
            }
            Ok(())
        };
        if let Some(reading) = passage.data["reading"].as_sequence() {
            for item in reading {
                if let Some(text) = item["text"].as_str() {
                    append(None, false, text)?;
                } else {
                    let key = string(item, "ref");
                    let link = items(passage.data)
                        .find(|link| link["key"].as_str() == Some(key))
                        .context("reading key")?;
                    append(Some(link), item["part"] == "code", "")?;
                }
            }
        } else {
            for link in items(passage.data) {
                append(Some(link), false, "")?;
            }
        }
        Ok(html)
    }

    fn proofs(&mut self, passage: &Passage<'_>, steps: &[&Step<'_>]) -> Result<String> {
        let mut html = String::new();
        let entries: Vec<_> = self.claims.entries(passage.id).cloned().collect();
        for claim in &entries {
            let id = string(claim, "id");
            if steps
                .iter()
                .any(|step| step.link["walkthrough"]["claim"].as_str() == Some(id))
            {
                continue;
            }
            let anchor = claim_id(passage.id, id);
            let main = main_claim(claim);
            let prefix = if main { "proof-" } else { "" };
            let label = self.labels[&anchor].clone();
            let lead = if main && !self.route_only {
                self.claim_link(passage.id, claim, false)
            } else {
                self.prose(string(claim, "point"))
            };
            let statement = if main && !self.route_only {
                String::new()
            } else {
                self.prose(string(claim, "statement"))
            };
            let mut premises = Vec::new();
            for dependency in sequence(&claim["requires"]).filter_map(Yaml::as_str) {
                if let Some(entry) = entries
                    .iter()
                    .find(|entry| entry["id"].as_str() == Some(dependency))
                {
                    premises.push(self.claim_link(passage.id, entry, true));
                }
            }
            for key in sequence(&claim["basis"]).filter_map(Yaml::as_str) {
                if let Some(link) =
                    items(passage.data).find(|link| link["key"].as_str() == Some(key))
                {
                    if let Some(step) = steps.iter().find(|step| std::ptr::eq(step.link, link)) {
                        premises.push(format!(
                            "<a href=\"#{}\">{}</a>",
                            step.anchor(),
                            step.number
                        ));
                    } else if self.root.card(string(link, "card")).is_some() {
                        premises.push(card_link(
                            string(link, "card"),
                            &link_title_text(self.root, link),
                        ));
                    } else {
                        premises.push(escape(string(link, "card")));
                    }
                }
            }
            let mut users = Vec::new();
            for entry in &entries {
                if sequence(&entry["requires"]).any(|dependency| dependency.as_str() == Some(id)) {
                    users.push(self.claim_link(passage.id, entry, true));
                }
            }
            for step in steps {
                if sequence(&step.link["walkthrough"]["math"])
                    .any(|dependency| dependency.as_str() == Some(id))
                {
                    users.push(format!(
                        "<a href=\"#{}\">{}</a>",
                        step.anchor(),
                        step.number
                    ));
                }
            }
            let reason = if claim["status"] == "open" {
                "根拠（未確認）"
            } else if claim["kind"] == "math" {
                "証明"
            } else {
                "根拠"
            };
            write!(html, "<article class=\"appendix-claim\" id=\"{prefix}{anchor}\"><h4>{label}　{}</h4>{lead}<section data-appendix-part=\"statement\">{statement}</section>",
                escape(string(claim, "title")))?;
            if claim["model"].is_mapping() {
                write!(html, "<dl class=\"cost-model\">")?;
                for (key, value) in claim["model"].as_mapping().into_iter().flatten() {
                    write!(
                        html,
                        "<dt>{}</dt><dd>{}</dd>",
                        escape(&yaml_text(key)),
                        self.prose(&yaml_text(value))
                    )?;
                }
                html.push_str("</dl>");
            }
            write!(
                html,
                "<section data-appendix-part=\"proof\"><h5>{reason}</h5>"
            )?;
            if !premises.is_empty() {
                write!(html, "<p>前提　{}</p>", premises.join(" · "))?;
            }
            write!(html, "{}</section>", self.prose(string(claim, "reason")))?;
            if claim["origin"].is_mapping() {
                html.push_str(&self.origin(&claim["origin"])?);
            }
            if !users.is_empty() {
                write!(html, "<p>参照先　{}</p>", users.join(" · "))?;
            }
            html.push_str("</article>");
        }
        Ok(html)
    }

    fn code_excerpt(&self, link: &Yaml) -> Result<String> {
        let id = string(link, "card");
        let card = self.root.card(id).context("READER-CODE: missing card")?;
        let code =
            check::code_lines(self.root, card)?.map_err(|message| anyhow::anyhow!("{message}"))?;
        let first = link["line"].as_i64().context("READER-CODE: first line")?;
        ensure!(
            !self.route_only
                || link
                    .get("through")
                    .is_none_or(|value| value.as_i64().is_some()),
            "READER-CODE: invalid last line for {id}"
        );
        let last = link["through"].as_i64().unwrap_or(first);
        ensure!(
            code.first <= first && first <= last && last <= code.last,
            "READER-CODE: invalid range for {id}"
        );
        let text =
            code.lines[(first - code.first) as usize..=(last - code.first) as usize].join("\n");
        Ok(format!("<p><a href=\"code.html#c-{id}-L{first}\">{} {first}–{last}行</a></p><pre><code>{}</code></pre>",
            escape(&card.text("title", id)), escape(&text)))
    }

    fn step(&mut self, step: &Step<'_>, outside: &mut String) -> Result<String> {
        let walk = &step.link["walkthrough"];
        let id = step.passage.id;
        let anchor = step.anchor();
        let entries: Vec<_> = self.claims.entries(id).cloned().collect();
        let claim = entries
            .iter()
            .find(|entry| entry["id"] == walk["claim"])
            .context("walkthrough claim")?;
        let claim_anchor = claim_id(id, string(claim, "id"));
        let mut sketches = String::new();
        for id_ref in sequence(&walk["math"]) {
            if let Some(entry) = entries.iter().find(|entry| entry["id"] == *id_ref) {
                write!(
                    sketches,
                    "<li>{}{}{}</li>",
                    self.claim_link(id, entry, true),
                    self.prose(string(entry, "point")),
                    self.prose(string(&walk["reading"], string(entry, "id")))
                )?;
            }
        }
        let mut bridge = self.prose(string(walk, "bridge"));
        if let Some(parts) = walk["bridge"].as_sequence() {
            let card = escape(string(step.link, "card"));
            for part in parts {
                let first = part["line"].as_i64().context("bridge line")?;
                let last = part["through"].as_i64().unwrap_or(first);
                let lines = if first == last {
                    first.to_string()
                } else {
                    format!("{first}–{last}")
                };
                write!(bridge, "<section id=\"{anchor}--bridge-{}\"><p><a href=\"code.html#c-{card}-L{first}\">{lines}行</a>",
                    escape(string(part, "id")))?;
                if let Some(target) = part.get("math") {
                    let entry = entries
                        .iter()
                        .find(|e| e["id"] == *target)
                        .context("bridge math")?;
                    write!(bridge, " · {}", self.claim_link(id, entry, true))?;
                }
                if let Some(target) = part.get("book") {
                    let source = items(step.passage.data)
                        .find(|l| l["role"] == "book" && l["key"] == *target)
                        .context("bridge book")?;
                    write!(bridge, " · 書籍 {}", escape(string(source, "card")))?;
                }
                write!(bridge, "</p>{}</section>", self.prose(string(part, "text")))?;
            }
        }
        let mut rows = String::new();
        for (index, row) in sequence(&walk["realization"]).enumerate() {
            let kind = string(row, "kind");
            let label = match kind {
                "equality" => "等式",
                "approximation" => "近似",
                "numerical" => "数値計算",
                "choice" => "選択",
                _ => kind,
            };
            let row_id = format!("{anchor}--realization-{}", index + 1);
            let limits = format!(
                "{}{}",
                self.prose(string(row, "error")),
                self.prose(string(row, "outside"))
            );
            write!(rows, "<tr id=\"{row_id}\" data-realization-kind=\"{}\"><td>{}</td><td>{}</td><td>{label}</td><td>{}</td><td>{limits}</td></tr>",
                escape(kind), self.prose(string(row, "math")), self.prose(string(row, "code")), self.prose(string(row, "holds")))?;
            if kind != "equality" {
                write!(
                    outside,
                    "<li><a href=\"#{row_id}\">{} ({})</a>　{label}　{limits}</li>",
                    step.number,
                    index + 1
                )?;
            }
        }
        let nav = if self.route_only {
            format!("<p><a href=\"#passage-{id}\">対応箇所</a></p>")
        } else {
            format!("<p><a href=\"#{id}\">通読</a> · <a href=\"#A-{id}\">付録 A</a></p>")
        };
        let mut output = format!(
            "<article class=\"method-step\" id=\"{anchor}\"><h4>{}　{}</h4>{nav}",
            step.number,
            link_title(self.root, step.link)
        );
        if let Some(purpose) = walk["purpose"].as_str() {
            write!(
                output,
                "<section data-step-part=\"purpose\"><h5>目的</h5>{}</section>",
                self.prose(purpose)
            )?;
        }
        write!(output, concat!(
            "<section data-step-part=\"sketch\"><h5>証明の筋</h5><ul>{}</ul></section>",
            "<section data-step-part=\"claim\" id=\"{}\"><h5>コードの主張</h5>{}{}</section>",
            "<section data-step-part=\"realization\"><h5>定理と計算の対応</h5>",
            "<table class=\"realization\"><thead><tr><th>数学の側</th><th>計算の側</th><th>種類</th><th>実装で満たす仮定</th><th>範囲外・誤差</th></tr></thead><tbody>{}</tbody></table></section>",
            "<section data-step-part=\"bridge\"><h5>つながりの証明</h5>{}</section>"
        ), sketches, claim_anchor, self.prose(string(claim, "statement")), self.prose(string(claim, "reason")), rows, bridge)?;
        let card = self
            .root
            .card(string(step.link, "card"))
            .context("walkthrough card")?;
        let design = string(step.link, "design");
        let heading = if design.is_empty() {
            "別の導出".to_owned()
        } else {
            format!("別の導出/{design}")
        };
        if let Some((_, text)) = card.sections.iter().find(|(name, _)| *name == heading) {
            write!(
                output,
                "<section data-step-part=\"alternative\"><h5>別の導出と計算</h5>{}</section>",
                self.prose(text)
            )?;
        }
        write!(
            output,
            "<section data-step-part=\"code\"><h5>実コード</h5>{}</section></article>",
            self.code_excerpt(step.link)?
        )?;
        Ok(output)
    }

    fn figure(
        &mut self,
        passage: &Passage<'_>,
        link: &'a Yaml,
        view: FigureView,
    ) -> Result<String> {
        let id = string(link, "card");
        let card = self.root.card(id).context("figure card")?;
        let title = link_title(self.root, link);
        let anchor = if self.route_only {
            let index = items(passage.data)
                .position(|item| std::ptr::eq(item, link))
                .context("READER-FIGURE: missing passage link")?;
            format!("passage-{}--figure-{index}", passage.id)
        } else {
            link["anchor"]
                .as_str()
                .map_or_else(|| format!("{}-{id}", passage.id), str::to_owned)
        };
        let source = card_link(id, "図の出典と参照箇所");
        if !self.figures.contains_key(id) {
            let Some(file) = card.get("image").as_str() else {
                self.warnings
                    .insert(format!("READER-FIGURE {id}: image が未指定"));
                return Ok(format!("<p>{title}　画像なし · {source}</p>"));
            };
            let image = if self.route_only {
                self.preview
                    .route_figure(id)
                    .map(|figure| (figure.bytes.clone(), figure.format, figure.dimensions))
            } else {
                let path = paths::local(&self.root.path, &self.root.path, file)?;
                if path.is_file() && translation::is_raster(&path) {
                    let bytes = fs::read(&path)?;
                    let format = image::guess_format(&bytes)
                        .with_context(|| format!("READER-FIGURE {id}: unsupported image bytes"))?;
                    let dimensions =
                        image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
                            .into_dimensions()
                            .with_context(|| format!("READER-FIGURE {id}: invalid image"))?;
                    Some((bytes, format, dimensions))
                } else {
                    None
                }
            };
            let Some((bytes, format, (width, height))) = image else {
                self.warnings
                    .insert(format!("READER-FIGURE {id}: 画像がないか未対応の形式"));
                return Ok(format!("<p>{title}　画像なし · {source}</p>"));
            };
            let ext = match format {
                image::ImageFormat::Png => "png",
                image::ImageFormat::Jpeg => "jpg",
                image::ImageFormat::Gif => "gif",
                image::ImageFormat::WebP => "webp",
                _ => bail!("READER-FIGURE {id}: unsupported image encoding"),
            };
            let edition = if self.route_only {
                paths::Edition::RouteOnly
            } else {
                paths::Edition::Full
            };
            let asset = format!("{}/{id}.{ext}", edition.asset_dir());
            self.artifacts.insert(asset.clone(), bytes);
            self.figures.insert(id, (asset, width, height));
        }
        let (asset, width, height) = &self.figures[id];
        let panel = escape(string(link, "panel"));
        let alt = escape(&card.text("alt", id));
        let mut image = format!("<img src=\"{asset}\" alt=\"{alt}［{panel}］\" width=\"{width}\" height=\"{height}\" loading=\"lazy\"");
        if let Some(crop) = link["crop"].as_sequence() {
            let coords: Vec<_> = crop.iter().filter_map(Yaml::as_u64).collect();
            let &[left, top, right, bottom] = coords.as_slice() else {
                bail!("READER-FIGURE {id}: invalid crop")
            };
            ensure!(
                right <= u64::from(*width)
                    && bottom <= u64::from(*height)
                    && left < right
                    && top < bottom,
                "READER-FIGURE {id}: crop exceeds image bounds"
            );
            let w = (right - left) as f64;
            let h = bottom - top;
            write!(
                image,
                " style=\"width:{}%;margin-left:-{}%;transform:translateY(-{}%)\"></div>",
                f64::from(*width) * 100.0 / w,
                left as f64 * 100.0 / w,
                top as f64 * 100.0 / f64::from(*height)
            )?;
            image = format!("<div class=\"figure-frame\" style=\"max-width:{w}px;aspect-ratio:{w}/{h}\">{image}");
        } else {
            image.push('>');
        }
        let mut caption = self.prose(string(link, "caption"));
        for (name, text) in &card.sections {
            if matches!(name.as_str(), "キャプション" | "Caption") {
                caption.push_str(&self.prose(text));
            }
        }
        let cue = self.prose(string(link, "text"));
        Ok(match view {
            FigureView::Faithful => format!("<details id=\"{anchor}\" class=\"source-figure\"><summary>{title}を表示</summary>{image}{caption}<p>{source}</p></details>"),
            FigureView::Main | FigureView::Proof => {
                let suffix = if matches!(view, FigureView::Proof) { "--reading" } else { "" };
                let figure = format!("<figure class=\"passage-figure\" id=\"{anchor}{suffix}\">{image}<figcaption><strong>{title}</strong> {panel}{cue}{caption}<p>{source}</p></figcaption></figure>");
                if matches!(view, FigureView::Proof) && self.fold_evidence()? {
                    format!("<details class=\"evidence\"><summary>{title} {panel}</summary>{figure}</details>")
                } else {
                    figure
                }
            }
        })
    }
}

fn string_from<'a>(value: &'a Yaml, fallback: &'a str) -> &'a str {
    value.as_str().unwrap_or(fallback)
}

fn link_title_text(root: &Root, link: &Yaml) -> String {
    let id = string(link, "card");
    link["code_title"]
        .as_str()
        .or_else(|| link["label"].as_str())
        .map(str::to_owned)
        .or_else(|| root.card(id).map(|card| card.text("title", id)))
        .unwrap_or_else(|| id.to_owned())
}

fn link_title(root: &Root, link: &Yaml) -> String {
    escape(&link_title_text(root, link))
}
