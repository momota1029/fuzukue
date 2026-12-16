use super::super::{ID, REFERENCES};
use super::*;

const MODE: &str = "ルート読本（Route-only reader）";

pub(super) fn build(
    root: &Root,
    route: &str,
    config: &toml::Table,
    figure_roots: &figures::FigureRoots<'_>,
    study: Option<&textbook::Study<'_>>,
) -> Result<Artifacts> {
    ensure!(root.errors.is_empty(), "{}", root.errors.join("\n"));
    paths::preflight(root, config, Some(figure_roots))?;

    let routes = ordered_routes(root,route)?;
    let selected = |id: &str| study.is_none_or(|study| study.cards.contains(id));
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut passages = HashSet::new();
    let mut explicit_cards = HashSet::new();
    for &(name, data) in &routes {
        for item in sequence(&data["sections"]).flat_map(|section| sequence(&section["items"])) {
            let id = item_id(item)?;
            if !selected(id) {
                continue;
            }
            explicit_cards.insert(id);
            add(&mut ids, &mut seen, id);
        }
        for (id, _) in ledgers(root, name).filter(|(id, _)| selected(id)) {
            add(&mut ids, &mut seen, id);
        }
    }
    let claims = ClaimReadings::load(root, config)?;
    let mut labels = HashMap::new();
    let mut index = 0;
    while let Some(&id) = ids.get(index) {
        if let Some(card) = root.card(id) {
            for (field, target) in references(card) {
                if check::external(field, target).is_none() {
                    add(&mut ids, &mut seen, target);
                }
            }
            if card.kind() == "map" {
                for data in sequence(card.get("passages")) {
                    let passage = string(data, "id");
                    ensure!(
                        ID.is_match(passage) && passages.insert(passage),
                        "READER-PASSAGE {id}: invalid or duplicate passage ID {passage}"
                    );
                    for link in items(data) {
                        let Some(target) = link["card"].as_str() else {
                            continue;
                        };
                        if link["role"] == "math" {
                            if let Ok(fact) = writing_fact(root, config, target) {
                                for binding in sequence(fact.get("reader_code")) {
                                    if let Some(target) = known_card_id(root, &binding["card"]) {
                                        add(&mut ids, &mut seen, target);
                                    }
                                }
                            }
                        } else if link["role"] != "book" {
                            add(&mut ids, &mut seen, target);
                        }
                    }
                    for claim in claims.entries(passage) {
                        let id = string(claim, "id");
                        labels.insert(claim_id(passage, id), id.to_owned());
                        if let Some(source) = known_card_id(root, &claim["origin"]["src"]) {
                            add(&mut ids, &mut seen, source);
                        }
                    }
                }
            }
        }
        index += 1;
    }

    let route_names: HashSet<_> = routes.iter().map(|&(name, _)| name).collect();
    let figures = figure_roots.load(root, &ids)?;
    let mut issues = check::diagnostics_with_figures(root, None, Some(&figures))?;
    for (name, _) in &routes {
        check::check_route(root, name, &mut issues);
    }
    let invalid_claims: HashSet<_> = issues
        .iter()
        .filter(|issue| issue.level == Level::Err && issue.code == "CLAIM-READING")
        .map(|issue| issue.id.as_str())
        .collect();
    let mut warnings = BTreeSet::new();
    for issue in &issues {
        if issue.level != Level::Info
            && (seen.contains(issue.id.as_str())
                || route_names.contains(issue.id.as_str())
                || passages.contains(issue.id.as_str())
                || issue.id == "harness")
        {
            warnings.insert(format!("{} {}: {}", issue.code, issue.id, issue.message));
        }
    }
    if config.get("reader").and_then(|r| r.get("fact_page")).is_some_and(|v| v.as_bool() != Some(false)) {
        warnings.insert("READER-UNAVAILABLE fact_page: ルート読本の対象外".into());
    }

    let mut renderer = Renderer {
        root,
        config,
        preview: Preview::route_reader(root, route, &ids, &figures),
        books: Books::new(root, config),
        claims,
        labels,
        writing_facts: HashMap::new(),
        fact_count: 0,
        warnings,
        figures: HashMap::new(),
        artifacts: BTreeMap::new(),
        route_only: true,
    };
    let title = format!(
        "{} · {}",
        study.map_or(MODE, |study| study.title),
        root.routes[route]["title"].as_str().unwrap_or(route)
    );
    let mut body = study.map_or_else(String::new, |study| study.guide.clone());
    let lecture = study.and_then(|view| view.lecture.as_ref());
    if let Some(lecture) = lecture {
        body.push_str(&lecture.index(root)?);
    }
    let mut placed = HashSet::new();
    let mut toc = String::new();
    for (index, (name, data)) in routes.into_iter().enumerate() {
        let included = |section: &Yaml| sequence(&section["items"]).any(|item| item_id(item).is_ok_and(selected));
        if study.is_some() && !sequence(&data["sections"]).any(included) {
            continue;
        }
        let route_title = escape(data["title"].as_str().unwrap_or(name));
        let path = escape(&format!("route/{name}/route.yaml"));
        let order = data["order"].as_str().unwrap_or("strict");
        write!(toc, "<li><a href=\"#route-{index}\">{route_title}</a></li>")?;
        write!(body, "<section id=\"route-{index}\"><h2>{route_title}</h2><p><code>{path}</code> · order: {order}</p>")?;
        for section in sequence(&data["sections"]) {
            if study.is_some() && !included(section) {
                continue;
            }
            body.push_str("<section>");
            if let Some(title) = section["title"].as_str() {
                write!(body, "<h3>{}</h3>", escape(title))?;
            }
            for item in sequence(&section["items"]) {
                let id = item_id(item)?;
                if !selected(id) {
                    continue;
                }
                if let Some(lecture) = lecture {
                    ensure!(placed.insert(id), "repeated lecture card {id}");
                    lecture.article(&mut renderer, &mut body, id, &invalid_claims)?;
                    continue;
                }
                let gist = study.is_none() && item["show"].as_str().or(data["show"].as_str()) == Some("gist");
                render_card(
                    &mut renderer,
                    &mut body,
                    id,
                    gist,
                    &mut placed,
                    &invalid_claims,
                )?;
            }
            body.push_str("</section>");
        }
        let mut ledger_open = false;
        for (id, _) in ledgers(root, name).filter(|(id, _)| selected(id)) {
            if !explicit_cards.contains(id) && !placed.contains(id) {
                if !ledger_open {
                    body.push_str("<section><h3>対応表・所見（ファイル順）</h3>");
                    ledger_open = true;
                }
                render_card(
                    &mut renderer,
                    &mut body,
                    id,
                    false,
                    &mut placed,
                    &invalid_claims,
                )?;
            }
        }
        if ledger_open {
            body.push_str("</section>");
        }
        body.push_str("</section>");
    }

    // A focused textbook or excerpt must not pull in the whole paper.
    if study.is_none() {
        if let Some(ledger) = original::route_ledger(root, config, &placed, &mut renderer.warnings)? {
            toc.push_str("<li><a href=\"#paragraph-ledger\">段落表</a></li>");
            body.push_str(&ledger);
        }
        let images = original::render(
            root, config, original::Scope::Route(&ids),
            &mut renderer.warnings, &mut renderer.artifacts,
        )?;
        if !images.is_empty() {
            toc.push_str("<li><a href=\"#originals\">原文画像</a></li>");
            body.push_str("<section id=\"originals\"><h2>原文画像</h2>");
            for (_, region) in images {
                body.push_str(&region);
            }
            body.push_str("</section>");
        }
    }
    if lecture.is_some() {
        ensure!(!renderer.warnings.iter().any(|message| message.starts_with("READER-WALKTHROUGH")
            || message.starts_with("PASSAGE-ORDER") || message.starts_with("STALE-PASSAGE")),
            "stale or incomplete lecture walkthrough");
    }
    let code = renderer.preview.evidence_page(&title, &ids)?;
    if renderer.preview.used_tex_fallback() {
        renderer
            .warnings
            .insert("READER-MATH: 数式はカードの TeX 表記".into());
    }
    let mut diagnostics = String::new();
    if !renderer.warnings.is_empty() {
        diagnostics
            .push_str("<details open class=\"reader-diagnostics\"><summary>診断</summary><ul>");
        for warning in &renderer.warnings {
            eprintln!("{warning}");
            write!(diagnostics, "<li>{}</li>", escape(warning))?;
        }
        diagnostics.push_str("</ul></details>");
    }
    let title = escape(&title);
    let index = format!(concat!(
        "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
        "{csp}<title>{title}</title><style>{css}</style></head><body><main><h1>{title}</h1>",
        "<p>登録されたルートとカードを読む版です。原文の翻訳・網羅性は扱いません。検算欄は保存済み記録の状態を示します。</p>",
        "<nav><a href=\"code.html\">カードと証拠</a><ol>{toc}</ol></nav>{diagnostics}{body}</main></body></html>"
    ), csp = ROUTE_CSP, title = title, css = html::CSS, toc = toc, diagnostics = diagnostics, body = body);
    renderer
        .artifacts
        .insert("index.html".into(), index.into_bytes());
    renderer
        .artifacts
        .insert("code.html".into(), code.into_bytes());
    Ok(renderer.artifacts)
}

