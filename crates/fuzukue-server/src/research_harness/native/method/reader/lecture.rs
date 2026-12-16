//! A continuous local edition. Keep the same order as the course print
//! report and retain links to the underlying evidence for each section.
use super::super::{hash, Json, ID};
use super::*;

pub(super) struct Outline {
    numbers: BTreeMap<String, usize>,
    equations: BTreeMap<String, String>,
    terms: BTreeMap<String, Vec<String>>,
}

impl Outline {
    pub(super) fn new(root: &Root, order: &[&str]) -> Result<Self> {
        let mut numbers = BTreeMap::new();
        let mut equations = BTreeMap::new();
        let mut terms = BTreeMap::<String, Vec<String>>::new();
        let label = regex::Regex::new(r"\\label\{eq:([a-z][a-z0-9-]*)\}")?;
        for (index, &id) in order.iter().enumerate() {
            let card = root.card(id).context("missing lecture card")?;
            numbers.insert(id.to_owned(), index + 1);
            if card.kind() == "term" || card.get("form").as_str() == Some("definition") {
                terms
                    .entry(card.text("title", id))
                    .or_default()
                    .push(id.to_owned());
            }
            let mut declared = card
                .refs("equations")
                .into_iter()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>();
            for (_, text) in &card.sections {
                for m in label.captures_iter(text) {
                    declared.insert(m[1].to_owned());
                }
            }
            for name in declared {
                ensure!(
                    ID.is_match(&name) && equations.insert(name, id.to_owned()).is_none(),
                    "ambiguous lecture equation"
                );
            }
        }
        Ok(Self {
            numbers,
            equations,
            terms,
        })
    }

    pub(super) fn index(&self, root: &Root) -> Result<String> {
        let mut html = String::from("<nav class=\"lecture-index\"><h2>講義の順序</h2><ol>");
        let mut ids = self.numbers.iter().collect::<Vec<_>>();
        ids.sort_by_key(|(_, n)| **n);
        for (id, n) in ids {
            let card = root.card(id).context("missing lecture card")?;
            write!(
                html,
                "<li value=\"{n}\"><a href=\"#lecture-{id}\">{}</a>",
                escape(&card.text("title", id))
            )?;
            if card
                .sections
                .iter()
                .any(|(h, _)| matches!(h.as_str(), "Proof" | "証明"))
            {
                write!(html, " · <a href=\"#lecture-proof-{id}\">証明</a>")?;
            }
            html.push_str("</li>");
        }
        html.push_str("</ol>");
        if !self.equations.is_empty() || !self.terms.is_empty() {
            html.push_str("<h2>用語・式の索引</h2><ul>");
            for (term, ids) in &self.terms {
                write!(html, "<li>{}", escape(term))?;
                for id in ids {
                    write!(
                        html,
                        " · <a href=\"#lecture-{id}\">§{}</a>",
                        self.numbers[id]
                    )?;
                }
                html.push_str("</li>");
            }
            for (eq, id) in &self.equations {
                write!(
                    html,
                    "<li><a href=\"#lecture-{id}\">eq:{eq} · §{}</a></li>",
                    self.numbers[id]
                )?;
            }
            html.push_str("</ul>");
        }
        html.push_str("</nav>");
        Ok(html)
    }

