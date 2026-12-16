//! Edition diagnostics. Measurements do not make a page read or reviewed.
use super::*;
use review::Book;
use std::sync::LazyLock;
const WIDTHS: [&str; 7] = ["1366", "1024", "768", "430", "390", "360", "320"];

fn workload(proof: &Json) -> Result<(&str, u64, u64)> {
    let hash = string(proof, "html_sha256")?;
    ensure!(sha(hash), "invalid HTML digest");
    let html = &proof["html"];
    let cards = html["cards"]
        .as_u64()
        .filter(|n| *n > 0)
        .context("missing card count")?;
    let urls = array(html, "urls")?.len() as u64;
    let links = html["links"]
        .as_u64()
        .and_then(|n| n.checked_sub(urls))
        .filter(|n| *n > 0)
        .context("invalid internal link count")?;
    Ok((hash, cards, links))
}

fn deadline(value: &str, seconds: f64) -> Result<String> {
    use toml::value::Datetime;
    let dt = value.parse::<Datetime>()?;
    let mut d = dt.date.context("missing calendar date")?;
    let t = dt.time.context("missing deadline time")?;
    let zone = dt.offset.context("deadline needs a timezone")?;
    ensure!(seconds <= 3.16e11, "duration out of range");
    let ticks = (i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second))
        * 1_000_000
        + i64::from(t.nanosecond) / 1000
        - (seconds * 1_000_000.).round() as i64;
    let mut days = -ticks.div_euclid(86_400_000_000);
    while days >= i64::from(d.day) {
        days -= i64::from(d.day);
        if d.month == 1 {
            ensure!(d.year > 1, "start outside calendar");
            d.year -= 1;
            d.month = 12;
        } else {
            d.month -= 1;
        }
        d.day = match d.month {
            2 if d.year % 4 == 0 && (d.year % 100 != 0 || d.year % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
    }
    d.day -= days as u8;
    let ticks = ticks.rem_euclid(86_400_000_000);
    let time = ticks / 1_000_000;
    let us = ticks % 1_000_000;
    let fraction = if us == 0 {
        String::new()
    } else {
        format!(".{us:06}")
    };
    Ok(format!(
        "{d}T{:02}:{:02}:{:02}{fraction}{zone}",
        time / 3600,
        time / 60 % 60,
        time % 60
    ))
}

pub(super) fn estimate(root: &Path, source: &str, args: &[String]) -> Result<bool> {
    let candidate = json_file(&path(root, source)?)?;
    let (hash, cards, count) = workload(&candidate)?;
    let actions = count.checked_mul(7).context("volume too large")?;
    let mut seen = BTreeSet::from([hash.to_owned()]);
    let mut rates = Vec::new();
    let (history, due) = match args {
        [files @ .., flag, due] if flag == "--deadline" => (files, Some(due)),
        _ => (args, None),
    };
    ensure!(history.len() >= 2, "need two distinct checked volumes");
    for file in history {
        let receipt = json_file(&path(root, file)?)?;
        let (old, n, links) = workload(&receipt)?;
        ensure!(seen.insert(old.to_owned()), "repeated volume");
        let comparable = |a: u64, b: u64| a <= b.saturating_mul(2) && b <= a.saturating_mul(2);
        ensure!(
            comparable(cards, n) && comparable(count, links),
            "volumes differ by more than a factor of two"
        );
        let walks = &receipt["html"]["walked"];
        ensure!(
            receipt["state"] == "checked"
                && walks.as_object().is_some_and(|m| m.len() == 7)
                && WIDTHS.iter().all(|w| walks[w].as_u64() == Some(links)),
            "incomplete seven-width checked walk"
        );
        let seconds = receipt.get("preview_walk").unwrap_or(&receipt)["seconds"]
            .as_f64()
            .filter(|s| s.is_finite() && *s > 0.)
            .context("invalid walk duration")?;
        rates.push(seconds / (links as f64 * n as f64));
    }
    rates.sort_by(f64::total_cmp);
    let n = rates.len();
    let mid = (rates[(n - 1) / 2] + rates[n / 2]) / 2.;
    let scale = |r: f64| (r * count as f64 * cards as f64 * 100.).round() / 100.;
    let high = scale(rates[n - 1]);
    ensure!(high.is_finite(), "estimated duration out of range");
    let mut report = json!({"planning_only":true,"html_sha256":hash,"samples":n,"cards":cards,"expected_actions":actions,
        "seconds":{"low":scale(rates[0]),"typical":scale(mid),"high":high}});
    if let Some(due) = due {
        report["start_by_high_estimate"] = json!(deadline(due, high)?);
    }
    write_json(&report)?;
    Ok(true)
}

pub(super) fn density(root: &Path, book: &Book, args: &[String]) -> Result<bool> {
    let [flag, edition, option, aux] = args else {
        bail!("{USAGE}")
    };
    ensure!(flag == "--edition" && option == "--aux", "{USAGE}");
    let plan = json_file(&folder(root, edition)?.join("checks.json"))?;
    let tex = String::from_utf8(bytes(&path(root, aux)?)?)?;
    let mut pages = BTreeMap::new();
    for hit in Regex::new(r"(?m)^\\newlabel\{card:([a-z0-9-]+)\}\{\{[^{}]*\}\{([0-9]+)\}")?
        .captures_iter(&tex)
    {
        let page = hit[2].parse::<u64>()?;
        ensure!(
            page > 0 && pages.insert(hit[1].to_owned(), page).is_none(),
            "ambiguous AUX label"
        );
    }
    let mut seen = BTreeSet::new();
    let mut sections = Vec::new();
    let mut adaptations = BTreeMap::<String, BTreeSet<String>>::new();
    let mut questions = adaptations.clone();
    let mut leads = adaptations.clone();
    let mention = Regex::new(r"\[\[[^\]]+\]\]")?;
    let formula = Regex::new(r"\$[^$\n]+\$")?;
    let mut last = 0;
    for row in array(&plan, "reading_plan")? {
        let ids = strings(array(row, "placed")?)?;
        ensure!(
            !ids.is_empty()
                && strings(array(row, "focus")?)?
                    .iter()
                    .all(|x| ids.contains(x)),
            "missing placement or focus"
        );
        for id in &ids {
            let page = *pages.get(*id).context("missing AUX target")?;
            ensure!(
                seen.insert(*id) && page >= last,
                "duplicate or reversed placement"
            );
            last = page;
            let item = book.items.get(*id).context("unknown edition card")?;
            if item.kind() == "A5" {
                ensure!(!item.field("solution").is_empty(), "missing answer in {id}");
                let question = mention.replace_all(item.field("question"), "");
                let shape = formula.replace_all(&question, "□");
                if !shape.trim().is_empty() {
                    questions
                        .entry(shape.trim().to_string())
                        .or_default()
                        .insert(id.to_string());
                }
            }
            for field in ["definition", "solution", "verification", "steps"] {
                let lead = item.field(field).split('。').next().unwrap_or("").trim();
                if lead.chars().count() >= 16 && !lead.contains(['$', '\n']) {
                    leads
                        .entry(lead.to_string())
                        .or_default()
                        .insert(id.to_string());
                }
            }
        }
        let start = pages[ids[0]];
        let span = last - start + 1;
        sections.push(json!({"section":row["number"],"title":row["title"],"first":start,"last_start":last,"span":span,
            "inspect":!(10..=30).contains(&span),"exercises":array(row,"exercises")?.len(),"focus":row["focus"],"question":row["question"],"outcome":row["outcome"]}));
    }
    ensure!(
        !seen.is_empty() && seen.len() == pages.len(),
        "aux/edition mismatch"
    );
    for card in book.items.values().filter(|item| item.kind() == "C2") {
        for map in list(&card.meta, "maps_to")? {
            let key = string(map, "card")?;
            if seen.contains(key) && book.items[key].kind() == "A5" {
                if let Some(diff) = map["diff"].as_str().filter(|s| !s.trim().is_empty()) {
                    adaptations
                        .entry(diff.trim().to_string())
                        .or_default()
                        .insert(key.to_string());
                }
            }
        }
    }
    let repeats = |groups: BTreeMap<String, BTreeSet<String>>| {
        groups
            .into_iter()
            .filter(|(_, ids)| ids.len() >= 3)
            .map(|(sample, ids)| json!({"sample":sample,"ids":ids}))
            .collect::<Vec<_>>()
    };
    write_json(
        &json!({"sections":sections,"repeated_adaptations":repeats(adaptations),"repeated_openings":repeats(leads),
        "repeated_question_forms":repeats(questions)}),
    )?;
    Ok(true)
}

#[derive(Serialize, Clone, Copy)]
pub(super) struct Span {
    pub start: u32,
    pub end: u32,
    pub pdf: u32,
    pub last: u32,
}

fn ranges(text: &str) -> Result<Vec<(u32, u32)>> {
    text.split([',', '，', '、'])
        .map(|s| {
            let mut fields = s.split(['-', '–', '—']);
            let a = fields.next().unwrap().trim().parse()?;
            let b = fields
                .next()
                .map(|s| s.trim().parse())
                .transpose()?
                .unwrap_or(a);
            Ok((a, b))
        })
        .collect()
}

fn parse(text: &str, annotated: bool) -> Result<Vec<Span>> {
    static PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        let number = r"[1-9][0-9]{0,5}";
        let range = format!(r"{number}(?:\s*[-–—]\s*{number})?");
        let list = format!(r"{range}(?:\s*[,，、]\s*{range})*");
        let p = r"\s*(?:pp?\.\s*)?";
        [
            Regex::new(&format!(
                r"(?i)\bprint(?:ed)?{p}({list})\s*/\s*(?:combined\s+)?PDF{p}({list})$"
            ))
            .unwrap(),
            Regex::new(&format!(r"(?i)\bprint(?:ed)?\s*/\s*PDF{p}({list})$")).unwrap(),
            Regex::new(&format!(
                r"印刷\s*({range})\s*頁[、,]\s*PDF\s*({range})\s*頁$"
            ))
            .unwrap(),
        ]
    });
    static MARK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-z])(?:print(?:ed)?|PDF|印刷)").unwrap());
    static NOTE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:\([^()（）\n]+\)|（[^()（）\n]+）)$").unwrap());
    ensure!(
        !text.is_empty() && text.chars().count() <= 2048,
        "invalid locator"
    );
    let mut pairs = Vec::new();
    for part in text.split([';', '；']) {
        let mut clause = part.trim();
        if annotated {
            if let Some(note) = NOTE.find(clause) {
                ensure!(
                    !MARK.is_match(note.as_str())
                        && !note.as_str().contains(['§', '頁'])
                        && !note.as_str().chars().any(char::is_numeric),
                    "ambiguous note"
                );
                clause = clause[..note.start()].trim_end();
            }
        }
        let cap = PATTERNS
            .iter()
            .find_map(|r| r.captures(clause))
            .context("unresolved clause")?;
        ensure!(
            !MARK.is_match(&clause[..cap.get(0).unwrap().start()]),
            "unresolved clause"
        );
        let printed = ranges(&cap[1])?;
        let physical = ranges(cap.get(2).map_or(&cap[1], |m| m.as_str()))?;
        ensure!(printed.len() == physical.len(), "unpaired page lists");
        for ((start, end), (pdf, last)) in printed.into_iter().zip(physical) {
            ensure!(
                end >= start && last >= pdf && end - start == last - pdf,
                "inconsistent spans"
            );
            pairs.push(Span {
                start,
                end,
                pdf,
                last,
            });
        }
    }
    Ok(pairs)
}

