//! Card operations and vocabulary checks from the upstream writing harness.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::{parse_card, split_frontmatter, Card};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use serde_yaml::{Mapping, Value as Yaml};
use sha2::{Digest, Sha256};

use super::{create, files, hash, normalize_space, portable_path, read, reachable, resolve, Args, Spec};
use crate::research_harness::ASSETS;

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
}

impl Harness {
    fn load(root: Option<&Path>) -> Result<Self> {
        let root = match root.filter(|path| !path.as_os_str().is_empty()) {
            Some(path) => resolve(path)?,
            None => std::env::current_dir()?.canonicalize()?.ancestors()
                .find(|path| path.join("harness.toml").exists()).map(Path::to_path_buf)
                .context("no harness.toml here or above; pass --root or run \x60secretaire research-harness writing init DIR\x60")?,
        };
        let config = root.join("harness.toml");
        let cfg: toml::Table = if config.exists() { read_toml(&config)? } else { toml::Table::new() };
        let workspace = match cfg.get("workspace").and_then(toml::Value::as_str).filter(|value| !value.is_empty()) {
            Some(path) => resolve(&root.join(path))?,
            None => root.ancestors().find(|path| path.join("fuzukue.toml").is_file())
                .or_else(|| root.ancestors().find(|path| path.join(".git").exists()))
                .unwrap_or(&root).to_path_buf(),
        };
        Ok(Self { root, workspace, cfg })
    }

    fn path(&self, key: &str, default: &str) -> PathBuf {
        self.root.join(self.cfg.get(key).and_then(toml::Value::as_str)
            .filter(|value| !value.is_empty()).unwrap_or(default))
    }

    fn card_files(&self) -> Result<Vec<PathBuf>> {
        files(&self.path("cards_dir", "cards"), "*/*.md")
    }

    fn relative(&self, path: &Path) -> Result<String> {
        let path = resolve(path)?;
        Ok(portable_path(path.strip_prefix(&self.workspace).unwrap_or(&path)))
    }

    fn cards(&self) -> Result<Vec<WritingCard>> {
        let mut seen = HashSet::new();
        let mut cards = Vec::new();
        for path in self.card_files()? {
            if let Ok(card) = WritingCard::parse(&self.root, &path, &read(&path).unwrap_or_default()) {
                if ID.is_match(&card.card.id) && seen.insert(card.card.id.clone()) {
                    cards.push(card);
                }
            }
        }
        Ok(cards)
    }

