//! Report mechanical checks separately from the editorial questions.
use super::*;
use std::{collections::VecDeque, sync::LazyLock};

fn words(text: &str, strip_math: bool) -> Vec<String> {
    static MATH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\$\$.*?\$\$|\$.*?\$|\\\[.*?\\\]|\\\(.*?\\\)|\\begin\{(?:equation|align|gather|multline)\*?\}.*?\\end\{(?:equation|align|gather|multline)\*?\}").unwrap()
    });
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[A-Za-z]+\*?|\\.").unwrap());
    let text = if strip_math {
        MATH.replace_all(text, " ")
    } else {
        text.into()
    };
    COMMAND
        .replace_all(&text, " ")
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn overlap(book: &Book, paths: &[PathBuf]) -> Result<Json> {
    let mut windows = BTreeMap::<String, Vec<(&str, usize)>>::new();
    for id in book.placed()? {
        let item = &book.items[id];
        let text = crate::markdown::card_sections(&item.body)
            .filter(|(name, _)| section_key(item.kind(), name).is_some())
            .map(|(_, s)| s)
            .collect::<Vec<_>>()
            .join("\n");
        let tokens = words(&text, true);
        for (offset, window) in tokens.windows(8).enumerate() {
            if window.iter().map(String::len).sum::<usize>() >= 20
                && window.iter().collect::<BTreeSet<_>>().len() >= 4
            {
                windows
                    .entry(window.join(" "))
                    .or_default()
                    .push((id, offset));
            }
        }
    }
    let mut files = 0usize;
    let mut total = 0usize;
    let mut found = BTreeMap::<&str, BTreeSet<usize>>::new();
    for origin in paths {
        let mut queue = VecDeque::new();
        for entry in WalkDir::new(origin).follow_links(false).sort_by_file_name() {
            let entry = entry?;
            let file = entry.path();
            if !entry.file_type().is_file()
                || (origin != file && file.extension().is_none_or(|ext| ext != "txt"))
            {
                continue;
            }
            files += 1;
            for token in words(&String::from_utf8_lossy(&bytes(file)?), false) {
                total += 1;
                if queue.len() == 8 {
                    queue.pop_front();
                }
                queue.push_back(token);
                if queue.len() == 8 {
                    let key = queue.make_contiguous().join(" ");
                    if let Some(matches) = windows.get(&key) {
                        for (id, pos) in matches {
                            found.entry(id).or_default().insert(*pos);
                        }
                    }
                }
            }
        }
    }
    let mut hits = Vec::new();
    for (id, positions) in found {
        let (mut run, mut longest, mut prev) = (0usize, 0usize, None);
        for i in &positions {
            run = if prev == Some(*i) { run + 1 } else { 1 };
            longest = longest.max(run);
            prev = Some(i + 1);
        }
        if longest + 7 >= 12 {
            hits.push(json!({"id":id,"run_words":longest+7,"matching_ngrams":positions.len()}));
        }
    }
    Ok(json!({"files":files,"words":total,"hits":hits,"language":"English"}))
}

pub(in super::super) fn trial(root: &Path, book: &Book, args: &[String]) -> Result<bool> {
    let mut source = None;
    let mut input = None;
    let mut texts = Vec::new();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            bail!("{USAGE}")
        };
        match flag.as_str() {
            "--source-id" => ensure!(
                source.replace(value.as_str()).is_none(),
                "duplicate source ID"
            ),
            "--source-text" => texts.push(path(root, value)?),
            "--review-input" => ensure!(
                input.replace(folder(root, value)?).is_none(),
                "duplicate input"
            ),
            _ => bail!("{USAGE}"),
        }
    }
    let source = source.context("missing --source-id")?;
    ensure!(!texts.is_empty(), "missing --source-text");
    let mut checks = BTreeMap::new();
    let placed = book.placed()?;
    let mut broken = BTreeSet::new();
    for id in &placed {
        let card = &book.items[*id];
        for dep in card.targets()? {
            if !book.items.contains_key(dep) {
                broken.insert(dep);
            }
        }
        if card.sections.is_empty() {
            broken.insert(*id);
        }
    }
    checks.insert("route_integrity", !placed.is_empty() && broken.is_empty());
    checks.insert(
        "source_record",
        book.items.get(source).is_some_and(|c| c.kind() == "C1"),
    );
    let rows = book
        .items
        .values()
        .filter(|c| c.kind() == "C2")
        .collect::<Vec<_>>();
    checks.insert("mapping_rows", !rows.is_empty());
    let cites = |card: &&Item, loc: bool| {
        card.meta["sources"].as_array().is_some_and(|refs| {
            refs.iter().any(|row| {
                row["src"] == source
                    && (!loc || row["loc"].as_str().is_some_and(|s| !s.trim().is_empty()))
            })
        })
    };
    checks.insert(
        "source_locators",
        !rows.is_empty() && rows.iter().all(|c| cites(c, true)),
    );
    checks.insert(
        "scope_audited",
        !rows.is_empty()
            && rows.iter().all(|c| {
                matches!(
                    c.meta["scope_audit"].as_str(),
                    Some("OK" | "PARTIAL" | "MISSING" | "OUT")
                )
            }),
    );
    let facts = book
        .items
        .values()
        .filter(|c| c.kind().starts_with('A') && cites(c, false))
        .collect::<Vec<_>>();
    checks.insert("source_cited", !facts.is_empty());
    checks.insert(
        "searched",
        facts.iter().filter(|c| c.kind() != "A3").all(|c| {
            c.meta["searched"]
                .as_object()
                .is_some_and(|m| !m.is_empty())
        }),
    );
    checks.insert(
        "no_legacy",
        book.items.values().all(|c| c.meta["legacy"] != true),
    );
    let proofs = book
        .items
        .values()
        .filter(|c| c.kind() == "A3")
        .collect::<Vec<_>>();
    let by = Regex::new(r"\[by:\s*([^\]]+)\]")?;
    let mut proof_ok = !proofs.is_empty();
    for card in proofs {
        let required = card.refs("requires")?.into_iter().collect::<BTreeSet<_>>();
        let cites = by
            .captures_iter(card.field("steps"))
            .flat_map(|m| m.get(1).unwrap().as_str().split(',').map(str::trim))
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>();
        // The old trial ran book.check first. Extra step citations and
        // unknown prerequisites must fail even for proofs outside the route.
        proof_ok &= card.meta["proves"]
            .as_str()
            .and_then(|id| book.items.get(id))
            .is_some_and(|target| matches!(target.kind(), "A1" | "A2" | "A5"))
            && cites == required
            && required.iter().all(|id| book.items.contains_key(*id));
    }
    checks.insert("proof_citations", proof_ok);
    let matches = overlap(book, &texts)?;
    checks.insert(
        "english_verbatim",
        matches["words"] != 0 && array(&matches, "hits")?.is_empty(),
    );
    let mut report = Json::Null;
    if let Some(dir) = input {
        report = compare(book, &dir, None)?;
        checks.insert("frozen_review", report["ok"] == true);
    }
    let ok = checks.values().all(|v| *v);
    write_json(
        &json!({"ok":ok,"checks":checks,"broken":broken,"overlap":matches,"review":report,"approval_granted":false,
        "manual":["誤記の修正と原著との差を確認","演習の言い換えと解答を検証","ゼロと負数を含む境界条件を点検","証明の全段階を精査","独立審査の有無を明記"]}),
    )?;
    Ok(ok)
}
