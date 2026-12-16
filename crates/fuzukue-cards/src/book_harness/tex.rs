//! Read a single TeX source without expansion. Import only into a new pool.
//! The verifier also works with existing legacy Markdown cards.
use super::*;
use regex::Regex;
use serde_json::Value as Json;
use std::ops::RangeInclusive;

struct Block {
    env: String,
    label: String,
    title: String,
    section: String,
    body: String,
    start: usize,
    end: usize,
    // Only attached proofs lack their own original label. Solutions keep sol:.
    proof_of: Option<String>,
}

struct Document {
    blocks: Vec<Block>,
    tex_lines: usize,
    uncovered: usize,
    unlabelled: usize,
    hash: String,
}

fn range(value: &str) -> Result<RangeInclusive<usize>> {
    let (first, last) = value
        .split_once('-')
        .context("expected --lines START-END")?;
    let (lo, hi) = (first.parse()?, last.parse()?);
    ensure!(lo > 0 && hi >= lo, "invalid TeX line range");
    Ok(lo..=hi)
}

// Preserve byte offsets and line numbers while hiding commented commands.
fn visible(line: &str) -> &str {
    let mut escaped = false;
    for (i, b) in line.bytes().enumerate() {
        if b == b'%' && !escaped {
            return &line[..i];
        }
        escaped = b == b'\\' && !escaped;
    }
    line
}

