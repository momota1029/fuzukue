//! Card operations and vocabulary checks from the upstream writing harness.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::{legacy_harness_yaml, legacy_yaml_repr as yaml_repr, split_frontmatter};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use serde_yaml::{Mapping, Value as Yaml};
use sha2::{Digest, Sha256};

use super::{create, files, hash, normalize_space, portable_path, read, reachable, resolve, Args, Spec};
use crate::research_harness::ASSETS;

mod anchor;
mod build;
mod check;
mod editor;
mod html;
mod hook;
mod load;
mod paper;
mod render;
mod structure;
mod style;
mod typeset;
mod xref;

const FACTS: &[&str] = &["definition", "theorem", "proposition", "lemma", "corollary", "remark"];
const STATUSES: &[&str] = &["stated", "drafted", "gap-free", "verified", "lean"];
const TEMPLATE: &str = "writing-harness/assets/template/";
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9-]*$").unwrap());
static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]]+)\]\]").unwrap());
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x60[^\x60]*\x60").unwrap());

struct Harness {
    root: PathBuf,
    workspace: PathBuf,
    cfg: toml::Table,
    hook_outputs: Option<hook::Outputs>,
}

// Recognize only the historical Method fingerprint invocation. Convert
// it to data, never execute the configured interpreter or script. The
// existing method_root resolver still applies the workspace boundary.
fn normalize_method_sources(cfg: &mut toml::Table) {
    let Some(sources) = cfg.get_mut("evidence").and_then(toml::Value::as_table_mut) else { return };
    for source in sources.iter_mut().filter_map(|(_, value)| value.as_table_mut()) {
        if source.len() != 1 { continue; }
        let Some(argv) = source.get("command").and_then(toml::Value::as_array) else { continue };
        let Some(words) = argv.iter().map(toml::Value::as_str).collect::<Option<Vec<_>>>() else { continue };
        let (script, dir) = match words.as_slice() {
            ["{python}", "-B", script, "--root", dir, "fingerprints"]
            | ["{python}", script, "--root", dir, "fingerprints"] => (*script, *dir),
            _ => continue,
        };
        if !Path::new(script).ends_with("method-harness/scripts/method.py")
            || dir.is_empty() || Path::new(dir).is_absolute() || dir.starts_with('-') {
            continue;
        }
        let value = toml::Value::String(dir.to_owned());
        source.remove("command");
        source.insert("method_root".into(), value);
    }
}

impl Harness {
    fn load(root: Option<&Path>) -> Result<Self> {
        let root = match root.filter(|path| !path.as_os_str().is_empty()) {
            Some(path) => resolve(path)?,
            None => std::env::current_dir()?.canonicalize()?.ancestors()
                .find(|path| path.join("harness.toml").exists()).map(Path::to_path_buf)
                .context("no harness.toml here or above; pass --root or run \x60fuzukue-server research-harness writing init DIR\x60")?,
        };
        let config = root.join("harness.toml");
        let mut cfg: toml::Table = if config.exists() { read_toml(&config)? } else { toml::Table::new() };
        normalize_method_sources(&mut cfg);
        let workspace = match cfg.get("workspace").and_then(toml::Value::as_str).filter(|value| !value.is_empty()) {
            Some(path) => resolve(&root.join(path))?,
            None => root.ancestors().find(|path| path.join("fuzukue.toml").is_file())
                .or_else(|| root.ancestors().find(|path| path.join(".git").exists()))
                .unwrap_or(&root).to_path_buf(),
        };
        Ok(Self { root, workspace, cfg, hook_outputs: None })
    }

    fn path(&self, key: &str, default: &str) -> PathBuf {
        self.root.join(self.cfg.get(key).and_then(toml::Value::as_str)
            .filter(|value| !value.is_empty()).unwrap_or(default))
    }

    fn setting<'a>(&'a self, name: &str, default: &'a str) -> &'a str {
        self.cfg.get(name).and_then(toml::Value::as_str).unwrap_or(default)
    }

    fn language(&self) -> &str {
        self.setting("language", "en")
    }

