//! Card and route operations from the upstream method harness.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{bail, Context, Result};
use fuzukue_cards::{card_sections, legacy_harness_yaml, split_frontmatter};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value as Json};
use serde_yaml::{Mapping, Value as Yaml};

use super::{create, display_path, files, hash, normalize_space, read, reachable, resolve, Args, Spec};

mod check;
mod edit;
mod html;
mod reader;
pub(super) use reader::local_fingerprints;
mod planning;
mod run;

const FACT: &[&str] = &["claim", "step", "figure", "term", "api", "run"];
const GLUE: &[&str] = &["ask", "bridge", "preview", "recap", "entrance"];
const LEDGER: &[&str] = &["source", "map", "finding"];
const REFERENCES: &[&str] = &[
    "requires", "references", "realizes", "shows", "produced_by", "evidence",
    "forward", "between", "answered_by",
];
const GRAPH_EDGES: &[&str] = &["requires", "realizes", "shows", "produced_by", "evidence", "variant_of"];

static LOCALE: LazyLock<Locale> = LazyLock::new(|| {
    toml::from_str(include_str!("../../../../../skills/method-harness/assets/native.toml"))
        .expect("bundled method harness locale")
});
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9-]*$").unwrap());
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9_]{2,}").unwrap());
static CJK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\u3041-\u3093\u30a1-\u30f6\u4e00-\u9fa5\u30fc]+").unwrap());

#[derive(Deserialize)]
struct Locale {
    init: String,
    created: String,
    already: String,
    missing: String,
    missing_root: String,
    init_hint: String,
    front_missing: String,
    front_not_mapping: String,
    duplicate_separator: String,
    hash_label: String,
    file_label: String,
    backlinks: String,
    none: String,
    bad_kind: String,
    bad_id: String,
    similar: String,
    matches: String,
    reuse: String,
    missing_variant: String,
    variant_todo: String,
    missing_reason: String,
    glue_route: String,
    fingerprint_skip: String,
    origins: HashMap<String, String>,
    kinds: HashMap<String, Kind>,
}

#[derive(Deserialize)]
struct Kind {
    sections: Vec<String>,
    #[serde(default)]
    required: Vec<String>,
}

#[derive(Clone)]
struct Card {
    path: PathBuf,
    meta: Mapping,
    sections: Vec<(String, String)>,
}

impl Card {
    fn read(path: PathBuf) -> Result<Self> {
        let text = read(&path)?;
        let (front, body) = split_frontmatter(&text).context(LOCALE.front_missing.as_str())?;
        let meta = match legacy_harness_yaml(front)? {
            Yaml::Mapping(map) => map,
            Yaml::Null => Mapping::new(),
            _ => bail!("{}", LOCALE.front_not_mapping),
        };
        let mut sections: Vec<(String, String)> = Vec::new();
        for (heading, text) in card_sections(body) {
            if let Some((_, current)) = sections.iter_mut().find(|(name, _)| name == heading) {
                *current = text.trim().to_owned();
            } else {
                sections.push((heading.to_owned(), text.trim().to_owned()));
            }
        }
        Ok(Self { path, meta, sections })
    }

    fn get(&self, field: &str) -> &Yaml {
        self.meta.get(field).unwrap_or(&Yaml::Null)
    }

    fn text(&self, field: &str, default: &str) -> String {
        let value = self.get(field);
        if value.is_null() { default.to_owned() } else { yaml_text(value) }
    }

    fn kind(&self) -> &str {
        self.get("kind").as_str().unwrap_or("None")
    }

    fn refs(&self, field: &str) -> Vec<&str> {
        refs(self.get(field))
    }
}

fn yaml_text(value: &Yaml) -> String {
    match value {
        Yaml::String(value) => value.clone(),
        Yaml::Null => "None".into(),
        Yaml::Bool(value) => if *value { "True" } else { "False" }.into(),
        Yaml::Number(value) => value.to_string(),
        _ => serde_yaml::to_string(value).unwrap_or_default().trim_end().into(),
    }
}

fn refs(value: &Yaml) -> Vec<&str> {
    match value {
        Yaml::String(value) if !value.is_empty() => vec![value],
        Yaml::Sequence(items) => items.iter()
            .filter_map(|item| item.as_str().or_else(|| item.get("card").and_then(Yaml::as_str)))
            .collect(),
        Yaml::Mapping(items) => items.keys().filter_map(Yaml::as_str).collect(),
        _ => Vec::new(),
    }
}