fn norm(s: &str) -> String {
    s.lines()
        .flat_map(|line| visible(line).split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

fn linked(gap: &str, navigation: &Regex) -> bool {
    let mut count = 0;
    for line in gap.lines().map(str::trim).filter(|s| !s.is_empty()) {
        count += 1;
        let Some(m) = navigation.captures(line) else {
            return false;
        };
        if count > 8
            || matches!(
                &m[1],
                "begin" | "end" | "chapter" | "section" | "subsection" | "paragraph"
            )
        {
            return false;
        }
    }
    true
}

fn read(workspace: &Path, file: &str, ranges: &[RangeInclusive<usize>]) -> Result<Document> {
    let path = workspace_paths::resolve(workspace, workspace, Path::new(file))?;
    ensure!(path.is_file(), "expected a TeX source file");
    let raw = fs::read_to_string(path)?;
    let hash = pool::digest(raw.as_bytes());
    let raw = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut masked = String::with_capacity(raw.len());
    let mut starts = Vec::new();
    let mut scope = BTreeSet::new();
    let selected = |n: usize| ranges.is_empty() || ranges.iter().any(|r| r.contains(&n));
    for (i, line) in raw.lines().enumerate() {
        starts.push(masked.len());
        let part = visible(line);
        if !part.trim().is_empty() && selected(i + 1) {
            scope.insert(i + 1);
        }
        masked.push_str(part);
        masked.extend(std::iter::repeat_n(' ', line.len() - part.len()));
        masked.push('\n');
    }
    ensure!(
        ranges.iter().all(|r| *r.end() <= starts.len()),
        "TeX line range outside source"
    );
    let line = |pos| starts.partition_point(|offset| *offset <= pos);
    let marker = Regex::new(
        r"\\(begin|end)\{(definition|theorem|lemma|corollary|proposition|axiom|example|exercise|proof)(\*?)\}",
    )?;
    let heading = Regex::new(r"\\(?:chapter|section|subsection)\*?(?:\[[^\]]*\])?\{([^}]*)\}")?;
    let label = Regex::new(r"\\label\{([^}]+)\}")?;
    let navigation = Regex::new(r"^\\([A-Za-z]+)\*?(?:\[[^\]]*\])?\{.*\}$")?;
    let mut headings = heading.captures_iter(&masked).peekable();
    let mut section = String::new();
    let mut stack = Vec::new();
    let mut blocks = Vec::<Block>::new();
    let mut previous = None;
    let mut labels = BTreeSet::new();
    let mut unlabelled = 0;
    let tex_lines = scope.len();
    for event in marker.captures_iter(&masked) {
        let m = event.get(0).unwrap();
        let env = &event[2];
        if &event[1] == "begin" {
            stack.push((env.to_string(), event[3].to_owned(), m.start(), m.end()));
            continue;
        }
        let (open, star, begin, mut body) =
            stack.pop().context("unmatched TeX closing environment")?;
        ensure!(
            open == env && star == event[3],
            "mismatched TeX environment on line {}",
            line(m.start())
        );
        if !stack.is_empty() {
            continue;
        }
        let start = line(begin);
        let end = line(m.start());
        let parent = previous
            .take()
            .filter(|(_, offset)| env == "proof" && linked(&masked[*offset..begin], &navigation));
        if parent.is_none() && !selected(start) {
            continue;
        }
        let mut title = String::new();
        if let Some(value) = masked[body..m.start()].strip_prefix('[') {
            let (value, _) = value.split_once(']').context("unfinished TeX title")?;
            title = value.to_owned();
            body += value.len() + 2;
        }
        let proof_of = parent.map(|(id, _)| id);
        let name = if let Some(target) = &proof_of {
            format!("{target} (proof)")
        } else if let Some(hit) = label.captures(&masked[body..m.start()]) {
            let id = &hit[1];
            if env == "proof" && !id.starts_with("sol:") {
                continue;
            }
            id.to_owned()
        } else {
            unlabelled += 1;
            continue;
        };
        ensure!(labels.insert(name.clone()), "duplicate TeX label {name}");
        if !matches!(env, "exercise" | "example" | "proof") {
            previous = Some((name.clone(), m.end()));
        }
        while headings
            .peek()
            .is_some_and(|h| h.get(0).unwrap().start() < begin)
        {
            section = headings.next().unwrap()[1].to_owned();
        }
        let covered = if proof_of.is_some() {
            blocks.last().unwrap().end + 1
        } else {
            start
        };
        for i in covered..=end {
            scope.remove(&i);
        }
        let body = raw[body..m.start()].trim_matches('\n').to_owned();
        blocks.push(Block {
            env: open,
            label: name,
            title,
            section: section.clone(),
            body,
            start,
            end,
            proof_of,
        });
    }
    ensure!(stack.is_empty(), "incomplete TeX environment");
    Ok(Document {
        blocks,
        tex_lines,
        uncovered: scope.len(),
        unlabelled,
        hash,
    })
}

pub(super) fn verify(
    workspace: &Path,
    route: &legacy::Route,
    file: &str,
    options: &[String],
) -> Result<bool> {
    let mut ranges = Vec::new();
    for pair in options.chunks(2) {
        ensure!(
            pair.len() == 2 && pair[0] == "--lines",
            "expected --lines START-END"
        );
        ranges.push(range(&pair[1])?);
    }
    let doc = read(workspace, file, &ranges)?;
    let mut labels = BTreeMap::new();
    let mut proofs = BTreeMap::<&str, Vec<&str>>::new();
    for (id, meta) in &route.metadata {
        if let Some(label) = meta["label"].as_str() {
            ensure!(
                labels.insert(label, id.as_str()).is_none(),
                "duplicate pool label {label}"
            );
        }
        if let Some(target) = meta["proves"].as_str() {
            proofs.entry(route.canonical(target)).or_default().push(id);
        }
    }
    let mut missing = Vec::new();
    let mut changed = Vec::new();
    for block in &doc.blocks {
        let key = if let Some(parent) = &block.proof_of {
            match labels
                .get(parent.as_str())
                .and_then(|id| proofs.get(id))
                .map(Vec::as_slice)
            {
                Some([id]) => Some(*id),
                Some(ids) => {
                    let owners = ids
                        .iter()
                        .copied()
                        .filter(|id| route.metadata[*id]["owner"].as_bool() == Some(true))
                        .collect::<Vec<_>>();
                    ensure!(owners.len() == 1, "ambiguous proofs for {parent}");
                    Some(owners[0])
                }
                None => None,
            }
        } else {
            labels.get(block.label.as_str()).copied()
        };
        let Some(id) = key else {
            missing.push(&block.label);
            continue;
        };
        let card = &route.graph.cards[id];
        let part = card.statement.as_ref().or(card.proof.as_ref());
        if part.is_none_or(|p| norm(&p.text) != norm(&block.body)) {
            changed
                .push(json!({"label":block.label,"card":id,"start":block.start,"end":block.end}));
        }
    }
    let share = (doc.uncovered as f64 * 1000.0 / doc.tex_lines.max(1) as f64).round() / 1000.0;
    write_json(
        &json!({"tex_sha256":doc.hash,"checked":doc.blocks.len(),"missing_cards":missing,"changed_text":changed,
        "tex_lines":doc.tex_lines,"lines_not_in_any_card":doc.uncovered,"share_not_covered":share,"unlabelled":doc.unlabelled}),
    )?;
    Ok(!doc.blocks.is_empty() && missing.is_empty() && changed.is_empty())
}

#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Mapping {
    id: Option<String>,
    aliases: Vec<String>,
    requires: Vec<String>,
    title: Option<String>,
    sources: Vec<Json>,
}

fn component(name: &str) -> Result<&str> {
    ensure!(
        !name.is_empty()
            && name.len() <= 160
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid book identifier"
    );
    Ok(name)
}

pub(super) fn import(workspace: &Path, file: &str, options: &[String]) -> Result<()> {
    let mut args = BTreeMap::new();
    let mut ranges = Vec::new();
    for pair in options.chunks(2) {
        let [key, value] = pair else { bail!("{USAGE}") };
        match key.as_str() {
            "--lines" => ranges.push(range(value)?),
            "--area" | "--route" | "--owner" | "--map" | "--out" => ensure!(
                args.insert(key.as_str(), value.as_str()).is_none(),
                "duplicate {key}"
            ),
            _ => bail!("{USAGE}"),
        }
    }
    let area = component(args.get("--area").context("expected --area")?)?;
    let slug = component(args.get("--route").context("expected --route")?)?;
    let owner = args.get("--owner").map(|s| component(s)).transpose()?;
    let mapping: BTreeMap<String, Mapping> = if let Some(file) = args.get("--map") {
        let path = workspace_paths::resolve(workspace, workspace, Path::new(file))?;
        ensure!(path.is_file(), "expected a label map file");
        serde_json::from_slice(&fs::read(path)?)?
    } else {
        BTreeMap::new()
    };
    let doc = read(workspace, file, &ranges)?;
    ensure!(
        !doc.blocks.is_empty(),
        "no labelled TeX blocks in selected ranges"
    );
    let slugify = Regex::new("[^a-z0-9]+")?;
    let mut ids = BTreeMap::<String, String>::new();
    let mut used = BTreeSet::new();
    let mut exercises = BTreeMap::new();
    let mut attached = BTreeSet::new();
    for block in &doc.blocks {
        let id = if let Some(parent) = &block.proof_of {
            attached.insert(parent);
            format!("proof-{}", ids[parent])
        } else if let Some(id) = mapping.get(&block.label).and_then(|m| m.id.as_ref()) {
            id.clone()
        } else {
            slugify
                .replace_all(&block.label.to_ascii_lowercase(), "-")
                .trim_matches('-')
                .to_owned()
        };
        component(&id)?;
        ensure!(
            used.insert(id.to_ascii_lowercase()),
            "conflicting card ID {id}, supply a label map"
        );
        if block.env == "exercise" {
            let key = block
                .label
                .split_once(':')
                .map_or(block.label.as_str(), |(_, s)| s);
            ensure!(
                exercises.insert(key, id.clone()).is_none(),
                "ambiguous exercise {key}"
            );
        }
        ids.insert(block.label.clone(), id);
    }
    let known = ids.values().collect::<BTreeSet<_>>();
    let mut sections = Vec::<Json>::new();
    let mut cards = BTreeMap::new();
    let mut dangling = Vec::new();
    let empty = Mapping::default();
    for block in &doc.blocks {
        let id = &ids[&block.label];
        let key = block.proof_of.as_ref().unwrap_or(&block.label);
        let entry = mapping.get(key).unwrap_or(&empty);
        let kind = match block.env.as_str() {
            "definition" => "A1",
            "proof" => "A3",
            "example" => "A4",
            "exercise" => "A5",
            "axiom" => "A6",
            _ => "A2",
        };
        let mut title = entry
            .title
            .as_deref()
            .unwrap_or(if block.title.is_empty() {
                key
            } else {
                &block.title
            })
            .to_owned();
        let mut meta =
            json!({"id":id,"kind":kind,"area":area,"legacy":true,"status":"draft","references":[]});
        if let Some(owner) = owner {
            meta["owner_route"] = json!(owner);
        }
        if matches!(kind, "A1" | "A2" | "A3" | "A4") {
            meta["variant"] = json!("unclassified");
        }
        if kind == "A2" {
            meta["env"] = json!(block.env);
        }
        if block.proof_of.is_none() {
            meta["label"] = json!(block.label);
            let mut aliases = entry.aliases.clone();
            if !aliases.contains(&block.label) {
                aliases.push(block.label.clone());
            }
            meta["aliases"] = json!(aliases);
            meta["sources"] = json!(entry.sources);
        }
        if kind == "A3" {
            let target = if let Some(parent) = &block.proof_of {
                title = format!("Proof of {title}");
                &ids[parent]
            } else {
                let key = block
                    .label
                    .strip_prefix("sol:")
                    .context("missing solution label")?;
                exercises
                    .get(key)
                    .with_context(|| format!("no selected exercise for {}", block.label))?
            };
            meta["proves"] = json!(target);
            meta["owner"] = json!(true);
        } else {
            let heading = if block.section.is_empty() {
                slug
            } else {
                &block.section
            };
            if sections.last().is_none_or(|s| s["title"] != heading) {
                sections.push(json!({"title":heading,"items":[]}));
            }
            sections.last_mut().unwrap()["items"]
                .as_array_mut()
                .unwrap()
                .push(json!(id));
        }
        meta["title"] = json!(title);
        let mut requires = Vec::new();
        if !attached.contains(&block.label) {
            for dep in &entry.requires {
                if dep != id && known.contains(dep) {
                    requires.push(dep);
                } else {
                    dangling.push((id, dep));
                }
            }
        }
        meta["requires"] = json!(requires);
        let front = serde_yaml::to_string(&meta)?;
        cards.insert(id, format!("---\n{front}---\n## 本文\n\n{}\n", block.body));
    }
    ensure!(!sections.is_empty(), "no route items selected");
    let route = serde_yaml::to_string(&json!({"title":slug,"sections":sections}))?;
    if let Some(name) = args.get("--out") {
        let dest = workspace_paths::resolve(workspace, workspace, Path::new(name))?;
        ensure!(!dest.try_exists()?, "expected a new book path");
        let stage = tempfile::tempdir_in(dest.parent().context("missing parent")?)?;
        let pool = stage.path().join("pool").join(area);
        let route_dir = stage.path().join("route").join(slug);
        fs::create_dir_all(&pool)?;
        fs::create_dir_all(&route_dir)?;
        for (id, body) in &cards {
            fs::write(pool.join(format!("{id}.md")), body)?;
        }
        fs::write(route_dir.join("route.yaml"), route)?;
        // Validate the new pool using the actual route and alias loader before publication.
        let mut cfg = DeckConfig::read_in_workspace(stage.path(), workspace)?;
        let loaded = legacy::Route::load(workspace, stage.path(), &mut cfg, slug)?;
        for block in &doc.blocks {
            let id = &ids[&block.label];
            let card = loaded
                .graph
                .cards
                .get(id)
                .with_context(|| format!("missing staged card {id}"))?;
            ensure!(
                card.statement
                    .as_ref()
                    .is_some_and(|p| norm(&p.text) == norm(&block.body)),
                "cannot mirror Markdown section boundaries in {id}"
            );
        }
        fs::create_dir(&dest)?;
        for name in ["pool", "route"] {
            fs::rename(stage.path().join(name), dest.join(name))?;
        }
    }
    write_json(
        &json!({"tex_sha256":doc.hash,"cards_planned":cards.len(),"written":if args.contains_key("--out"){cards.len()}else{0},
        "sections":sections.len(),"unlabelled":doc.unlabelled,"dangling_requires":dangling,
        "tex_lines":doc.tex_lines,"lines_not_in_any_card":doc.uncovered}),
    )
}