    fn title<'a>(&'a self, structure: Option<&'a structure::Structure>, default: &'a str) -> &'a str {
        structure.map(|structure| structure.title.as_str()).filter(|title| !title.is_empty())
            .or_else(|| self.cfg.get("title").and_then(toml::Value::as_str).filter(|title| !title.is_empty()))
            .unwrap_or(default)
    }

    fn publish(&self, path: &Path, output: &str, text: &str, source: &str, sections: Option<i64>) -> Result<()> {
        if let Some(outputs) = &self.hook_outputs {
            hook::publish(self, outputs, path, text.as_bytes(), source)?;
        } else {
            fs::create_dir_all(path.parent().context("output has no parent directory")?)?;
            fs::write(path, text).with_context(|| format!("write {}", path.display()))?;
        }
        self.write_stamp(output, source, None, Some(hash(text)), sections)?;
        println!("-> {}", self.relative(path)?);
        Ok(())
    }

    fn write_stamp(&self, output: &str, source: &str, ok: Option<bool>, digest: Option<String>, sections: Option<i64>) -> Result<()> {
        #[derive(Serialize)]
        struct Stamp<'a> {
            output: &'a str,
            source: &'a str,
            time: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            ok: Option<bool>,
            #[serde(skip_serializing_if = "Option::is_none")]
            digest: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            sections: Option<i64>,
        }
        let time = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        self.save_stamp(output, &Stamp { output, source, time, ok, digest, sections })
    }

    fn save_stamp(&self, output: &str, stamp: &impl Serialize) -> Result<()> {
        let directory = self.path("paper_dir", "paper").join(".build-stamps");
        fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{}.json", hash(output)));
        let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
        serde_json::to_writer(&mut temporary, stamp)?;
        if let Some(outputs) = &self.hook_outputs {
            editor::scoped(&self.root, path.strip_prefix(&self.root)?)?;
            match outputs.get(&path).context("unexpected build stamp")? {
                Some(previous) => ensure!(&hash(fs::read(&path)?) == previous, "stamp changed during build"),
                None => {
                    temporary.persist_noclobber(&path).with_context(|| format!("write {}", path.display()))?;
                    return Ok(());
                }
            }
        }
        temporary.persist(&path).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }

    fn card_files(&self) -> Result<Vec<PathBuf>> {
        files(&self.path("cards_dir", "cards"), "*/*.md")
    }

    fn relative(&self, path: &Path) -> Result<String> {
        let path = resolve(path)?;
        Ok(portable_path(path.strip_prefix(&self.workspace).unwrap_or(&path)))
    }

    fn cards(&self) -> Result<(Vec<WritingCard>, Vec<String>)> {
        self.parse_cards(self.card_files()?, read)
    }

    fn parse_cards(
        &self, paths: Vec<PathBuf>, mut source: impl FnMut(&Path) -> Result<String>,
    ) -> Result<(Vec<WritingCard>, Vec<String>)> {
        let mut seen = HashSet::new();
        let mut cards = Vec::new();
        let mut errors = Vec::new();
        for path in paths {
            let card = match source(&path).and_then(|text| WritingCard::parse(&path, &text)) {
                Ok(card) => card,
                Err(error) => {
                    errors.push(error.to_string());
                    continue;
                }
            };
            let id = &card.id;
            if !ID.is_match(id) {
                errors.push(format!("{}: bad or missing id", self.relative(&path)?));
                continue;
            }
            if !seen.insert(id.clone()) {
                errors.push(format!("{}: duplicate id {id}", self.relative(&path)?));
                continue;
            }
            if path.file_stem().is_none_or(|stem| stem != id.as_str()) {
                errors.push(format!("{}: file name differs from id {id}", self.relative(&path)?));
            }
            cards.push(card);
        }
        Ok((cards, errors))
    }

    fn stamps(&self) -> Result<BTreeMap<String, Json>> {
        let mut stamps = BTreeMap::new();
        for path in files(&self.path("paper_dir", "paper").join(".build-stamps"), "*.json")? {
            if let Some(stamp) = read(&path).ok().and_then(|text| serde_json::from_str::<Json>(&text).ok()) {
                if let Some(output) = stamp["output"].as_str() {
                    stamps.insert(output.to_owned(), stamp);
                }
            }
        }
        Ok(stamps)
    }

    fn source_hash(&self) -> Result<String> {
        let mut paths = self.card_files()?;
        for (key, default) in [
            ("structure", "structure.yaml"), ("", "harness.toml"), ("", "style.toml"),
            ("preamble", ""), ("macros", "macros.tex"), ("bibliography", ""),
        ] {
            let path = self.path(key, default);
            if path.is_file() {
                paths.push(path);
            }
        }
        let mut digest = Sha256::new();
        for path in paths {
            let relative = path.strip_prefix(&self.root).unwrap_or(&path);
            digest.update(relative.to_string_lossy().as_bytes());
            digest.update(b"\0");
            digest.update(fs::read(path)?);
            digest.update(b"\0");
        }
        Ok(format!("{:x}", digest.finalize())[..16].to_owned())
    }
}