fn known_card_id<'a>(root: &'a Root, value: &Yaml) -> Option<&'a str> {
    root.card(value.as_str()?)?.get("id").as_str()
}

pub(super) fn collect_routes<'a>(
    root: &'a Root,
    name: &str,
    active: &mut HashSet<&'a str>,
    seen: &mut HashSet<&'a str>,
    routes: &mut Vec<(&'a str, &'a Yaml)>,
) -> Result<()> {
    let (name, data) = root
        .routes
        .get_key_value(name)
        .with_context(|| format!("READER-ROUTE: missing route {name}"))?;
    let name = name.as_str();
    ensure!(
        active.insert(name),
        "READER-ORDER: route inclusion cycle at {name}"
    );
    if seen.insert(name) {
        ensure!(data.is_mapping(), "READER-ROUTE {name}: expected mapping");
        if let Some(order) = data.get("order") {
            ensure!(
                matches!(order.as_str(), Some("strict" | "free")),
                "READER-ORDER {name}: expected strict or free"
            );
        }
        for field in ["includes", "sections"] {
            ensure!(
                data.get(field).is_none_or(Yaml::is_sequence),
                "READER-ORDER {name}: {field} must be a list"
            );
        }
        for section in sequence(&data["sections"]) {
            ensure!(
                section.is_mapping()
                    && section["items"].is_sequence()
                    && section.get("title").is_none_or(Yaml::is_string),
                "READER-ORDER {name}: invalid route section"
            );
        }
        for include in sequence(&data["includes"]) {
            let include = include
                .as_str()
                .filter(|name| valid_route_name(name))
                .with_context(|| format!("READER-ORDER {name}: invalid route include"))?;
            collect_routes(root, include, active, seen, routes)
                .with_context(|| format!("included by {name}"))?;
        }
        routes.push((name, data));
    }
    active.remove(name);
    Ok(())
}

