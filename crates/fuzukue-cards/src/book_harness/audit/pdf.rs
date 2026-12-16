//! Read PDF objects as qpdf JSON. Never execute document actions.
use super::{edition::Span, *};

struct Pdf(Json);

impl Pdf {
    fn inspect(file: &Path, expected: Option<&str>) -> Result<Self> {
        let hash = digest(&bytes(file)?);
        if let Some(pin) = expected {
            ensure!(hash == pin, "PDF digest changed");
        }
        let result = std::process::Command::new("qpdf")
            .args(["--json", "--json-stream-data=none"])
            .arg(file)
            .output()
            .context("PDF inspection requires qpdf with JSON support")?;
        ensure!(result.status.success(), "qpdf rejected {}", file.display());
        ensure!(
            digest(&bytes(file)?) == hash,
            "PDF changed during inspection"
        );
        let pdf = Self(serde_json::from_slice(&result.stdout)?);
        ensure!(
            pdf.0["version"] == 2 && !array(&pdf.0, "pages")?.is_empty(),
            "expected nonempty qpdf JSON version 2"
        );
        Ok(pdf)
    }

    fn resolve<'a>(&'a self, mut v: &'a Json) -> Result<&'a Json> {
        for _ in 0..32 {
            let Some(key) = v.as_str().filter(|s| s.ends_with(" R") && !s.contains(':')) else {
                return Ok(v);
            };
            v = self.0["qpdf"][1][format!("obj:{key}")]
                .get("value")
                .context("unresolved PDF reference")?;
        }
        bail!("cyclic PDF reference")
    }

    fn root(&self) -> Result<&Json> {
        self.resolve(&self.0["qpdf"][1]["trailer"]["value"]["/Root"])
    }

    fn destinations(&self) -> Result<BTreeMap<String, u64>> {
        let mut result = BTreeMap::new();
        let mut pages = BTreeMap::new();
        for (index, page) in array(&self.0, "pages")?.iter().enumerate() {
            pages.insert(string(page, "object")?, index as u64 + 1);
        }
        let mut add = |key: &str, value: &Json| -> Result<()> {
            let value = self.resolve(value)?;
            let destination = self.resolve(value.get("/D").unwrap_or(value))?;
            let page = destination[0]
                .as_str()
                .and_then(|s| pages.get(s))
                .context("destination does not point to a page")?;
            ensure!(
                result.insert(key.to_owned(), *page).is_none(),
                "duplicate named destination {key}"
            );
            Ok(())
        };
        let root = self.root()?;
        if let Some(dict) = self.resolve(&root["/Dests"])?.as_object() {
            for (name, value) in dict {
                add(name.trim_start_matches('/'), value)?;
            }
        }
        let tree = self.resolve(&root["/Names"])?;
        if !tree["/Dests"].is_null() {
            let mut pending = vec![&tree["/Dests"]];
            let mut seen = BTreeSet::new();
            while let Some(item) = pending.pop() {
                if let Some(key) = item.as_str() {
                    ensure!(seen.insert(key), "cyclic name tree");
                }
                let node = self.resolve(item)?;
                if let Some(children) = node.get("/Kids") {
                    pending.extend(
                        self.resolve(children)?
                            .as_array()
                            .context("invalid destination children")?,
                    );
                }
                if let Some(entries) = node.get("/Names") {
                    for pair in self
                        .resolve(entries)?
                        .as_array()
                        .context("invalid name tree entries")?
                        .chunks(2)
                    {
                        ensure!(pair.len() == 2, "unpaired name tree");
                        add(text(self.resolve(&pair[0])?)?, &pair[1])?;
                    }
                }
            }
        }
        Ok(result)
    }

    fn remote_links(&self) -> Result<Vec<(String, String)>> {
        let mut links = Vec::new();
        for item in array(&self.0, "pages")? {
            let page = self.resolve(&item["object"])?;
            let Some(raw) = page.get("/Annots") else {
                continue;
            };
            for annot in self
                .resolve(raw)?
                .as_array()
                .context("invalid annotations")?
            {
                let link = self.resolve(annot)?;
                ensure!(link["/Subtype"] == "/Link", "unexpected PDF annotation");
                let action = self.resolve(&link["/A"])?;
                ensure!(action["/S"] == "/GoToR", "expected remote link action");
                let file = text(self.resolve(&action["/F"])?)?;
                let target = text(self.resolve(&action["/D"])?)?;
                links.push((file.to_owned(), target.to_owned()));
            }
        }
        Ok(links)
    }
}

fn text(v: &Json) -> Result<&str> {
    let raw = v.as_str().context("expected PDF string")?;
    raw.strip_prefix("u:")
        .or_else(|| raw.strip_prefix('/'))
        .context("expected Unicode PDF string")
}

pub(super) struct Labels {
    pages: usize,
    explicit: Option<Vec<Option<u64>>>,
}