pub(super) fn fingerprints(path: &Path) -> Result<BTreeMap<String, String>> {
    ensure!(editor::scoped(path, Path::new("harness.toml"))?.is_file(), "missing writing harness.toml");
    let h = Harness::load(Some(path))?;
    let directory = editor::configured_path(&h, "cards_dir", "cards")?;
    ensure!(directory == h.root.join("cards"), "literature export requires the cards directory");
    let (cards, errors) = h.parse_cards(editor::card_paths(&directory)?, read)?;
    ensure!(errors.is_empty(), "cannot fingerprint unreadable or ambiguous cards");
    Ok(cards.into_iter().filter(|c| c.is_fact()).map(|c| {
        let value = c.fingerprint();
        (c.id, value)
    }).collect())
}

fn locale(language: &str) -> &'static toml::Table {
    static LOCALES: LazyLock<BTreeMap<String, toml::Table>> = LazyLock::new(|| {
        toml::from_str(include_str!("../../../../../skills/writing-harness/assets/native.toml"))
            .expect("bundled writing harness locale")
    });
    &LOCALES[if language == "ja" { "ja" } else { "en" }]
}

fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    toml::from_str(&read(path)?).with_context(|| format!("parse TOML {}", path.display()))
}

pub(super) struct WritingCard {
    pub(super) id: String,
    pub(super) kind: String,
    path: PathBuf,
    body: String,
    sections: HashMap<String, String>,
    meta: Mapping,
}

pub(super) fn frontmatter(text: &str) -> Option<(&str, &str)> {
    static FRONT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)\A---\n(.*?)\n---\n?(.*)\z").unwrap());
    let parts = FRONT.captures(text)?;
    Some((parts.get(1)?.as_str(), parts.get(2)?.as_str()))
}

impl WritingCard {
    fn parse(path: &Path, text: &str) -> Result<Self> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let (front, body) = frontmatter(text).with_context(|| format!("{name}: missing YAML front matter"))?;
        let value = legacy_harness_yaml(front)?;
        let meta = match value {
            Yaml::Mapping(meta) => meta,
            value if !truthy(&value) => Mapping::new(),
            _ => bail!("{name}: front matter is not a mapping"),
        };
        let body = body.to_owned();
        let mut sections = HashMap::<String, String>::new();
        let mut current = None;
        for line in body.split_inclusive('\n') {
            if let Some(heading) = line.strip_prefix("## ").map(str::trim_end).filter(|s| !s.is_empty()) {
                current = Some(heading);
                sections.insert(heading.to_owned(), String::new());
            } else if let Some(section) = current {
                sections.get_mut(section).unwrap().push_str(line);
            }
        }
        let id = meta.get("id").and_then(Yaml::as_str).unwrap_or_default().to_owned();
        let kind = meta.get("kind").and_then(Yaml::as_str).unwrap_or_default().to_owned();
        Ok(Self { id, kind, path: path.to_path_buf(), body, sections, meta })
    }

    pub(super) fn get(&self, field: &str) -> &Yaml {
        self.meta.get(field).unwrap_or(&Yaml::Null)
    }

    fn text<'a>(&'a self, field: &str, default: &'a str) -> &'a str {
        self.get(field).as_str().filter(|text| !text.is_empty()).unwrap_or(default)
    }

    fn declared(&self, field: &str) -> impl Iterator<Item = &str> {
        self.get(field).as_sequence().into_iter().flatten().filter_map(Yaml::as_str)
    }

    pub(super) fn is_fact(&self) -> bool {
        FACTS.contains(&self.kind.as_str())
    }

    fn is_proposition(&self) -> bool {
        matches!(self.kind.as_str(), "theorem" | "proposition" | "lemma" | "corollary")
    }

    fn label(&self) -> String {
        self.get("label").as_str().filter(|label| !label.is_empty())
            .map_or_else(|| format!("card:{}", self.id), str::to_owned)
    }

    pub(super) fn section(&self, name: &str) -> &str {
        self.sections.get(name).map_or("", |text| text.trim())
    }

    pub(super) fn fingerprint(&self) -> String {
        hash(normalize_space(&format!("{}\n{}", self.section("Statement"), self.section("Proof"))))[..8].to_owned()
    }
}