    pub(super) fn article<'a>(
        &self,
        renderer: &mut Renderer<'a>,
        out: &mut String,
        id: &'a str,
        invalid: &HashSet<&str>,
    ) -> Result<()> {
        let card = renderer.root.card(id).context("missing lecture card")?;
        let n = self.numbers.get(id).context("missing lecture number")?;
        write!(
            out,
            "<article id=\"lecture-{id}\" class=\"lecture\"><h4>§{n}　{}</h4>",
            escape(&card.text("title", id))
        )?;
        let mut deps = Vec::new();
        for key in card.refs("requires") {
            let prior = self
                .numbers
                .get(key)
                .filter(|k| *k < n)
                .context("missing or later lecture prerequisite")?;
            deps.push(format!("<a href=\"#lecture-{key}\">§{prior}</a>"));
        }
        if !deps.is_empty() {
            write!(out, "<p>前提　{}</p>", deps.join("、"))?;
        }
        if let Some(gist) = card.get("gist").as_str() {
            out.push_str(&renderer.prose(gist));
        }
        let mut proof = false;
        for (heading, text) in &card.sections {
            if matches!(heading.as_str(), "Proof" | "証明") {
                ensure!(!proof, "duplicate lecture proof");
                proof = true;
                write!(
                    out,
                    "<h5 id=\"lecture-proof-{id}\">{}</h5>",
                    escape(heading)
                )?;
            } else {
                write!(out, "<h5>{}</h5>", escape(heading))?;
            }
            out.push_str(&renderer.prose(text));
        }
        match card.kind() {
            "step" => {
                let code = card.get("code");
                let lines = check::code_lines(renderer.root, card)?.map_err(anyhow::Error::msg)?;
                ensure!(
                    lines.lines.len() <= 4096
                        && code
                            .get("fp")
                            .is_none_or(|fp| fp.as_str() == Some(&lines.fingerprint())),
                    "{id}: excessive or stale code range"
                );
                let file = code["file"]
                    .as_str()
                    .context("missing lecture implementation")?;
                write!(
                    out,
                    "<p><a href=\"code.html#c-{id}-L{}\">{} · {}–{} 行</a></p><pre><code>",
                    lines.first,
                    escape(file),
                    lines.first,
                    lines.last
                )?;
                for (i, line) in lines.lines.iter().enumerate() {
                    writeln!(out, "{:>4}  {}", lines.first as usize + i, escape(line))?;
                }
                out.push_str("</code></pre>");
                for run in card.refs("evidence") {
                    if renderer
                        .root
                        .card(run)
                        .is_some_and(|card| card.kind() == "run")
                    {
                        let record = verified_run(renderer.root, run)?;
                        ensure!(
                            record["files"].get(file).is_some()
                                && renderer.root.card(run).unwrap().get("src") == &code["src"],
                            "{id}: calculation missing from {run}"
                        );
                        saved(out, run, &record)?;
                    }
                }
            }
            "run" => saved(out, id, &verified_run(renderer.root, id)?)?,
            "map" => {
                for passage in sequence(card.get("passages")) {
                    let pid = string(passage, "id");
                    ensure!(!invalid.contains(pid), "{pid}: invalid lecture claims");
                    checked_passage(renderer, passage)?;
                    route_only::render_passage(renderer, out, passage, invalid)?;
                }
            }
            "figure" => figure(renderer, out, id)?,
            "entrance" => {
                for key in card.refs("references") {
                    if renderer
                        .root
                        .card(key)
                        .is_some_and(|c| c.kind() == "figure")
                    {
                        figure(renderer, out, key)?;
                    }
                }
            }
            _ => {}
        }
        for source in sequence(card.get("sources")) {
            let src = source["src"].as_str().context("missing lecture source")?;
            write!(out, "<p>{}</p>", renderer.citation(src, source)?)?;
        }
        write!(
            out,
            "<p class=\"meta\">{}</p></article>",
            card_link(id, "出典・カードと証拠")
        )?;
        ensure!(out.len() <= 32 * 1024 * 1024, "lecture exceeds 32 MiB");
        Ok(())
    }
}

fn verified_run(root: &Root, id: &str) -> Result<Json> {
    ensure!(ID.is_match(id), "invalid lecture run");
    let path = paths::local(&root.path, &root.path, &format!("runs/{id}.json"))?;
    ensure!(
        path.is_file() && path.metadata()?.len() <= 16 * 1024 * 1024,
        "invalid lecture record"
    );
    let record: Json = serde_json::from_str(&read(&path)?)?;
    let run = root
        .card(id)
        .filter(|c| c.kind() == "run")
        .context("missing lecture run")?;
    let stdout = record["stdout"]
        .as_str()
        .context("missing recorded stdout")?;
    ensure!(
        record.get("id").is_none_or(|v| v == id)
            && record["exit"].as_i64() == Some(0)
            && record["stdout_fp"].as_str() == Some(&hash(stdout)[..8])
            && root.run_state(run, &record)? == "ok",
        "stale or failed lecture run {id}"
    );
    Ok(record)
}