pub(super) fn labels(file: &Path, hash: &str) -> Result<Labels> {
    let pdf = Pdf::inspect(file, Some(hash))?;
    let pages = array(&pdf.0, "pages")?;
    let explicit = if pdf.root()?["/PageLabels"].is_null() {
        None
    } else {
        Some(
            pages
                .iter()
                .map(|page| {
                    let label = &page["label"];
                    if label["/S"] != "/D" || label.get("/P").is_some_and(|p| p != "u:") {
                        return None;
                    }
                    label["/St"].as_u64()
                })
                .collect(),
        )
    };
    Ok(Labels {
        pages: pages.len(),
        explicit,
    })
}

pub(super) fn compare_labels(labels: &Labels, spans: &[Span]) -> Json {
    if spans.is_empty() || spans.iter().any(|span| span.last as usize > labels.pages) {
        return json!({"state":"outside"});
    }
    let Some(values) = &labels.explicit else {
        return json!({"state":"no-labels"});
    };
    for span in spans {
        for (printed, pdf) in (span.start..=span.end).zip(span.pdf..=span.last) {
            if values[pdf as usize - 1] != Some(u64::from(printed)) {
                return json!({"state":"mismatch","printed":printed,"pdf":pdf});
            }
        }
    }
    json!({"state":"same"})
}

fn html(source: &str) -> Result<(BTreeMap<String, usize>, Vec<String>)> {
    let tag = Regex::new(
        r#"(?is)<!--.*?-->|<(?:script|style)\b[^>]*>.*?</(?:script|style)\s*>|<([a-z][a-z0-9:-]*)(?:[^'"<>]|"[^"]*"|'[^']*')*>"#,
    )?;
    let field = Regex::new(
        r#"(?i)\s+([a-z_:][-a-z0-9_:.]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?"#,
    )?;
    let mut ids = BTreeMap::new();
    let mut links = Vec::new();
    for elem in tag.captures_iter(source) {
        let Some(name) = elem.get(1) else {
            continue;
        };
        let mut found = BTreeSet::new();
        for attr in field.captures_iter(&elem[0]) {
            let key = attr[1].to_ascii_lowercase();
            if !matches!(key.as_str(), "id" | "href") {
                continue;
            }
            ensure!(found.insert(key.clone()), "duplicate HTML attribute");
            let value = (2..=4)
                .find_map(|n| attr.get(n))
                .context("missing HTML attribute value")?
                .as_str()
                .replace("&amp;", "&");
            if key == "id" {
                *ids.entry(value).or_default() += 1;
            } else if name.as_str().eq_ignore_ascii_case("a") {
                links.push(value);
            }
        }
    }
    Ok((ids, links))
}

pub(super) fn links(root: &Path, lesson: &str, args: &[String]) -> Result<bool> {
    let [parent, proof, targets] = args else {
        bail!("{USAGE}")
    };
    let lesson = folder(root, lesson)?;
    let parent = folder(root, parent)?;
    ensure!(
        parent.parent() == lesson.parent() && parent != lesson,
        "use sibling lesson and parent"
    );
    let name = parent
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid parent folder")?;
    ensure!(
        Regex::new("^[a-z0-9][a-z0-9_-]*$")?.is_match(name),
        "invalid parent name"
    );
    let proof = json_file(&path(root, proof)?)?;
    ensure!(proof["state"] == "checked", "unchecked parent");
    let source = bytes(&parent.join("index.html"))?;
    ensure!(
        digest(&source) == proof["html_sha256"],
        "parent HTML changed"
    );
    let (ids, _) = html(std::str::from_utf8(&source)?)?;
    let dest = Pdf::inspect(
        &parent.join("book.pdf"),
        Some(string(&proof, "pdf_sha256")?),
    )?
    .destinations()?;
    let targets = json_file(&path(root, targets)?)?;
    let mut mapping = BTreeMap::new();
    for (key, entry) in targets.as_object().context("expected a target map")? {
        ensure!(
            entry["anchor"] == *key && ids.get(key) == Some(&1),
            "ambiguous HTML anchor {key}"
        );
        let remote = string(entry, "destination")?;
        ensure!(
            dest.contains_key(remote) && dest.get(remote).copied() == entry["page"].as_u64(),
            "missing or moved PDF target {remote}"
        );
        mapping.insert(format!("../{name}/index.html#{key}"), remote);
    }
    let (_, links) = html(&String::from_utf8(bytes(&lesson.join("index.html"))?)?)?;
    ensure!(
        !links.is_empty() && links.iter().collect::<BTreeSet<_>>() == mapping.keys().collect(),
        "unexpected or missing handout target"
    );
    let actual = Pdf::inspect(&lesson.join("book.pdf"), None)?.remote_links()?;
    ensure!(
        actual.len() == links.len(),
        "annotation count differs, including repeated links"
    );
    for (i, (link, (file, target))) in links.iter().zip(actual).enumerate() {
        ensure!(
            file == format!("../{name}/book.pdf") && mapping[link] == target,
            "link {} out of order or points elsewhere",
            i + 1
        );
    }
    write_json(
        &json!({"occurrences":links.len(),"unique":mapping.len(),"repeated":links.len()-mapping.len()}),
    )?;
    Ok(true)
}