fn yaml_display(value: &Yaml) -> String {
    match value {
        Yaml::Null => "None".to_owned(),
        Yaml::Bool(value) => if *value { "True" } else { "False" }.to_owned(),
        Yaml::String(value) => value.clone(),
        Yaml::Number(value) => value.to_string(),
        _ => yaml_repr(value),
    }
}

fn truthy(value: &Yaml) -> bool {
    match value {
        Yaml::Null => false,
        Yaml::Bool(value) => *value,
        Yaml::Number(value) => value.as_f64() != Some(0.0),
        Yaml::String(value) => !value.is_empty(),
        Yaml::Sequence(value) => !value.is_empty(),
        Yaml::Mapping(value) => !value.is_empty(),
        Yaml::Tagged(value) => truthy(&value.value),
    }
}

pub(super) fn load_fact(root: &Path, id: &str) -> Result<Option<WritingCard>> {
    let harness = Harness::load(Some(root))?;
    let matches = files(&harness.path("cards_dir", "cards"), &format!("*/{id}.md"))?;
    if let [path] = matches.as_slice() {
        Ok(Some(WritingCard::parse(path, &read(path)?)?))
    } else {
        Ok(None)
    }
}

pub(super) fn spec(command: &str) -> Option<Spec> {
    Some(match command {
        "init" => Spec::new("DIR", 1, 1, &[], &[]),
        "check" => Spec::new("[--json]", 0, 0, &[], &["--json"]),
        "render" => Spec::new("[--sections N] [--out NAME]", 0, 0, &["--sections", "--out"], &[]),
        "build" => Spec::new("[--no-pdf | --typeset ENGINE [--incremental] | --verify-pdf]", 0, 0, &["--typeset"], &["--no-pdf", "--verify-pdf", "--incremental"]),
        "watch" => Spec::new("--no-pdf [--once]", 0, 0, &[], &["--no-pdf", "--once"]),
        "hook" => Spec::new("--no-pdf", 0, 0, &[], &["--no-pdf"]),
        "anchor" => Spec::new("ID [--revision SHA256]", 1, 1, &["--revision"], &[]),
        "load" => Spec::new("[--json]", 0, 0, &[], &["--json"]),
        "exemplar" => Spec::new("[FILES...] [-n N] [--min COUNT]", 0, usize::MAX, &["-n", "--min"], &[]),
        "fingerprints" | "graph" | "status" | "read" | "html" => Spec::new("", 0, 0, &[], &[]),
        "impact" => Spec::new("ID...", 1, usize::MAX, &[], &[]),
        "terms" => Spec::new("[FILE] [--assumed PROFILE] [--json]", 0, 1, &["--assumed"], &["--json"]),
        "new" => Spec::new("KIND ID [--title TITLE] [--requires IDS] [--explains IDS]",
            2, 2, &["--title", "--requires", "--explains"], &[]),
        _ => return editor::spec(command),
    })
}