struct Root {
    path: PathBuf,
    cards: Vec<(String, Card)>,
    index: HashMap<String, usize>,
    routes: BTreeMap<String, Yaml>,
    errors: Vec<String>,
}

enum AnchorStatus {
    Current,
    Changed,
    LegacyFigure,
}

impl Root {
    fn load(path: &Path) -> Result<Self> {
        let path = resolve(path)?;
        if !path.join("harness.toml").exists() {
            bail!("{}: {}({})", LOCALE.missing_root, path.display(), LOCALE.init_hint);
        }
        let mut root = Self {
            path, cards: Vec::new(), index: HashMap::new(), routes: BTreeMap::new(), errors: Vec::new(),
        };
        let mut paths = Vec::new();
        for pattern in ["pool/**/*.md", "src/*.md", "route/*/card/*.md", "route/*/map/*.md", "route/*/finding/*.md"] {
            paths.extend(files(&root.path, pattern)?);
        }
        paths.sort();
        for path in paths {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            match Card::read(path) {
                Ok(card) => {
                    let id = card.text("id", "None");
                    if let Some(existing) = root.card(&id) {
                        root.errors.push(format!(
                            "DUPLICATE-ID {id}: {} {} {}",
                            card.path.display(), LOCALE.duplicate_separator, existing.path.display()
                        ));
                    } else {
                        root.index.insert(id.clone(), root.cards.len());
                        root.cards.push((id, card));
                    }
                }
                Err(error) => root.errors.push(format!("PARSE {stem}: {error:#}")),
            }
        }
        for path in files(&root.path, "route/*/route.yaml")? {
            let name = path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
            match read(&path).and_then(|text| legacy_harness_yaml(&text)) {
                Ok(route) => { root.routes.insert(name.into_owned(), route); }
                Err(error) => root.errors.push(format!("PARSE {name}: route.yaml: {error:#}")),
            }
        }
        Ok(root)
    }

    fn card(&self, id: &str) -> Option<&Card> {
        self.index.get(id).map(|index| &self.cards[*index].1)
    }

    fn route_ids(&self, route: &str) -> Vec<&str> {
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        self.collect_route(route, &mut seen, &mut ids);
        ids
    }

