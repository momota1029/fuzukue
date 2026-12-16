//! Read a lesson in route order. Never edit a card, accept a review or run a step.
use super::super::{check, Json, ID};
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub(in super::super) mod publication;
mod supplements;
mod workbook;

pub(super) struct Study<'a> {
    pub title: &'static str,
    pub cards: HashSet<&'a str>,
    pub guide: String,
    pub lecture: Option<lecture::Outline>,
    supplements: BTreeMap<String, Card>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Prerequisites {
    assumed: BTreeMap<String, String>,
    needs: Vec<Need>,
    #[serde(default)]
    later: Vec<Later>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Need {
    topic: String,
    #[serde(rename = "use")]
    card: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    assume: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    teach: Option<Vec<String>>,
    #[serde(default)]
    lookup: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Later {
    topic: String,
    #[serde(rename = "where")]
    location: String,
    lookup: Vec<String>,
}

fn requirements(card: &Card) -> impl Iterator<Item = &str> {
    card.refs("requires")
        .into_iter()
        .chain(card.refs("realizes"))
}

fn body(card: &Card, headings: &[&str]) -> bool {
    card.sections
        .iter()
        .any(|(key, text)| headings.contains(&key.as_str()) && !text.trim().is_empty())
}

fn plan(root: &Root, name: &str, data: &Yaml) -> Result<Option<Prerequisites>> {
    let path = paths::local(
        &root.path,
        &root.path,
        &format!("route/{name}/prerequisites.yaml"),
    )?;
    let active = &data["textbook"]["prerequisites"];
    if active.is_null() || active.as_bool() == Some(false) {
        ensure!(
            !path.try_exists()?,
            "{name}: prerequisites.yaml requires textbook.prerequisites: true"
        );
        return Ok(None);
    }
    ensure!(
        active.as_bool() == Some(true) && path.is_file() && path.metadata()?.len() <= 1024 * 1024,
        "{name}: expected prerequisites.yaml up to 1 MiB"
    );
    let plan: Prerequisites = serde_yaml::from_value(legacy_harness_yaml(&read(&path)?)?)?;
    ensure!(
        !plan.assumed.is_empty() && !plan.needs.is_empty() && plan.needs.len() <= 2048,
        "{name}: expected assumptions and 1–2048 prerequisite uses"
    );
    for (id, label) in &plan.assumed {
        ensure!(
            ID.is_match(id) && !label.trim().is_empty(),
            "{name}: invalid assumption {id}"
        );
    }
    for later in &plan.later {
        ensure!(
            !later.topic.trim().is_empty()
                && !later.location.trim().is_empty()
                && !later.lookup.is_empty()
                && later.lookup.iter().all(|key| !key.trim().is_empty()),
            "{name}: invalid future topic"
        );
    }
    Ok(Some(plan))
}

// A nearby card only counts as teaching a prerequisite if there is an
// unbroken chain of explicit references *and* declared requires edges.
fn cited_edges<'a>(root: &'a Root, order: &[&'a str]) -> Result<HashMap<&'a str, Vec<&'a str>>> {
    let mut equations = HashMap::new();
    for &id in order {
        for label in root.card(id).unwrap().refs("equations") {
            ensure!(
                equations.insert(label, id).is_none(),
                "ambiguous equation {label}"
            );
        }
    }
    let reference = regex::Regex::new(r"\[\[(?:(proof|eq):)?([a-z][a-z0-9-]*)\]\]")?;
    let mut edges = HashMap::new();
    for &id in order {
        let card = root.card(id).unwrap();
        let mut links = HashSet::new();
        for (_, text) in &card.sections {
            for m in reference.captures_iter(text) {
                let label = m.get(2).unwrap().as_str();
                if m.get(1).is_some_and(|kind| kind.as_str() == "eq") {
                    if let Some(&owner) = equations.get(label) {
                        links.insert(owner);
                    }
                } else {
                    links.insert(label);
                }
            }
        }
        let linked = card
            .refs("requires")
            .into_iter()
            .filter(|dep| links.contains(dep) && edges.contains_key(dep))
            .collect();
        edges.insert(id, linked);
    }
    Ok(edges)
}

fn guide(root: &Root, plan: &Prerequisites, order: &[&str], study: &mut Study<'_>) -> Result<()> {
    let positions: HashMap<_, _> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let edges = cited_edges(root, order)?;
    let mut taught = HashSet::new();
    let mut notes = String::new();
    for key in plan.assumed.keys() {
        ensure!(
            !positions.contains_key(key.as_str()),
            "ambiguous assumption {key}"
        );
    }
    for need in &plan.needs {
        let id = need.card.as_str();
        let use_at = *positions
            .get(id)
            .with_context(|| format!("unknown prerequisite use: {id}"))?;
        ensure!(
            !need.topic.trim().is_empty() && need.lookup.iter().all(|key| !key.trim().is_empty()),
            "invalid prerequisite topic at {id}"
        );
        let preparation = match (&need.assume, &need.teach) {
            (Some(key), None) => {
                let label = plan.assumed.get(key).context("undeclared assumption")?;
                format!("既習 · {}", escape(label))
            }
            (None, Some(cards)) if !cards.is_empty() => {
                let mut connected = HashSet::new();
                let mut pending = vec![id];
                while let Some(node) = pending.pop() {
                    if connected.insert(node) {
                        pending.extend(edges[node].iter().copied());
                    }
                }
                let mut last = None;
                let mut links = Vec::new();
                for prerequisite in cards {
                    let key = prerequisite.as_str();
                    let pos = *positions.get(key).context("unknown teaching card")?;
                    let card = root.card(key).context("missing teaching card")?;
                    ensure!(
                        pos < use_at
                            && last.is_none_or(|prior| prior < pos)
                            && connected.contains(key)
                            && card.kind() == "claim"
                            && body(card, &["内容", "Statement"]),
                        "{id}: expected a preceding, cited claim with a statement: {key}"
                    );
                    last = Some(pos);
                    taught.insert(key);
                    links.push(card_link(key, &card.text("title", key)));
                }
                links.join(" → ")
            }
            _ => bail!("{id}: choose one of assume or teach"),
        };
        if study.cards.contains(id) {
            write!(
                notes,
                "<li>{} · {preparation} → {}</li>",
                escape(&need.topic),
                card_link(id, &root.card(id).unwrap().text("title", id))
            )?;
        }
    }
    for &key in order {
        if root.card(key).unwrap().get("supplement").as_bool() == Some(true) {
            ensure!(taught.contains(key), "unused teaching supplement: {key}");
        }
    }
    if !notes.is_empty() {
        write!(study.guide, "<h3>前提と使いどころ</h3><ul>{notes}</ul>")?;
    }
    for later in &plan.later {
        write!(
            study.guide,
            "<p>次に読む · {}（{}）</p>",
            escape(&later.topic),
            escape(&later.location)
        )?;
    }
    Ok(())
}

fn prepare<'a>(
    root: &'a Root,
    route: &str,
    selected: Option<&Json>,
) -> Result<(Study<'a>, Vec<&'a str>, Json)> {
    ensure!(
        ID.is_match(route) && root.errors.is_empty(),
        "invalid Method route or cards"
    );
    let mut study = Study {
        title: if selected.is_some() {
            "抜粋読本"
        } else {
            "講義読本"
        },
        cards: HashSet::new(),
        guide: String::new(),
        lecture: None,
        supplements: BTreeMap::new(),
    };
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    let mut plans = BTreeMap::new();
    let mut dependencies = BTreeMap::new();
    for (name, data) in ordered_routes(root, route)? {
        let mut local = Vec::new();
        for item in sequence(&data["sections"]).flat_map(|s| sequence(&s["items"])) {
            let id = item
                .as_str()
                .or_else(|| item["card"].as_str())
                .filter(|id| ID.is_match(id))
                .context("invalid course card")?;
            let card = root
                .card(id)
                .with_context(|| format!("missing course card {id}"))?;
            if selected.is_none() {
                ensure!(!seen.contains(id), "duplicate course card {id}");
                for dep in requirements(card) {
                    ensure!(
                        seen.contains(dep),
                        "{id}: missing or later prerequisite {dep}"
                    );
                }
            }
            if seen.insert(id) {
                order.push(id);
                local.push(id);
                dependencies.insert(id, requirements(card).collect::<Vec<_>>());
                ensure!(order.len() <= 4096, "course exceeds 4096 cards");
            }
        }
        if let Some(plan) = plan(root, name, data)? {
            plans.insert(name, (local, plan));
        }
        if selected.is_none() {
            for key in ["intro", "reading", "guide"] {
                if let Some(text) = data["textbook"][key].as_str() {
                    write!(study.guide, "<p>{}</p>", escape(text))?;
                }
            }
        }
    }
    ensure!(!order.is_empty(), "empty course");
    if let Some(selection) = selected {
        for id in selection["cards"]
            .as_array()
            .context("missing excerpt cards")?
        {
            study.cards.insert(
                *seen
                    .get(id.as_str().context("invalid excerpt card")?)
                    .context("unknown excerpt card")?,
            );
        }
        write!(
            study.guide,
            "<h2>{}</h2><p>全 {} 枚から {} 枚を選択。参照先の資料は「カードと証拠」に収録。</p>",
            escape(
                selection["target"]["label"]
                    .as_str()
                    .context("missing excerpt label")?
            ),
            order.len(),
            study.cards.len()
        )?;
    } else {
        study.cards = seen;
    }
    let books = supplements::bind(root, &order, &plans, &mut study)?;
    let mut preparation = BTreeMap::new();
    for (name, (ids, plan)) in plans {
        guide(root, &plan, &ids, &mut study)?;
        preparation.insert(name, plan);
    }
    let mut report =
        json!({"route":route,"cards":order,"dependencies":dependencies,"preparation":preparation});
    if !books.is_empty() {
        report["books"] = json!(books);
    }
    Ok((study, order, report))
}

fn exercise(
    root: &Root,
    order: &[&str],
    target: &str,
    blind: bool,
    after: Option<&str>,
) -> Result<()> {
    let step_index = |id: &str| {
        order
            .iter()
            .position(|item| *item == id)
            .filter(|_| root.card(id).is_some_and(|card| card.kind() == "step"))
            .with_context(|| format!("expected a calculation step: {id}"))
    };
    let stop = step_index(target)?;
    let prior = after.map(step_index).transpose()?;
    ensure!(
        prior.is_none_or(|n| n < stop),
        "--after must precede the target"
    );
    let step = root.card(target).unwrap();
    ensure!(
        body(step, &["説明", "Explanation"]),
        "{target}: missing explanation"
    );
    let keep = requirements(step).collect::<HashSet<_>>();
    let mut selected = HashSet::from([target]);
    let mut omitted = Vec::new();
    let mut excerpts = Vec::new();
    for (pos, &id) in order[..=stop].iter().enumerate().rev() {
        if !selected.contains(id) {
            continue;
        }
        if prior.is_some_and(|n| pos <= n && (n == pos || !keep.contains(id))) {
            omitted.push(id);
            continue;
        }
        let card = root.card(id).unwrap();
        selected.extend(requirements(card));
        let mut text = format!("## {} · {id}\n", card.text("title", id));
        for (heading, section) in &card.sections {
            let show = if card.kind() == "step" {
                matches!(
                    heading.as_str(),
                    "導入" | "説明" | "Introduction" | "Explanation"
                ) || (!blind
                    && id == target
                    && matches!(heading.as_str(), "行別解説" | "擬似コード" | "Walkthrough"))
            } else {
                matches!(
                    heading.as_str(),
                    "導入" | "内容" | "証明" | "注意" | "補足" | "Statement" | "Proof"
                )
            };
            if show {
                write!(text, "\n### {heading}\n{section}\n")?;
            }
        }
        excerpts.push(text);
    }
    excerpts.reverse();
    omitted.reverse();
    let mut output = excerpts.join("\n");
    if blind {
        writeln!(
            output,
            "\n初読確認　求める量、根拠となる式、演算順、中間量と検算の条件を説明する。"
        )?;
        if !omitted.is_empty() {
            writeln!(output, "既読の参照先　{}", omitted.join("、"))?;
        }
    } else {
        let code = step.get("code");
        let source = root
            .card(code["src"].as_str().context("missing code source")?)
            .context("unknown source")?;
        let workspace = check::passages::local_workspace(root);
        let base = paths::local(
            workspace,
            &root.path,
            source
                .get("code_root")
                .as_str()
                .context("missing code root")?,
        )?;
        ensure!(base.is_dir(), "missing code directory");
        let name = code["file"].as_str().context("missing file")?;
        let file = paths::local(workspace, &base, name)?;
        ensure!(
            file.is_file() && file.metadata()?.len() <= 16 * 1024 * 1024,
            "missing or oversized code file"
        );
        let lines = check::code_lines(root, step)?.map_err(anyhow::Error::msg)?;
        ensure!(
            file.canonicalize()? == lines.path.canonicalize()? && lines.lines.len() <= 4096,
            "invalid or oversized line range"
        );
        ensure!(
            code.get("fp")
                .is_none_or(|pin| pin.as_str() == Some(&lines.fingerprint())),
            "stale code fingerprint"
        );
        writeln!(output, "\n### {name} ({}–{})", lines.first, lines.last)?;
        for (index, line) in lines.lines.iter().enumerate() {
            writeln!(output, "{:>4}  {line}", lines.first as usize + index)?;
        }
        writeln!(
            output,
            "\n照合　式と実装の演算、添字、等号の条件を行ごとに比べる。"
        )?;
    }
    print!("{output}");
    Ok(())
}

fn render(root: &Root, route: &str, study: &Study<'_>, inputs: &[&str]) -> Result<Artifacts> {
    let config = toml::from_str(&read(&root.path.join("harness.toml"))?)?;
    let expanded = supplements::expanded(root, study);
    let root = expanded.as_ref().unwrap_or(root);
    let figures = figures::FigureRoots::new(root, inputs)?;
    route_only::build(root, route, &config, &figures, Some(study))
}

pub(in super::super) fn command(path: &Path, args: &Args<'_>) -> Result<i32> {
    let blind = args.get("--blind");
    let lecture = args.flags.contains("--lecture");
    ensure!(!lecture || (args.flags.iter().all(|flag| matches!(*flag, "--lecture" | "--plan-pins"))
        && args.values.keys().all(|key|matches!(*key, "--route" | "--pin-new"))),
        "--lecture expects a rendered edition");
    ensure!(
        args.flags.len() - usize::from(lecture)
            + args
                .values
                .keys()
                .filter(|k| !matches!(**k, "--route" | "--after"))
                .count()
            <= 1
            && (blind.is_some() || args.get("--after").is_none()),
        "choose one textbook operation; --after requires --blind"
    );
    ensure!(
        args.multi.is_empty()
            || (blind.is_none() && args.get("--trace").is_none() && !args.flags.contains("--prerequisites")),
        "--figure-root requires a rendered textbook"
    );
    let route = args.get("--route").context("missing route")?;
    let root = load_local(path)?;
    let (mut study, order, report) = prepare(&root, route, None)?;
    if args.flags.contains("--tex") || args.flags.contains("--paper-report") || args.get("--verify-paper").is_some() {
        ensure!(args.multi.is_empty(), "--figure-root requires a rendered textbook");
        let expanded = supplements::expanded(&root, &study);
        super::print::course(expanded.as_ref().unwrap_or(&root), route, &order, args.flags.contains("--tex"), args.get("--verify-paper"))?;
    } else if args.flags.contains("--prerequisites") {
        println!("{report}");
    } else if let Some(target) = blind.or_else(|| args.get("--trace")) {
        let expanded = supplements::expanded(&root, &study);
        exercise(expanded.as_ref().unwrap_or(&root), &order, target, blind.is_some(), args.get("--after"))?;
    } else {
        let kind = if lecture {
            let expanded = supplements::expanded(&root, &study);
            study.lecture = Some(lecture::Outline::new(expanded.as_ref().unwrap_or(&root), &order)?);
            study.title = "連続講義";
            paths::Edition::Lecture
        } else { paths::Edition::Textbook };
        let artifacts = render(&root, route, &study, &args.multi)?;
        return publish(&root, route, args, kind, artifacts);
    }
    Ok(0)
}