fn item_id(item: &Yaml) -> Result<&str> {
    item.as_str()
        .or_else(|| item["card"].as_str())
        .filter(|id| ID.is_match(id))
        .context("READER-ORDER: expected a route item with a valid card ID")
}

fn ledgers<'a>(root: &'a Root, route: &'a str) -> impl Iterator<Item = (&'a str, &'a Card)> {
    let dir = root.path.join("route").join(route);
    let maps = dir.join("map");
    let findings = dir.join("finding");
    root.cards
        .iter()
        .filter(move |(_, card)| {
            (card.kind() == "map" && card.path.starts_with(&maps))
                || (card.kind() == "finding" && card.path.starts_with(&findings))
        })
        .map(|(id, card)| (id.as_str(), card))
}

fn add<'a>(ids: &mut Vec<&'a str>, seen: &mut HashSet<&'a str>, id: &'a str) {
    if seen.insert(id) {
        ids.push(id);
    }
}

fn references(card: &Card) -> impl Iterator<Item = (&str, &str)> {
    REFERENCES
        .iter()
        .copied()
        .chain(["variant_of", "src", "borrows"])
        .flat_map(|field| {
            card.refs(field)
                .into_iter()
                .map(move |target| (field, target))
        })
        .chain(
            sequence(card.get("sources"))
                .filter_map(|row| row["src"].as_str())
                .map(|id| ("sources", id)),
        )
        .chain(
            sequence(card.get("relations"))
                .filter_map(|row| row["to"].as_str())
                .map(|id| ("relations", id)),
        )
        .chain(
            card.get("anchors")
                .as_mapping()
                .into_iter()
                .flat_map(|map| map.keys())
                .filter_map(Yaml::as_str)
                .map(|id| ("anchors", id)),
        )
        .chain(card.get("code")["src"].as_str().map(|id| ("code.src", id)))
        .chain(
            card.get("lineage")["proposal"]["src"]
                .as_str()
                .map(|id| ("lineage", id)),
        )
        .chain(check::mentions(card).map(|id| ("[[…]]", id)))
}