    fn collect_route<'a>(&'a self, name: &str, seen: &mut HashSet<&'a str>, ids: &mut Vec<&'a str>) {
        let Some((name, route)) = self.routes.get_key_value(name) else { return };
        if !seen.insert(name) {
            return;
        }
        for include in sequence(&route["includes"]).filter_map(Yaml::as_str) {
            self.collect_route(include, seen, ids);
        }
        for section in sequence(&route["sections"]) {
            ids.extend(sequence(&section["items"])
                .filter_map(|item| item.as_str().or_else(|| item["card"].as_str())));
        }
    }

    fn reverse(&self) -> HashMap<&str, Vec<(&str, &str)>> {
        let mut index: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
        for (id, card) in &self.cards {
            for field in REFERENCES.iter().copied() {
                for target in card.refs(field) {
                    index.entry(target).or_default().push((id, field));
                }
            }
        }
        index
    }

    fn search(&self, query: &str, kind: Option<&str>, limit: usize) -> Vec<(usize, &str, String)> {
        let query = tokens(query);
        let mut hits = Vec::new();
        for (id, card) in &self.cards {
            if !FACT.contains(&card.kind()) || kind.is_some_and(|kind| card.kind() != kind) {
                continue;
            }
            let title = card.text("title", "");
            let body = card.sections.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join(" ");
            let text = format!("{id} {title} {} {body}", card.text("gist", ""));
            let score = query.intersection(&tokens(&text)).count();
            if score != 0 {
                hits.push((score, id.as_str(), title));
            }
        }
        hits.sort_unstable_by(|a, b| b.cmp(a));
        hits.truncate(limit);
        hits
    }

    fn code_root(&self, source: Option<&str>) -> Option<PathBuf> {
        let code_root = self.card(source?)?.get("code_root").as_str()?;
        (!code_root.is_empty()).then(|| self.path.join(code_root))
    }

    fn code_hash(&self, card: &Card) -> Result<Option<String>> {
        Ok(check::code_lines(self, card)?.ok().map(|lines| lines.fingerprint()))
    }

    fn run_state(&self, card: &Card, record: &Json) -> Result<&'static str> {
        if record["exit"].as_f64() != Some(0.0) && record["exit"].as_bool() != Some(false) {
            return Ok("failed");
        }
        let command = serde_json::to_value(card.get("command"))?;
        let expected = card.refs("files").into_iter().collect::<HashSet<_>>();
        let recorded = record["files"].as_object();
        let seen = recorded.into_iter().flatten().map(|(name, _)| name.as_str()).collect::<HashSet<_>>();
        if record["command"] != command || record["cwd"] != card.text("cwd", ".") || expected != seen {
            return Ok("stale");
        }
        if let Some(recorded) = recorded {
            let root = self.code_root(card.get("src").as_str());
            for (file, fingerprint) in recorded {
                let Some(path) = root.as_ref().map(|root| root.join(file)).filter(|path| path.is_file()) else {
                    return Ok("stale");
                };
                if fingerprint.as_str() != Some(&hash(read(&path)?)[..8]) {
                    return Ok("stale");
                }
            }
        }
        Ok("ok")
    }

    fn fingerprints(&self) -> Result<BTreeMap<&str, String>> {
        if !self.errors.is_empty() {
            bail!("{}", self.errors.join("\n"));
        }
        self.cards.iter().map(|(id, card)| Ok((id.as_str(), self.fingerprint(id, card)?))).collect()
    }

    fn fingerprint(&self, id: &str, card: &Card) -> Result<String> {
        self.fingerprint_with_figures(id, card, None)
    }

    fn fingerprint_with_figures(&self, id: &str, card: &Card, figures: Option<&reader::figures::Figures>) -> Result<String> {
        let extra = match card.kind() {
            "step" => self.code_hash(card)?.unwrap_or_default(),
            "figure" => {
                let image = card.get("image");
                let asset = if let Some(figures) = figures {
                    figures.get(id).map_or("", |figure| &figure.digest).to_owned()
                } else {
                    image.as_str().map(|path| self.path.join(path)).filter(|path| path.is_file())
                        .map(fs::read).transpose()?.map(hash).unwrap_or_default()
                };
                json_tokens(&serde_json::to_value((image, asset, card.get("page"), card.get("sources"), card.get("produced_by")))?, false)
            }
            "run" => {
                let path = self.path.join("runs").join(format!("{id}.json"));
                let record: Option<Json> = path.exists().then(|| {
                    serde_json::from_str(&read(&path)?).with_context(|| format!("parse {}", path.display()))
                }).transpose()?;
                let state = record.as_ref().map(|record| self.run_state(card, record)).transpose()?;
                let record = record.unwrap_or_default();
                json_tokens(&json!([record["exit"], record["stdout_fp"], record["files"], state]), true)
            }
            _ => String::new(),
        };
        Ok(Self::card_digest(card, &extra))
    }

    // Old figure stamps covered only the card text. Recognize them for a
    // review warning, never as verification of the image or its source.
    fn anchor_status(
        &self,
        id: &str,
        card: &Card,
        figures: Option<&reader::figures::Figures>,
        stamp: Option<&str>,
    ) -> Result<AnchorStatus> {
        let current = self.fingerprint_with_figures(id, card, figures)?;
        if stamp == Some(current.as_str()) {
            Ok(AnchorStatus::Current)
        } else if card.kind() == "figure" && stamp == Some(Self::card_digest(card, "").as_str()) {
            Ok(AnchorStatus::LegacyFigure)
        } else {
            Ok(AnchorStatus::Changed)
        }
    }

    fn card_digest(card: &Card, extra: &str) -> String {
        let body = card.sections.iter().filter(|(name, _)| *name != LOCALE.fingerprint_skip)
            .map(|(name, text)| format!("{name}\0{}", normalize_space(text)))
            .collect::<Vec<_>>().join("\0");
        let text = format!("{}\0{}\0{body}\0{extra}", card.kind(), card.text("variant", ""));
        hash(text)[..8].to_owned()
    }
}

fn sequence(value: &Yaml) -> impl Iterator<Item = &Yaml> {
    value.as_sequence().into_iter().flatten()
}

// Existing anchors hash the Python JSON wire representation, including spaces
// after separators and, for run records, ASCII-only JSON string escapes.
pub(super) fn json_tokens(value: &Json, ascii: bool) -> String {
    match value {
        Json::Array(items) => {
            let items = items.iter().map(|item| json_tokens(item, ascii)).collect::<Vec<_>>();
            format!("[{}]", items.join(", "))
        }
        Json::Object(items) => {
            let mut items = items.iter().collect::<Vec<_>>();
            items.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
            let items = items.into_iter().map(|(key, item)| {
                format!("{}: {}", json_string(key, ascii), json_tokens(item, ascii))
            }).collect::<Vec<_>>();
            format!("{{{}}}", items.join(", "))
        }
        Json::String(text) => json_string(text, ascii),
        _ => value.to_string(),
    }
}