pub(super) fn run(command: &str, root: Option<&Path>, args: &Args<'_>) -> Result<i32> {
    if editor::spec(command).is_some() {
        return editor::run(command, root, args);
    }
    if command == "init" {
        init(Path::new(args.pos[0]))?;
        return Ok(0);
    }
    if command == "new" && kind_dir(args.pos[0]).is_none() {
        eprintln!("Usage: fuzukue-server research-harness writing new KIND ID [--title TITLE] [--requires IDS] [--explains IDS]");
        eprintln!("Invalid card kind {:?}. Choose: corollary, definition, explanation, lemma, proposition, remark, theorem.", args.pos[0]);
        return Ok(2);
    }
    if command == "hook" {
        ensure!(root.is_some() && args.flags.contains("--no-pdf"),
            "use an explicit --root and hook --no-pdf for a trusted writing project");
        return hook::run(root);
    }
    if command == "watch" {
        ensure!(root.is_some() && args.flags.contains("--no-pdf"),
            "use an explicit --root and watch --no-pdf for a trusted writing project");
        return hook::watch(root, args.flags.contains("--once"));
    }
    let incremental = args.flags.contains("--incremental");
    ensure!(!incremental || args.get("--typeset").is_some(), "--incremental requires --typeset ENGINE");
    if command == "build" && (args.get("--typeset").is_some() || args.flags.contains("--verify-pdf")) {
        ensure!(!args.flags.contains("--no-pdf") && !(args.get("--typeset").is_some() && args.flags.contains("--verify-pdf")),
            "choose only one of --no-pdf, --typeset ENGINE and --verify-pdf");
        return typeset::run(root.context("use an explicit --root for a trusted writing project")?, args.get("--typeset"), incremental);
    }
    let h = Harness::load(root)?;
    if command == "terms" {
        return terms(&h, args);
    }
    let sections = match args.get("--sections").map(str::parse::<i64>).transpose() {
        Ok(sections) => sections,
        Err(_) => {
            eprintln!("--sections requires an integer");
            return Ok(2);
        }
    };
    let source = if matches!(command, "build" | "render" | "read" | "html") {
        h.source_hash()?
    } else {
        String::new()
    };
    let (cards, errors) = h.cards()?;
    match command {
        "check" => return check::command(&h, &cards, errors, args.flags.contains("--json")),
        "render" => render::render(
            &h, &cards, &structure::Structure::load(&h)?.context("no structure.yaml")?,
            args.get("--out").unwrap_or("cards.tex"), sections, &source,
        )?,
        "build" => return build::build(&h, &cards, errors, args.flags.contains("--no-pdf"), &source),
        "read" => html::reader(&h, &cards, &structure::Structure::load(&h)?.context("no structure.yaml")?, &source)?,
        "html" => html::viewer(&h, &cards, errors, structure::Structure::load(&h)?.as_ref(), &source)?,
        "anchor" => {
            ensure!(errors.is_empty(), "cannot anchor with unreadable or ambiguous cards: {}", errors.join(", "));
            anchor::anchor(&h, &cards, args.pos[0], args.get("--revision"))?;
        }
        "load" => load::command(&cards, args.flags.contains("--json"))?,
        "exemplar" => return style::compare(&h, &cards, args),
        "fingerprints" => {
            ensure!(errors.is_empty(), "cannot fingerprint unreadable or ambiguous cards");
            let values: BTreeMap<_, _> = cards.iter().filter(|card| card.is_fact())
                .map(|card| (&card.id, card.fingerprint())).collect();
            println!("{}", serde_json::to_string_pretty(&values)?);
        }
        "status" => status(&h, &cards)?,
        "graph" => graph(&h, &cards)?,
        "impact" => impact(&cards, &args.pos)?,
        "new" => new_card(&h, &cards, args)?,
        _ => unreachable!(),
    }
    Ok(0)
}

fn init(dest: &Path) -> Result<()> {
    let dest = resolve(dest)?;
    fs::create_dir_all(&dest)?;
    let files = ASSETS.iter().filter_map(|(name, contents)| {
        name.strip_prefix(TEMPLATE).map(|name| (name, contents))
    }).collect::<BTreeMap<_, _>>();
    let clash = files.keys().copied().filter(|name| dest.join(name).exists()).collect::<Vec<_>>();
    ensure!(clash.is_empty(), "refusing to overwrite in {}: {}", dest.display(), clash.join(", "));
    for (name, contents) in files {
        create(&dest.join(name), contents)?;
    }
    for directory in ["def", "prop", "expl"] {
        fs::create_dir_all(dest.join("cards").join(directory))?;
    }
    println!("harness created in {}", dest.display());
    Ok(())
}