fn render_card<'a>(
    renderer: &mut Renderer<'a>,
    output: &mut String,
    id: &'a str,
    gist: bool,
    placed: &mut HashSet<&'a str>,
    invalid_claims: &HashSet<&str>,
) -> Result<()> {
    let Some(card) = renderer.root.card(id) else {
        let warning = format!("READER-LINK {id}: カードなし");
        renderer.warnings.insert(warning.clone());
        write!(output, "<p>{}</p>", escape(&warning))?;
        return Ok(());
    };
    let path = card.path.strip_prefix(&renderer.root.path)?;
    write!(
        output,
        "<article class=\"card\"><h4>{}</h4><p class=\"meta\">{} · <code>{}</code>",
        card_link(id, &card.text("title", id)),
        escape(card.kind()),
        escape(&super::super::super::portable_path(path))
    )?;
    if let Some(origin) = card.get("origin").as_str() {
        write!(output, " · origin: {}", escape(origin))?;
    }
    if card.kind() == "finding" && !card.get("target").is_null() {
        write!(
            output,
            " · 対象 <code>{}</code>",
            escape(&yaml_text(card.get("target")))
        )?;
    }
    if card.kind() == "run" {
        let state = check::record_state(renderer.root, id)?.unwrap_or("missing");
        let label = if state == "ok" {
            "保存記録は現行"
        } else {
            run_label(state)
        };
        write!(output, " · <span data-run-state=\"{state}\">{label}</span>")?;
    }
    output.push_str("</p>");
    if let Some(text) = card.get("gist").as_str() {
        output.push_str(&renderer.prose(text));
    }
    if !gist {
        for (heading, text) in &card.sections {
            write!(
                output,
                "<h5>{}</h5>{}",
                escape(heading),
                renderer.prose(text)
            )?;
        }
    }
    let mut links = HashSet::new();
    for (field, target) in references(card).filter(|pair| links.insert(*pair)) {
        let reference = if check::external(field, target).is_some() {
            format!("外部文献 <code>{}</code>", escape(target))
        } else if let Some(card) = renderer.root.card(target) {
            card_link(target, &card.text("title", target))
        } else {
            let warning = format!("READER-LINK {id}: {field} → {target} (カードなし)");
            renderer.warnings.insert(warning);
            format!("{}（カードなし）", escape(target))
        };
        write!(output, "<p class=\"meta\">{field} · {reference}</p>")?;
    }
    for locator in sequence(card.get("sources")) {
        if let Some(source) = locator["src"].as_str().filter(|source| {
            renderer
                .root
                .card(source)
                .is_some_and(|card| card.kind() == "source")
        }) {
            write!(output, "<p>{}</p>", renderer.citation(source, locator)?)?;
        }
    }
    if card.kind() == "source" {
        write!(output, "<p>{}</p>", renderer.citation(id, &Yaml::Null)?)?;
    }
    if card.get("lineage").is_mapping() {
        match renderer.lineage(card) {
            Ok(lineage) => output.push_str(&lineage),
            Err(error) => {
                renderer
                    .warnings
                    .insert(format!("READER-LINEAGE {id}: {error:#}"));
            }
        }
    }
    if placed.insert(id) && card.kind() == "map" {
        for data in sequence(card.get("passages")) {
            render_passage(renderer, output, data, invalid_claims)?;
        }
    }
    output.push_str("</article>");
    Ok(())
}