fn json_string(text: &str, ascii: bool) -> String {
    let string = serde_json::to_string(text).expect("serialize string");
    if !ascii {
        return string;
    }
    let mut out = String::new();
    for code in string.encode_utf16() {
        if code < 0x7f {
            out.push(char::from(code as u8));
        } else {
            write!(out, "\\u{code:04x}").expect("write to string");
        }
    }
    out
}

fn tokens(text: &str) -> HashSet<String> {
    let text = text.to_lowercase();
    let mut tokens: HashSet<_> = WORD.find_iter(&text).map(|word| word.as_str().to_owned()).collect();
    for word in CJK.find_iter(&text) {
        let mut chars = word.as_str().chars();
        let first = chars.next().expect("nonempty match");
        let Some(second) = chars.next() else {
            tokens.insert(first.to_string());
            continue;
        };
        let mut previous = first;
        for current in std::iter::once(second).chain(chars) {
            tokens.insert([previous, current].into_iter().collect());
            previous = current;
        }
    }
    tokens
}

pub(super) fn spec(command: &str) -> Option<Spec> {
    Some(match command {
        "init" | "fingerprints" => Spec::new("", 0, 0, &[], &[]),
        "check" => Spec::new("[--route NAME] [--info]", 0, 0, &["--route"], &["--info"]),
        "status" => Spec::new("[--route NAME]", 0, 0, &["--route"], &[]),
        "anchor" => Spec::new("ID [--all] [--to ID...]", 1, 1, &[], &["--all"]).variadic("--to"),
        "set-status" => Spec::new("ID STATUS", 2, 2, &[], &[]),
        "run" => Spec::new("ID [--preview | --approved-plan SHA256]", 1, 1, &["--approved-plan"], &["--preview"]),
        "excerpt" => Spec::new("--route NAME (--target QUERY (--suggest | --plan | --reader PLAN_ID | --bundle PLAN_ID) [--mode MODE] [--max-cards N] [--with-sources] | --catalog TEXTBOOK_PIN EDITION...) [--figure-root DIR]... [--check] [--compare-output RUN=FILE]", 0, 32,
            &["--route", "--target", "--mode", "--max-cards", "--reader", "--bundle", "--catalog", "--compare-output"],
            &["--suggest", "--plan", "--with-sources", "--check"]).requiring("--route").repeatable("--figure-root"),
        "textbook" => Spec::new("--route NAME [--lecture] [--prerequisites | --tex | --paper-report | --verify-paper AUX | --trace STEP | --blind STEP [--after STEP] | --plan-pins | --pin-new SHA256] [--figure-root DIR]...", 0, 0,
            &["--route", "--trace", "--blind", "--after", "--pin-new", "--verify-paper"], &["--prerequisites", "--plan-pins", "--tex", "--paper-report", "--lecture"]).requiring("--route").repeatable("--figure-root"),
        "rounds" => Spec::new("--job DIR [--next [--assist locate|compare] | --start PDF [--meter FILE] | --plan-file FILE | --accept RECEIPT] [--confirm SHA256]", 0, 0,
            &["--job", "--assist", "--start", "--meter", "--plan-file", "--accept", "--confirm"], &["--next"]).requiring("--job"),
        "reader" => Spec::new("--route NAME [--out DIR | --plan-pins | --pin-new SHA256] [--figure-root DIR]...", 0, 0,
            &["--route", "--out", "--pin-new"], &["--plan-pins"])
            .requiring("--route").repeatable("--figure-root"),
        "html" => Spec::new("--route NAME [--name NAME] [--out FILE]", 0, 0, &["--route", "--name", "--out"], &[])
            .requiring("--route"),
        "list" => Spec::new("[--kind KIND] [--route ROUTE]", 0, 0, &["--kind", "--route"], &[]),
        "show" | "closure" | "impact" => Spec::new("ID...", 1, usize::MAX, &[], &[]),
        "search" => Spec::new("QUERY [--kind KIND]", 1, 1, &["--kind"], &[]),
        "graph" => Spec::new("[--route ROUTE]", 0, 0, &["--route"], &[]),
        "new" => Spec::new(
            "KIND ID --title TITLE [--area AREA] [--route ROUTE] [--decision DECISION] [--reason REASON]",
            2, 2, &["--title", "--area", "--route", "--decision", "--reason"], &[],
        ).requiring("--title"),
        _ => return None,
    })
}