fn status(h: &Harness, cards: &[WritingCard]) -> Result<()> {
    for status in STATUSES {
        let count = cards.iter().filter(|entry| {
            entry.is_fact() && entry.get("status").as_str() == Some(status)
        }).count();
        println!("{status:9} {count:3}");
    }
    let explanations = cards.iter().filter(|entry| entry.kind == "explanation").count();
    println!("explanations {explanations}");
    if h.stamps()?.is_empty() {
        println!("outputs: not built yet (run build)");
    } else {
        let stale = check::outdated(h)?.len();
        if stale == 0 {
            println!("outputs: up to date");
        } else {
            println!("outputs: {stale} outdated (run build)");
        }
    }
    let mut questions = cards.iter().flat_map(|entry| entry.declared("questions")
        .map(|question| (entry.id.as_str(), question))).peekable();
    if questions.peek().is_some() {
        println!("\nopen questions:");
        for (id, question) in questions {
            println!("  [{id}] {question}");
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Coverage {
    status: &'static str,
    note: &'static str,
}

#[derive(Serialize)]
struct Export<'a> {
    schema_version: u32,
    scope: &'static str,
    coverage: Coverage,
    nodes: Vec<Node<'a>>,
}

#[derive(Serialize)]
struct Node<'a> {
    id: &'a str,
    kind: &'static str,
    statement: String,
    source: Source,
    requires: BTreeSet<&'a str>,
}

#[derive(Serialize)]
struct Source {
    path: String,
    locator: &'static str,
}

fn graph(h: &Harness, cards: &[WritingCard]) -> Result<()> {
    let cards = cards.iter().map(|entry| (entry.id.as_str(), entry)).collect::<BTreeMap<_, _>>();
    let mut nodes = Vec::new();
    for (id, card) in &cards {
        if !card.is_fact() {
            continue;
        }
        let kind = match card.kind.as_str() {
            "definition" => "definition",
            "lemma" => "lemma",
            _ => "theorem",
        };
        let statement = normalize_space(card.section("Statement"));
        let statement = if statement.is_empty() { id.to_string() } else { statement };
        nodes.push(Node {
            id,
            kind,
            statement,
            source: Source {
                path: h.relative(&card.path)?,
                locator: "## Statement and ## Proof",
            },
            requires: card.declared("requires").filter(|target| cards.contains_key(target)).collect(),
        });
    }
    let export = Export {
        schema_version: 1,
        scope: "All fact cards of the harness.",
        coverage: Coverage {
            status: "partial",
            note: "Generated from card requires lists by cards.py graph; edges are as declared in the cards.",
        },
        nodes,
    };
    let out = h.path("graph", "dependencies.yaml");
    fs::write(&out, serde_yaml::to_string(&export)?).with_context(|| format!("write {}", out.display()))?;
    println!("{} nodes -> {}", export.nodes.len(), h.relative(&out)?);
    Ok(())
}

fn impact(cards: &[WritingCard], ids: &[&str]) -> Result<()> {
    let present = cards.iter().map(|entry| entry.id.as_str()).collect::<HashSet<_>>();
    for id in ids {
        ensure!(present.contains(id), "unknown card {id}");
    }
    let (facts, explanations) = affected(cards, ids);
    println!("facts to recheck: {}", facts.into_iter().collect::<Vec<_>>().join(", "));
    let explanations = explanations.into_iter().collect::<Vec<_>>().join(", ");
    println!("explanations to reread: {}", if explanations.is_empty() { "-" } else { &explanations });
    Ok(())
}

fn affected<'a>(cards: &'a [WritingCard], ids: &[&'a str]) -> (BTreeSet<&'a str>, BTreeSet<&'a str>) {
    let mut reverse: HashMap<&str, Vec<&str>> = HashMap::new();
    for entry in cards {
        for id in entry.declared("requires") {
            reverse.entry(id).or_default().push(&entry.id);
        }
    }
    let facts = reachable(ids.iter().copied(), |id| reverse.get(id).cloned().unwrap_or_default(), true)
        .into_iter().collect::<BTreeSet<_>>();
    let explanations = cards.iter().filter(|entry| entry.kind == "explanation"
        && entry.declared("explains").any(|id| facts.contains(id)))
        .map(|entry| entry.id.as_str()).collect::<BTreeSet<_>>();
    (facts, explanations)
}

fn kind_dir(kind: &str) -> Option<&'static str> {
    match kind {
        "definition" => Some("def"),
        "explanation" => Some("expl"),
        "corollary" | "lemma" | "proposition" | "remark" | "theorem" => Some("prop"),
        _ => None,
    }
}