    fn source_hash(&self) -> Result<String> {
        let mut paths = self.card_files()?;
        for (key, default) in [
            ("structure", "structure.yaml"), ("", "harness.toml"),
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

fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    toml::from_str(&read(path)?).with_context(|| format!("parse TOML {}", path.display()))
}

struct WritingCard {
    card: Card,
    meta: Mapping,
}

impl WritingCard {
    fn parse(root: &Path, path: &Path, text: &str) -> Result<Self> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let (front, _) = split_frontmatter(text)
            .with_context(|| format!("{name}: missing YAML front matter"))?;
        let meta = match serde_yaml::from_str(front)? {
            Yaml::Mapping(meta) => meta,
            Yaml::Null => Mapping::new(),
            _ => bail!("{name}: front matter is not a mapping"),
        };
        let card = parse_card(root, path, text)?;
        Ok(Self { card, meta })
    }

    fn declared(&self, field: &str) -> impl Iterator<Item = &str> {
        self.meta.get(field).and_then(Yaml::as_sequence).into_iter().flatten().filter_map(Yaml::as_str)
    }

    fn fingerprint(&self) -> String {
        let statement = self.card.statement.as_ref().map_or("", |part| &part.text);
        let proof = self.card.proof.as_ref().map_or("", |part| &part.text);
        hash(normalize_space(&format!("{statement}\n{proof}")))[..8].to_owned()
    }
}

pub(super) fn spec(command: &str) -> Option<Spec> {
    Some(match command {
        "init" => Spec::new("DIR", 1, 1, &[], &[]),
        "graph" | "status" => Spec::new("", 0, 0, &[], &[]),
        "impact" => Spec::new("ID...", 1, usize::MAX, &[], &[]),
        "terms" => Spec::new("[FILE] [--assumed PROFILE] [--json]", 0, 1, &["--assumed"], &["--json"]),
        "new" => Spec::new("KIND ID [--title TITLE] [--requires IDS] [--explains IDS]",
            2, 2, &["--title", "--requires", "--explains"], &[]),
        _ => return None,
    })
}

pub(super) fn run(command: &str, root: Option<&Path>, args: &Args<'_>) -> Result<i32> {
    if command == "init" {
        init(Path::new(args.pos[0]))?;
        return Ok(0);
    }
    if command == "new" && kind_dir(args.pos[0]).is_none() {
        eprintln!("Usage: secretaire research-harness writing new KIND ID [--title TITLE] [--requires IDS] [--explains IDS]");
        eprintln!("Invalid card kind {:?}. Choose: corollary, definition, explanation, lemma, proposition, remark, theorem.", args.pos[0]);
        return Ok(2);
    }
    let h = Harness::load(root)?;
    if command == "terms" {
        return terms(&h, args);
    }
    let cards = h.cards()?;
    match command {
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
            FACTS.contains(&entry.card.kind.as_str()) && &entry.card.status == status
        }).count();
        println!("{status:9} {count:3}");
    }
    let explanations = cards.iter().filter(|entry| entry.card.kind == "explanation").count();
    println!("explanations {explanations}");
    let mut stamps = BTreeMap::new();
    for path in files(&h.path("paper_dir", "paper").join(".build-stamps"), "*.json")? {
        if let Some(stamp) = read(&path).ok().and_then(|text| serde_json::from_str::<Json>(&text).ok()) {
            if let Some(output) = stamp["output"].as_str() {
                stamps.insert(output.to_owned(), stamp);
            }
        }
    }
    if stamps.is_empty() {
        println!("outputs: not built yet (run build)");
    } else {
        let source = h.source_hash()?;
        let stale = stamps.values().filter(|stamp| stamp["ok"] == false || stamp["source"] != source).count();
        if stale == 0 {
            println!("outputs: up to date");
        } else {
            println!("outputs: {stale} outdated (run build)");
        }
    }
    let mut questions = cards.iter().flat_map(|entry| entry.declared("questions")
        .map(|question| (entry.card.id.as_str(), question))).peekable();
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
    let cards = cards.iter().map(|entry| (entry.card.id.as_str(), entry)).collect::<BTreeMap<_, _>>();
    let mut nodes = Vec::new();
    for (id, entry) in &cards {
        let card = &entry.card;
        if !FACTS.contains(&card.kind.as_str()) {
            continue;
        }
        let kind = match card.kind.as_str() {
            "definition" => "definition",
            "lemma" => "lemma",
            _ => "theorem",
        };
        let statement = card.statement.as_ref().map(|part| normalize_space(&part.text))
            .filter(|text| !text.is_empty()).unwrap_or_else(|| id.to_string());
        nodes.push(Node {
            id,
            kind,
            statement,
            source: Source {
                path: h.relative(&h.root.join(&card.path))?,
                locator: "## Statement and ## Proof",
            },
            requires: entry.declared("requires").filter(|target| cards.contains_key(target)).collect(),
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
    let present = cards.iter().map(|entry| entry.card.id.as_str()).collect::<HashSet<_>>();
    for id in ids {
        ensure!(present.contains(id), "unknown card {id}");
    }
    let mut reverse: HashMap<&str, Vec<&str>> = HashMap::new();
    for entry in cards {
        for id in entry.declared("requires") {
            reverse.entry(id).or_default().push(&entry.card.id);
        }
    }
    let facts = reachable(ids.iter().copied(), |id| reverse.get(id).cloned().unwrap_or_default(), true)
        .into_iter().collect::<BTreeSet<_>>();
    let explanations = cards.iter().filter(|entry| entry.card.kind == "explanation"
        && entry.declared("explains").any(|id| facts.contains(id)))
        .map(|entry| entry.card.id.as_str()).collect::<BTreeSet<_>>();
    println!("facts to recheck: {}", facts.into_iter().collect::<Vec<_>>().join(", "));
    let explanations = explanations.into_iter().collect::<Vec<_>>().join(", ");
    println!("explanations to reread: {}", if explanations.is_empty() { "-" } else { &explanations });
    Ok(())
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
    let cards = cards.iter().map(|entry| (entry.card.id.as_str(), entry)).collect::<HashMap<_, _>>();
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
        Ok(format!("{target}: {}", card.fingerprint()))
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