pub(super) fn run(command: &str, root: Option<&Path>, args: &Args<'_>) -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let path = root.filter(|path| !path.as_os_str().is_empty()).unwrap_or(&cwd);
    if command == "init" {
        let config = path.join("harness.toml");
        if config.exists() {
            bail!("{}", LOCALE.already);
        }
        for directory in ["pool", "src", "route", "runs"] {
            fs::create_dir_all(path.join(directory))?;
        }
        create(&config, &LOCALE.init)?;
        println!("{} {}", LOCALE.created, display_path(path));
        return Ok(0);
    }

    if matches!(command, "excerpt" | "rounds") {
        return planning::command(command, path, args);
    }
    if command == "textbook" {
        return reader::textbook::command(path, args);
    }
    if command == "reader" {
        return reader::command(path, args);
    }
    let root = Root::load(path)?;
    let route = args.get("--route").filter(|value| !value.is_empty());
    let kind = args.get("--kind").filter(|value| !value.is_empty());
    match command {
        "check" | "status" => return check::command(&root, route, args.flags.contains("--info"), command == "status"),
        "anchor" => edit::anchor(&root, args)?,
        "set-status" => edit::set_status(&root, args.pos[0], args.pos[1])?,
        "run" => return run::run(&root, args),
        "html" => html::command(&root, args)?,
        "list" => {
            let ids = route.map(|name| root.route_ids(name).into_iter().collect::<HashSet<_>>());
            let mut cards = root.cards.iter().collect::<Vec<_>>();
            cards.sort_by(|(a, first), (b, second)| (first.kind(), a).cmp(&(second.kind(), b)));
            for (id, card) in cards {
                if kind.is_some_and(|kind| card.kind() != kind)
                    || ids.as_ref().is_some_and(|ids| !ids.contains(id.as_str())) {
                    continue;
                }
                println!("{:9} {id:40} {:10} {}", card.kind(), card.text("status", "stated"), card.text("title", ""));
            }
        }
        "show" => show(&root, &args.pos)?,
        "search" => {
            for (score, id, title) in root.search(args.pos[0], kind, 8) {
                println!("{score:3}  {id}  {title}");
            }
        }
        "closure" => {
            let ids = reachable(args.pos.iter().copied(), |id| root.card(id)
                .map(|card| card.refs("requires")).unwrap_or_default(), false);
            println!("{}", ids.join("\n"));
        }
        "impact" => {
            let reverse = root.reverse();
            let ids = reachable(args.pos.iter().copied(), |id| reverse.get(id).into_iter()
                .flatten().map(|(from, _)| *from).collect(), false);
            println!("{}", ids.join("\n"));
        }
        "graph" => {
            let ids = route.map_or_else(|| root.cards.iter().map(|(id, _)| id.as_str()).collect(),
                |route| root.route_ids(route));
            for id in ids {
                if let Some(card) = root.card(id) {
                    for field in GRAPH_EDGES {
                        let refs = if *field == "variant_of" {
                            card.get(field).as_str().filter(|id| !id.is_empty()).into_iter().collect()
                        } else {
                            card.refs(field)
                        };
                        for target in refs {
                            println!("{id} --{field}--> {target}");
                        }
                    }
                }
            }
        }
        "fingerprints" => {
            let rows = root.fingerprints()?;
            let stdout = std::io::stdout().lock();
            let mut output = std::io::BufWriter::new(stdout);
            let formatter = serde_json::ser::PrettyFormatter::with_indent(b"");
            rows.serialize(&mut serde_json::Serializer::with_formatter(&mut output, formatter))?;
            use std::io::Write as _;
            writeln!(output)?;
            output.flush()?;
        }
        "new" => return new_card(&root, args),
        _ => unreachable!(),
    }
    Ok(0)
}

pub(super) fn fingerprints(path: &Path) -> Result<BTreeMap<String, String>> {
    let root = Root::load(path)?;
    Ok(root.fingerprints()?.into_iter().map(|(id, value)| (id.to_owned(), value)).collect())
}

use serde::Serialize;