fn new_card(h: &Harness, cards: &[WritingCard], args: &Args<'_>) -> Result<()> {
    let (kind, id) = (args.pos[0], args.pos[1]);
    let directory = kind_dir(kind).expect("validated kind");
    ensure!(ID.is_match(id), "bad id '{id}': lowercase letters, digits and hyphens, starting with a letter");
    let cards = cards.iter().map(|entry| (entry.id.as_str(), entry)).collect::<HashMap<_, _>>();
    ensure!(!cards.contains_key(id) && !h.card_files()?.iter().any(|path| path.file_stem().is_some_and(|stem| stem == id)),
        "card {id} exists");

    let csv = |flag| args.get(flag).unwrap_or("").split(',').map(str::trim).filter(|id| !id.is_empty()).collect::<Vec<_>>();
    let requires = csv("--requires");
    let explains = csv("--explains");
    for target in requires.iter().chain(&explains) {
        ensure!(cards.contains_key(target) || target.contains(':'), "unknown card {target}");
    }
    let anchors = explains.iter().map(|target| {
        let card = cards.get(target).with_context(|| format!("unknown explained card {target}"))?;
        let fingerprint = card.fingerprint();
        // Legacy YAML resolves all-digit hashes as numbers, including octal.
        if fingerprint.bytes().all(|b| b.is_ascii_digit()) {
            Ok(format!("{target}: '{fingerprint}'"))
        } else {
            Ok(format!("{target}: {fingerprint}"))
        }
    }).collect::<Result<Vec<_>>>()?.join(", ");
    let path = h.path("cards_dir", "cards").join(directory).join(format!("{id}.md"));
    let title = args.get("--title").unwrap_or("").replace('\'', "''");
    let text = card_template(h, kind)?
        .replace("{id}", id)
        .replace("{kind}", kind)
        .replace("{title}", &title)
        .replace("{requires}", &format!("[{}]", requires.join(", ")))
        .replace("{explains}", &format!("[{}]", explains.join(", ")))
        .replace("{anchors}", &format!("{{{anchors}}}"));
    // Upstream allows a template with mapping metadata even if it omits an ID.
    let (front, _) = split_frontmatter(&text).with_context(|| format!("{id}.md: missing YAML front matter"))?;
    ensure!(matches!(serde_yaml::from_str::<Yaml>(front)?, Yaml::Mapping(_) | Yaml::Null),
        "{id}.md: front matter is not a mapping");
    fs::create_dir_all(path.parent().expect("card directory"))?;
    create(&path, text)?;
    println!("-> {} (add it to structure.yaml to show it in the paper)", h.relative(&path)?);
    Ok(())
}

fn card_template(h: &Harness, kind: &str) -> Result<String> {
    let base = match kind {
        "corollary" | "lemma" | "proposition" | "theorem" => "proposition",
        _ => kind,
    };
    for name in [kind, base] {
        let path = h.root.join("templates").join(format!("{name}.md"));
        if path.exists() {
            return read(&path);
        }
    }
    let lang = if h.cfg.get("language").and_then(toml::Value::as_str) == Some("ja") { "ja" } else { "en" };
    let name = format!("writing-harness/assets/card-templates/{lang}/{base}.md");
    ASSETS.iter().find_map(|(asset, bytes)| (*asset == name).then_some(*bytes))
        .with_context(|| format!("no template for {kind}"))
        .and_then(|bytes| Ok(std::str::from_utf8(bytes)?.to_owned()))
}