fn saved(out: &mut String, id: &str, record: &Json) -> Result<()> {
    write!(
        out,
        "<h5>保存済みの検算 · {}</h5><pre>{}</pre>",
        card_link(id, id),
        escape(record["stdout"].as_str().unwrap_or(""))
    )?;
    Ok(())
}

fn figure(renderer: &mut Renderer<'_>, out: &mut String, id: &str) -> Result<()> {
    ensure!(ID.is_match(id), "invalid lecture figure");
    let figure = renderer
        .preview
        .route_figure(id)
        .context("missing lecture figure")?;
    let ext = match figure.format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::WebP => "webp",
        image::ImageFormat::Gif => "gif",
        _ => bail!("unsupported lecture image"),
    };
    let asset = format!("assets/route/lecture-{id}.{ext}");
    renderer
        .artifacts
        .entry(asset.clone())
        .or_insert_with(|| figure.bytes.clone());
    let card = renderer.root.card(id).context("missing figure card")?;
    write!(out,"<figure><img loading=\"lazy\" src=\"{asset}\" alt=\"{}\"><figcaption>{}</figcaption></figure>",
        escape(&card.text("alt",id)),card_link(id,&card.text("title",id)))?;
    Ok(())
}

fn checked_passage(renderer: &Renderer<'_>, passage: &Yaml) -> Result<()> {
    let id = string(passage, "id");
    let mut ranges = HashMap::new();
    let mut seen = HashSet::new();
    let claims = renderer
        .claims
        .entries(id)
        .map(|v| (string(v, "id"), v))
        .collect::<HashMap<_, _>>();
    let links = passage["links"]
        .as_sequence()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if !links.is_empty() {
        check::passages::reading_code_parts(passage, links)?;
    }
    for item in sequence(&passage["reading"]) {
        let Some(key) = item["ref"].as_str() else {
            continue;
        };
        let link = links
            .iter()
            .find(|link| link["key"].as_str() == Some(key))
            .context("unknown lecture link")?;
        let target = string(link, "card");
        match string(link, "role") {
            "run" => {
                verified_run(renderer.root, target)?;
            }
            "code" => {
                let walk = &link["walkthrough"];
                let first = link["line"].as_i64().context("missing code line")?;
                let end = link["through"].as_i64().unwrap_or(first);
                ensure!(
                    first > ranges.insert(target, end).unwrap_or(0)
                        && end >= first
                        && walk["fingerprint"].is_string()
                        && walk["realization"]
                            .as_sequence()
                            .is_some_and(|v| !v.is_empty()),
                    "{id}: overlapping or unreviewed lecture code"
                );
                let step = renderer
                    .root
                    .card(target)
                    .filter(|c| c.kind() == "step")
                    .context("missing lecture step")?;
                let code = step.get("code");
                let file = code["file"].as_str().context("missing lecture source")?;
                let mut recorded = false;
                for run in step.refs("evidence") {
                    let entry = verified_run(renderer.root, run)?;
                    if entry["files"].get(file).is_some()
                        && renderer.root.card(run).unwrap().get("src") == &code["src"]
                    {
                        recorded = true;
                    }
                }
                ensure!(recorded, "{id}: missing current run for {target}");
                for claim in sequence(&walk["math"]).chain([&walk["claim"]]) {
                    let name = claim.as_str().context("missing lecture claim")?;
                    let entry = claims.get(name).context("unknown lecture claim")?;
                    ensure!(
                        entry["status"].as_str() != Some("open")
                            && sequence(&entry["requires"])
                                .all(|key| key.as_str().is_some_and(|key| seen.contains(key))),
                        "{id}: unreviewed or out-of-order lecture claim {name}"
                    );
                    seen.insert(name);
                }
            }
            _ => {}
        }
    }
    ensure!(
        claims.keys().all(|key| seen.contains(key)),
        "{id}: missing lecture claim placement"
    );
    Ok(())
}