fn show(root: &Root, ids: &[&str]) -> Result<()> {
    let reverse = root.reverse();
    for id in ids {
        let card = root.card(id).with_context(|| format!("{}: {id}", LOCALE.missing))?;
        let origin = card.text("origin", "None");
        println!("== {id} ({}, {}, {}) {}", card.kind(), card.text("status", "stated"),
            LOCALE.origins.get(&origin).unwrap_or(&origin), card.text("title", ""));
        println!("   {} {}  {} {}", LOCALE.hash_label, root.fingerprint(id, card)?, LOCALE.file_label,
            card.path.strip_prefix(&root.path)?.display());
        for field in REFERENCES {
            let refs = card.refs(field);
            if !refs.is_empty() {
                println!("   {field}: {}", refs.join(", "));
            }
        }
        if let Some(refs) = reverse.get(id) {
            let refs = refs.iter().map(|(from, field)| format!("{from}({field})")).collect::<Vec<_>>();
            println!("   {} {}", LOCALE.backlinks, refs.join(", "));
        }
        let routes = root.routes.keys().filter(|route| root.route_ids(route).contains(id))
            .map(String::as_str).collect::<Vec<_>>();
        let routes = if routes.is_empty() { LOCALE.none.clone() } else { routes.join(", ") };
        println!("   route: {routes}");
        for (name, text) in &card.sections {
            let text: String = text.replace('\n', "\n      ").chars().take(600).collect();
            println!("   ## {name}\n      {text}");
        }
    }
    Ok(())
}

fn new_card(root: &Root, args: &Args<'_>) -> Result<i32> {
    let (kind, id) = (args.pos[0], args.pos[1]);
    let Some(spec) = LOCALE.kinds.get(kind) else {
        let names = FACT.iter().chain(GLUE).chain(LEDGER)
            .map(|name| format!("'{name}'")).collect::<Vec<_>>().join(", ");
        bail!("{} [{names}]", LOCALE.bad_kind);
    };
    if root.card(id).is_some() {
        bail!("{}: {id}", LOCALE.already);
    }
    if !ID.is_match(id) {
        bail!("{}", LOCALE.bad_id);
    }
    let title = args.get("--title").expect("required title");
    let reason = args.get("--reason").filter(|value| !value.is_empty());
    let area = args.get("--area").filter(|value| !value.is_empty()).unwrap_or("misc");
    let route = args.get("--route").filter(|value| !value.is_empty());
    let decision = args.get("--decision").filter(|value| !value.is_empty());
    let mut relations = String::new();
    let directory = if FACT.contains(&kind) {
        let query_count = tokens(title).len();
        let similar = root.search(title, Some(kind), 3).into_iter().filter(|(score, _, _)| {
            *score >= 3 || (*score >= 2 && *score as f64 >= 0.6 * query_count as f64)
        }).collect::<Vec<_>>();
        if !similar.is_empty() && decision.is_none() {
            println!("{}", LOCALE.similar);
            for (score, id, title) in similar {
                println!("  {id}  {title}  ({} {score})", LOCALE.matches);
            }
            return Ok(2);
        }
        if decision == Some("reuse") {
            println!("{}", LOCALE.reuse);
            return Ok(0);
        }
        if let Some(target) = decision.and_then(|decision| decision.strip_prefix("variant:")) {
            if root.card(target).is_none() {
                bail!("{}: {target}", LOCALE.missing_variant);
            }
            relations = format!("relations:\n- {{to: {target}, type: variant, diff: {}}}\n", LOCALE.variant_todo);
        } else if decision == Some("new") && reason.is_none() {
            bail!("{}", LOCALE.missing_reason);
        }
        root.path.join("pool").join(area)
    } else if GLUE.contains(&kind) {
        root.path.join("route").join(route.context(LOCALE.glue_route.as_str())?).join("card")
    } else if kind == "source" {
        root.path.join("src")
    } else {
        root.path.join("route").join(route.context("--route")?).join(kind)
    };
    let mut text = format!("---\nid: {id}\nkind: {kind}\ntitle: {title}\n");
    if FACT.contains(&kind) {
        writeln!(text, "area: {area}")?;
    }
    text.push_str("status: stated\norigin: reader\n");
    for field in &spec.required {
        writeln!(text, "{field}: TODO")?;
    }
    text.push_str(&relations);
    if let Some(reason) = reason {
        writeln!(text, "searched: {reason}")?;
    }
    text.push_str("---\n");
    for section in &spec.sections {
        writeln!(text, "\n## {section}\nTODO")?;
    }
    let path = directory.join(format!("{id}.md"));
    let relative = path.strip_prefix(&root.path)?;
    fs::create_dir_all(&directory)?;
    create(&path, text)?;
    println!("{} {}", LOCALE.created, relative.display());
    Ok(0)
}