#[derive(Default, Deserialize)]
struct Vocab {
    #[serde(default)]
    term: Vec<Term>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Term {
    name: String,
    draft: String,
    aliases: Vec<String>,
    standard: bool,
    kind: String,
    decided: bool,
    decided_name: String,
    note: String,
    card: String,
    #[serde(rename = "where")]
    location: String,
}

#[derive(Default, Serialize)]
struct TermGroups<'a> {
    unregistered: Vec<Usage<'a>>,
    undecided: Vec<Usage<'a>>,
    decided: Vec<Usage<'a>>,
    standard: Vec<Usage<'a>>,
    assumed: Vec<Usage<'a>>,
}

#[derive(Serialize)]
struct Usage<'a> {
    term: &'a str,
    lines: Vec<usize>,
    info: &'a str,
}

fn terms(h: &Harness, args: &Args<'_>) -> Result<i32> {
    let story = h.root.join(args.pos.first().copied().filter(|file| !file.is_empty()).unwrap_or("story.md"));
    let text = read(&story)?;
    let assumed = args.get("--assumed").filter(|file| !file.is_empty()).map(PathBuf::from)
        .or_else(|| h.cfg.get("assumed_profile").and_then(toml::Value::as_str)
            .filter(|file| !file.is_empty()).map(|file| h.root.join(file)));
    let assumed = match assumed {
        Some(path) => {
            let profile: Json = serde_json::from_str(&read(&path)?)
                .with_context(|| format!("parse JSON {}", path.display()))?;
            profile["assumed"].as_array().into_iter().flatten().filter_map(|row| row["term"].as_str())
                .filter(|term| !term.is_empty()).map(str::to_lowercase).collect::<HashSet<_>>()
        }
        None => HashSet::new(),
    };
    let path = h.path("vocab", "vocab.toml");
    let vocab: Vocab = if path.exists() { read_toml(&path)? } else { Vocab::default() };
    let mut index = HashMap::new();
    for term in &vocab.term {
        let name = if term.name.is_empty() { &term.draft } else { &term.name };
        for name in std::iter::once(name).chain(&term.aliases) {
            for part in name.split(['/', ',']).map(str::trim).filter(|part| !part.is_empty()) {
                index.insert(part.to_lowercase(), term);
            }
        }
    }
    let mut used = BTreeMap::new();
    for (n, line) in text.split(['\n', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{0085}', '\u{2028}', '\u{2029}']).enumerate() {
        for capture in MARK.captures_iter(&CODE.replace_all(line, "")) {
            used.entry(capture[1].trim().to_owned()).or_insert_with(Vec::new).push(n + 1);
        }
    }
    let mut groups = TermGroups::default();
    let count = used.len();
    for (term, lines) in &used {
        let key = term.to_lowercase();
        let (group, info) = match index.get(&key) {
            None if assumed.contains(&key) => (&mut groups.assumed, ""),
            None => (&mut groups.unregistered, ""),
            Some(metadata) if metadata.standard || metadata.kind == "standard" => (&mut groups.standard, metadata.note.as_str()),
            Some(metadata) => {
                let info = if metadata.card.is_empty() { &metadata.location } else { &metadata.card };
                if metadata.decided || !metadata.decided_name.is_empty() {
                    (&mut groups.decided, info.as_str())
                } else {
                    (&mut groups.undecided, info.as_str())
                }
            }
        };
        group.push(Usage { term, lines: lines.clone(), info });
    }
    let unregistered = groups.unregistered.len();
    if args.flags.contains("--json") {
        let mut out = io::BufWriter::new(io::stdout().lock());
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
        groups.serialize(&mut serde_json::Serializer::with_formatter(&mut out, formatter))?;
        writeln!(out)?;
        out.flush()?;
    } else {
        for (label, rows) in [
            ("unregistered (no definition)", &groups.unregistered),
            ("name undecided", &groups.undecided),
            ("defined / decided", &groups.decided),
            ("standard term", &groups.standard),
            ("assumed by the corpus (exposition-granularity)", &groups.assumed),
        ] {
            if rows.is_empty() {
                continue;
            }
            println!("[{label}]");
            for row in rows {
                let lines = row.lines.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
                let info = if row.info.is_empty() { String::new() } else { format!("  -- {}", row.info) };
                println!("  {}  (line {lines}){info}", row.term);
            }
        }
        println!("{count} terms; {unregistered} unregistered, {} undecided", groups.undecided.len());
    }
    Ok(i32::from(unregistered != 0))
}
