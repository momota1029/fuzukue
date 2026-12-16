//! A lookup term is not a grant to include a book. Resolve only explicitly
//! adopted, proof-sensitive pins in the selected portion of the course.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Basis {
    #[serde(rename = "ref")]
    reference: String,
    mode: String,
    reason: String,
    version: String,
    #[serde(default)]
    bridge: BTreeMap<String, Yaml>,
}

// Preserve the deck on disk and in memory, including the original anchors.
pub(super) fn expanded(root: &Root, study: &Study<'_>) -> Option<Root> {
    if study.supplements.is_empty() {
        return None;
    }
    let mut cards = root.cards.clone();
    for (id, card) in &study.supplements {
        cards[root.index[id]].1 = card.clone();
    }
    Some(Root {
        path: root.path.clone(),
        cards,
        index: root.index.clone(),
        routes: root.routes.clone(),
        errors: root.errors.clone(),
    })
}

pub(super) fn bind(
    root: &Root,
    order: &[&str],
    plans: &BTreeMap<&str, (Vec<&str>, Prerequisites)>,
    study: &mut Study<'_>,
) -> Result<BTreeMap<String, Json>> {
    let config = toml::from_str(&read(&root.path.join("harness.toml"))?)?;
    let mut books = Books::new(root, &config);
    let mut records = BTreeMap::new();
    let mut budget = 0usize;
    let mut all_labels = HashSet::new();
    for &id in order.iter().filter(|id| study.cards.contains(**id)) {
        let card = root.card(id).context("missing lesson card")?;
        let marked = card.sections.iter().any(|(_, s)| s.contains("{{book:"));
        if card.get("book_basis").is_null() {
            ensure!(
                !marked && card.get("book_displays").is_null(),
                "{id}: missing explicit book_basis"
            );
            continue;
        }
        let (ids, plan) = plans
            .values()
            .find(|(ids, _)| ids.contains(&id))
            .with_context(|| format!("{id}: book_basis requires a preparation guide"))?;
        let basis: Basis = serde_yaml::from_value(card.get("book_basis").clone())
            .with_context(|| format!("{id}: invalid book_basis"))?;
        ensure!(
            card.kind() == "claim"
                && !basis.reason.trim().is_empty()
                && matches!(basis.mode.as_str(), "inline" | "compare" | "specialize"),
            "{id}: specify a Book mode and a reason on a claim"
        );
        let reference = &basis.reference;
        ensure!(
            reference
                .split_once(':')
                .is_some_and(|(ns, c)| ID.is_match(ns) && ID.is_match(c)),
            "{id}: invalid Book reference"
        );
        let version = books.version(reference)?;
        ensure!(
            basis.version == version,
            "{id}: STALE-BOOK {reference}, review the selected edition and proof"
        );
        let (_, fact) = books
            .excerpts(reference)?
            .into_iter()
            .next()
            .context("missing adopted Book statement")?;
        let statement = fact["statement"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .context("missing Book statement")?;
        let proof = fact["proof"].as_str().unwrap_or("");
        let title = fact["title"].as_str().unwrap_or(reference);
        let proof_id = fact["proof_id"].as_str().unwrap_or("");
        let kind = fact["kind"].as_str().unwrap_or("");
        let direct: BTreeSet<_> = fact["requires"]
            .as_array()
            .context("missing Book requirements")?
            .iter()
            .map(|v| v.as_str().context("invalid Book requirement"))
            .collect::<Result<_>>()?;
        ensure!(
            direct
                .iter()
                .copied()
                .eq(basis.bridge.keys().map(String::as_str)),
            "{id}: bridge must cover exactly the selected statement and proof requirements"
        );
        let mut links = BTreeMap::new();
        for (src, to) in &basis.bridge {
            let link = if let Some(key) = to.as_str() {
                if let Some(label) = plan.assumed.get(key) {
                    format!("「{label}」")
                } else {
                    ensure!(
                        card.refs("requires").contains(&key)
                            && ids
                                .iter()
                                .take_while(|item| **item != id)
                                .any(|item| *item == key),
                        "{id}: invalid bridge target {key}"
                    );
                    format!("[[{key}]]")
                }
            } else {
                let field = match kind {
                    "A1" if card.get("form").as_str() == Some("definition") => "restrict",
                    "A2" if body(card, &["証明", "Proof"]) => "instead",
                    _ => bail!("{id}: invalid bridge replacement"),
                };
                ensure!(
                    basis.mode == "specialize" && to.as_mapping().is_some_and(|m| m.len() == 1),
                    "{id}: invalid specialization"
                );
                to[field]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("missing specialization reason")?
                    .to_owned()
            };
            links.insert(src.as_str(), link);
        }
        let mut labels = Vec::new();
        if basis.mode == "inline" {
            let form = card.get("form").as_str().unwrap_or("");
            let valid = match kind {
                "A1" => form == "definition",
                "A2" => {
                    form == fact["env"].as_str().unwrap_or("theorem") && !proof.trim().is_empty()
                }
                "A4" => form == "example",
                "" => true, // native fact graph, without the legacy A-series tags
                _ => false,
            };
            ensure!(valid, "{id}: inconsistent Book claim form");
            ensure!(
                statement.len() + proof.len() <= 8 * 1024 * 1024,
                "Book source exceeds 8 MiB"
            );
            let displays = card.get("book_displays");
            ensure!(
                displays.is_null() || displays.is_sequence(),
                "{id}: expected a list of book_displays"
            );
            let mut names = displays.as_sequence().into_iter().flatten();
            let mut adopted = card.clone();
            let mut placed = (false, false);
            for (heading, content) in &mut adopted.sections {
                let text = match (heading.as_str(), content.trim()) {
                    ("内容" | "Statement", "{{book:statement}}") if !placed.0 => {
                        placed.0 = true;
                        statement
                    }
                    ("証明" | "Proof", "{{book:proof}}")
                        if !placed.1 && !proof.trim().is_empty() =>
                    {
                        placed.1 = true;
                        proof
                    }
                    ("内容" | "Statement" | "証明" | "Proof", _) => {
                        bail!("{id}: expected a whole Book statement or proof marker")
                    }
                    _ => {
                        ensure!(!content.contains("{{book:"), "{id}: unexpected Book marker");
                        continue;
                    }
                };
                let expanded = inline_text(text, &links)?;
                *content = display_labels(&expanded, &mut names, &mut labels)
                    .with_context(|| format!("{id}: invalid Book equation"))?;
                budget += content.len();
                ensure!(budget <= 8 * 1024 * 1024, "Book lesson exceeds 8 MiB");
            }
            ensure!(
                placed.0 && (proof.trim().is_empty() || placed.1),
                "{id}: missing Book statement or proof marker"
            );
            ensure!(names.next().is_none(), "{id}: unused book_displays");
            ensure!(
                labels.iter().all(|name| all_labels.insert(name.clone())),
                "duplicate Book equation label"
            );
            study.supplements.insert(id.to_owned(), adopted);
        } else {
            ensure!(
                !marked
                    && card.get("book_displays").is_null()
                    && body(card, &["内容", "Statement"]),
                "{id}: provide a local statement"
            );
            if basis.mode == "compare" {
                ensure!(body(card, &["注意", "Note"]), "{id}: missing comparison");
            } else if !proof.trim().is_empty() {
                ensure!(
                    body(card, &["証明", "Proof"]),
                    "{id}: missing specialized proof"
                );
            }
        }
        // The print and exercise views read the card sections, not the guide.
        study
            .supplements
            .entry(id.to_owned())
            .or_insert_with(|| card.clone())
            .sections
            .push((
                "補足".to_owned(),
                format!("Book · {reference} · {proof_id} · {version}"),
            ));
        write!(
            study.guide,
            "<p class=\"book-basis\">{} · {} · {} <code>{}</code> · {} <code>{}</code><br>{}</p>",
            card_link(id, &card.text("title", id)),
            escape(&basis.mode),
            escape(title),
            escape(reference),
            escape(proof_id),
            escape(&version),
            escape(&basis.reason)
        )?;
        records.insert(id.to_owned(),json!({"ref":reference,"version":version,"title":title,
            "mode":basis.mode,"reason":basis.reason,"proof":proof_id,"direct":direct,"bridge":basis.bridge,
            "equations":labels}));
    }
    Ok(records)
}

fn inline_text(text: &str, links: &BTreeMap<&str, String>) -> Result<String> {
    ensure!(!text.contains("{{book:"), "nested Book marker");
    let mut rest = text;
    let mut out = String::new();
    while let Some((start, after)) = rest.split_once("[[") {
        let (key, end) = after.split_once("]]").context("incomplete Book mention")?;
        out.push_str(start);
        out.push_str(
            links
                .get(key)
                .with_context(|| format!("unmapped Book mention {key}"))?,
        );
        ensure!(out.len() <= 8 * 1024 * 1024, "Book expansion exceeds 8 MiB");
        rest = end;
    }
    out.push_str(rest);
    Ok(out)
}

// Consume names only for unlabelled displays, in reading order, across both
// the statement and its selected proof. Do not change the source Book.
fn display_labels<'a>(
    text: &str,
    names: &mut impl Iterator<Item = &'a Yaml>,
    labels: &mut Vec<String>,
) -> Result<String> {
    use regex::Regex;
    use std::sync::LazyLock;
    static DISPLAY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\\\[(.*?)\\\]|\\begin\{equation\}(.*?)\\end\{equation\}").unwrap()
    });
    static LABEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\label\{eq:([a-z][a-z0-9-]*)\}").unwrap());
    static UNSUPPORTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\(?:(?:begin|end)\{(?:equation|align|gather|multline)|\[|\]|cref|eqref)")
            .unwrap()
    });
    let mut out = String::new();
    let mut pos = 0;
    for row in DISPLAY.captures_iter(text) {
        let full = row.get(0).unwrap();
        let source = row.get(1).or_else(|| row.get(2)).unwrap().as_str().trim();
        ensure!(!source.is_empty(), "empty Book equation");
        out.push_str(&text[pos..full.start()]);
        let explicit = LABEL.captures(source);
        let key = if let Some(ref c) = explicit {
            ensure!(
                source.matches(r"\label").count() == 1,
                "multiple equation labels"
            );
            c[1].to_string()
        } else {
            ensure!(!source.contains(r"\label"), "unsupported Book label");
            names
                .next()
                .and_then(Yaml::as_str)
                .filter(|name| ID.is_match(name))
                .context("missing or invalid book_displays entry")?
                .to_owned()
        };
        out.push_str("\n\n$$");
        out.push_str(source);
        if explicit.is_none() {
            write!(out, r"\label{{eq:{key}}}")?;
        }
        out.push_str("$$\n\n");
        labels.push(key);
        pos = full.end();
    }
    out.push_str(&text[pos..]);
    ensure!(
        !UNSUPPORTED.is_match(&out),
        "unsupported or unmatched Book display or reference"
    );
    Ok(out.trim().to_owned())
}