pub(super) fn locators(root: &Path, book: &Book, args: &[String]) -> Result<bool> {
    let (sources, rest) = match args {
        [key, file, rest @ ..] if key == "--source-plan" => {
            (Some(json_file(&path(root, file)?)?), rest)
        }
        _ => (None, args),
    };
    let dest = output_path(root, rest)?;
    let mut registry = BTreeMap::new();
    let mut locators = BTreeMap::new();
    let mut cards = Vec::new();
    let mut counts = BTreeMap::<&str, usize>::new();
    let mut label_counts = BTreeMap::<String, usize>::new();
    for id in book.placed()? {
        let card = &book.items[id];
        if !card.kind().starts_with('A') {
            continue;
        }
        let mut keys = Vec::new();
        for row in list(&card.meta, "sources")? {
            let sid = string(row, "src")?;
            let loc = row["loc"].as_str().context("invalid locator")?;
            let src = book
                .items
                .get(sid)
                .filter(|c| c.kind() == "C1")
                .context("unknown C1 source")?;
            let hash = &src.meta["sha256"];
            let key = digest(legacy_json(&json!([sid, hash, loc])).as_bytes());
            let item = locators
                .entry(key.clone())
                .or_insert_with(|| json!({"source":sid,"edition":hash,"loc":loc}));
            keys.push(key);
            if item.get("pairs").is_none() && item.get("hold").is_none() {
                let spans = match parse(loc, false) {
                    Ok(v) => {
                        item["pairs"] = json!(v);
                        Some(v)
                    }
                    Err(e) => {
                        item["hold"] = json!(e.to_string());
                        let spans = parse(loc, true).ok();
                        if let Some(v) = &spans {
                            item["annotated_candidates"] = json!(v);
                        }
                        spans
                    }
                };
                if let Some(plan) = &sources {
                    let hash = hash
                        .as_str()
                        .filter(|s| sha(s))
                        .context("missing edition digest")?;
                    if !registry.contains_key(hash) {
                        let mut paths = BTreeSet::new();
                        for file in array(plan, "sources")? {
                            if file["sha256"] == hash {
                                paths.insert(path(root, string(file, "path")?)?);
                            }
                        }
                        ensure!(
                            paths.len() == 1,
                            "source hash needs exactly one registered PDF"
                        );
                        registry.insert(hash, pdf::labels(paths.first().unwrap(), hash)?);
                    }
                    if let Some(v) = spans {
                        let status = pdf::compare_labels(&registry[hash], &v);
                        *label_counts
                            .entry(string(&status, "state")?.to_owned())
                            .or_default() += 1;
                        item["pdf_labels"] = status;
                    } else {
                        *label_counts.entry("unresolved".to_owned()).or_default() += 1;
                    }
                }
            }
            *counts
                .entry(if item.get("hold").is_some() {
                    "held"
                } else {
                    "paired"
                })
                .or_default() += 1;
        }
        *counts.entry("cards").or_default() += 1;
        if keys.is_empty() {
            *counts.entry("no_locator").or_default() += 1;
        }
        cards.push(json!({"id":id,"kind":card.kind(),"file_sha256":card.file_sha256,"public_sha256":public::version(book,id)?,"locators":keys,"proves":card.meta["proves"]}));
    }
    counts.insert("unique", locators.len());
    let mut report = json!({"state":"candidates-only","route":book.route.slug,"counts":counts,"cards":cards,"locators":locators});
    if sources.is_some() {
        report["label_counts_by_locator"] = json!(label_counts);
    }
    emit_json(dest.as_deref(), &report)?;
    if dest.is_some() {
        write_json(&counts)?;
    }
    Ok(true)
}