pub(super) fn render_passage<'a>(
    renderer: &mut Renderer<'a>,
    output: &mut String,
    data: &'a Yaml,
    invalid_claims: &HashSet<&str>,
) -> Result<()> {
    let id = string(data, "id");
    let passage = Passage {
        data,
        id,
        position: 0,
        end: 0,
    };
    write!(
        output,
        "<section id=\"passage-{id}\"><h5>{}</h5><p>記録上の原文位置 <code>{}</code></p>",
        escape(data["summary"].as_str().unwrap_or(id)),
        escape(&yaml_text(&data["at"]))
    )?;
    for (field, label) in [("source_note", "原文注"), ("probe", "検算メモ")] {
        if let Some(text) = data[field].as_str() {
            write!(output, "<p><b>{label}</b></p>{}", renderer.prose(text))?;
        }
    }
    let ordered = data.get("reading").is_some()
        || check::passages::reader_option(renderer.config, "ordered_reading");
    let links = data["links"]
        .as_sequence()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let order = if ordered {
        check::passages::reading_code_parts(data, links).map(|_| ())
    } else {
        Ok(())
    };
    let mut details = Vec::new();
    let mut steps = Vec::new();
    if order.is_ok() && !invalid_claims.contains(id) {
        for link in links.iter().filter(|link| link["walkthrough"].is_mapping()) {
            if !link["key"].as_str().is_some_and(|key| ID.is_match(key))
                || links.iter().filter(|row| row["key"] == link["key"]).count() != 1
            {
                renderer
                    .warnings
                    .insert(format!("READER-WALKTHROUGH {id}: invalid or repeated key"));
                continue;
            }
            let step = Step {
                passage: &passage,
                link,
                number: (steps.len() + 1).to_string(),
            };
            match renderer.step(&step, &mut String::new()) {
                Ok(detail) => {
                    steps.push(step);
                    details.push(detail);
                }
                Err(error) => {
                    renderer
                        .warnings
                        .insert(format!("READER-WALKTHROUGH {id}: {error:#}"));
                }
            }
        }
    }
    let steps: Vec<_> = steps.iter().collect();
    if let Err(error) = order {
        let warning = format!("PASSAGE-ORDER {id}: {error:#}");
        renderer.warnings.insert(warning.clone());
        write!(output, "<p>{}</p>", escape(&warning))?;
    } else {
        output.push_str(&renderer.reading(&passage, &steps)?);
    }
    if !invalid_claims.contains(id) {
        output.push_str(&renderer.proofs(&passage, &steps)?);
        for detail in details {
            output.push_str(&detail);
        }
    }
    output.push_str("</section>");
    Ok(())
}
