use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::legacy_harness_yaml;
use fuzukue_reading::html::escape;
use regex::Regex;
use roxmltree::{Document, Node};

use super::super::{hash, html::file_url, normalize_space, read, sequence, yaml_text, Yaml};
use super::paths::local;

pub(super) struct Section {
    pub number: String,
    pub title: String,
    pub html: String,
    pub pdf_page: Option<usize>,
    paragraphs: Vec<(usize, Option<String>)>,
    equations: HashMap<u64, usize>,
    algorithms: HashMap<u64, (usize, Vec<usize>)>,
}

impl Section {
    pub fn load(root: &Path, manifest: &str) -> Result<Vec<Self>> {
        let manifest = local(root, root, manifest)?;
        let rows = legacy_harness_yaml(&read(&manifest)?)?;
        let rows = rows
            .as_sequence()
            .filter(|rows| !rows.is_empty())
            .context("READER-TRANSLATION: expected a nonempty section list")?;
        let mut seen = HashSet::new();
        let mut anchors = HashSet::new();
        rows.iter()
            .map(|row| {
                let number = yaml_text(&row["id"]);
                ensure!(
                    super::original::valid_section(&number) && seen.insert(number.clone()),
                    "READER-TRANSLATION: invalid or duplicate section {number}"
                );
                let title = row["title"]
                    .as_str()
                    .filter(|title| !title.trim().is_empty())
                    .with_context(|| format!("READER-TRANSLATION: section {number} needs title"))?;
                let file = row["file"]
                    .as_str()
                    .with_context(|| format!("section {number} needs file"))?;
                let path = local(root, manifest.parent().context("outline directory")?, file)?;
                let html = sanitize(
                    root,
                    path.parent().context("translation directory")?,
                    &read(&path)?,
                    &mut anchors,
                )
                .with_context(|| format!("READER-HTML: {}", path.display()))?;
                let pdf_page = row.get("pdf_page").map(|page| page.as_u64()
                    .and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0)
                    .context("READER-REGION: invalid pdf_page")).transpose()?;
                Self::index(number, title.to_owned(), html, pdf_page)
            })
            .collect()
    }

    fn index(number: String, title: String, html: String, pdf_page: Option<usize>) -> Result<Self> {
        static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]+>").unwrap());
        static ANNOTATION: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?s)<annotation[^>]*>.*?</annotation>").unwrap());
        let wrapped = format!("<reader>{html}</reader>");
        let doc = Document::parse(&wrapped)?;
        let mut paragraphs = Vec::new();
        let mut equations = HashMap::new();
        let mut algorithms = HashMap::new();
        let mut pending = None;
        for node in doc.root_element().children().filter(Node::is_element) {
            let end = node.range().end - "<reader>".len();
            if node.has_tag_name("p") {
                for label in node
                    .descendants()
                    .filter(|node| node.has_tag_name("mtext"))
                    .filter_map(|node| node.text())
                {
                    if let Some(eq) = label
                        .strip_prefix("(原")
                        .and_then(|s| s.strip_suffix(')'))
                        .and_then(|s| s.parse().ok())
                    {
                        ensure!(
                            equations.insert(eq, end).is_none(),
                            "READER-LOCATION: duplicate equation {eq} in §{number}"
                        );
                    }
                }
                if let Some(name) = node
                    .children()
                    .filter(|node| node.has_tag_name("strong"))
                    .find_map(|node| node.text())
                {
                    if let Some((index, _)) = name
                        .strip_prefix("Algorithm ")
                        .and_then(|name| name.split_once('：'))
                    {
                        pending = index.parse().ok();
                    }
                }
                let original = &wrapped[node.range()];
                let text =
                    normalize_space(&TAGS.replace_all(&ANNOTATION.replace_all(original, ""), " "));
                let fp = (!original.contains("<!--caption-") && !text.is_empty())
                    .then(|| hash(text)[..8].to_owned());
                paragraphs.push((end, fp));
            } else if node.has_tag_name("ol") {
                if let Some(algorithm) = pending.take() {
                    let steps = node
                        .children()
                        .filter(|node| node.has_tag_name("li"))
                        .map(|node| node.range().end - "<reader>".len() - "</li>".len())
                        .collect();
                    ensure!(
                        algorithms.insert(algorithm, (end, steps)).is_none(),
                        "READER-LOCATION: duplicate Algorithm {algorithm} in §{number}"
                    );
                }
            }
        }
        Ok(Self {
            number,
            title,
            html,
            pdf_page,
            paragraphs,
            equations,
            algorithms,
        })
    }

    // A list item can hold the marker. Its claims and figures go after the list.
    pub fn locate(&self, at: &Yaml) -> Option<(usize, usize)> {
        let position = if at["heading"].as_bool() == Some(true) {
            0
        } else if let Some(index) = at["paragraph"].as_u64() {
            self.paragraphs
                .get(usize::try_from(index.checked_sub(1)?).ok()?)?
                .0
        } else if let Some(index) = at["equation"].as_u64() {
            *self.equations.get(&index)?
        } else {
            let (end, steps) = self.algorithms.get(&at["algorithm"].as_u64()?)?;
            let step = usize::try_from(at["step"].as_u64()?.checked_sub(1)?).ok()?;
            return Some((*steps.get(step)?, *end));
        };
        Some((position, position))
    }

    pub fn coverage(
        &self,
        ledger: &Yaml,
        passages: &[&Yaml],
        known: &HashSet<&str>,
    ) -> Result<String> {
        let mut covered = HashMap::<usize, Vec<&str>>::new();
        for passage in passages {
            let at = &passage["at"];
            if at["paragraph"].is_number() || at["equation"].is_number() {
                let (end, _) = self.locate(at).context("READER-LOCATION: coverage")?;
                covered
                    .entry(end)
                    .or_default()
                    .push(passage["id"].as_str().unwrap_or_default());
            }
        }
        let mut html = String::new();
        let mut seen = HashSet::new();
        for (index, (end, fp)) in self.paragraphs.iter().enumerate() {
            let index = index + 1;
            let entry = ledger
                .get(Yaml::from(index))
                .or_else(|| ledger.get(index.to_string()));
            let label = format!("§{} 第{index}段落", self.number);
            if entry.is_some() {
                seen.insert(index);
            }
            let detail = match (fp, covered.get(end), entry) {
                (_, Some(_), Some(_)) | (None, _, Some(_)) => {
                    bail!("READER-LEDGER {label}: redundant entry")
                }
                (None, _, None) => "図・空欄".to_owned(),
                (Some(_), Some(ids), None) => ids
                    .iter()
                    .map(|id| format!("<a href=\"#A-{id}\">{id}</a>"))
                    .collect::<Vec<_>>()
                    .join(" · "),
                (Some(fp), None, Some(entry)) => {
                    ensure!(
                        entry["fp"].as_str() == Some(fp),
                        "READER-LEDGER {label}: stale fingerprint (current {fp})"
                    );
                    if let Some(note) = entry["none"]
                        .as_str()
                        .filter(|note| !note.trim().is_empty())
                    {
                        escape(note)
                    } else if let Some(id) =
                        entry["passage"].as_str().filter(|id| known.contains(id))
                    {
                        format!("<a href=\"#A-{id}\">{id}</a>")
                    } else {
                        bail!("READER-LEDGER {label}: expected none or a known passage");
                    }
                }
                (Some(fp), None, None) => {
                    bail!("READER-LEDGER {label}: passage or ledger entry required ({fp})")
                }
            };
            html.push_str(&format!("<tr data-paragraph=\"{}:{index}\"><th>{label}</th><td>{}</td><td>{detail}</td></tr>", self.number, fp.as_deref().unwrap_or("")));
        }
        ensure!(
            ledger.as_mapping().map_or(0, |entries| entries.len()) == seen.len(),
            "READER-LEDGER §{}: entries without matching paragraphs",
            self.number
        );
        Ok(html)
    }
}

fn sanitize(root: &Path, base: &Path, html: &str, anchors: &mut HashSet<String>) -> Result<String> {
    // HTML and XML interpret CDATA, processing instructions and some comment
    // openings differently. Never pass those constructs to an HTML parser.
    ensure!(
        !html.contains("<![CDATA[") && !html.contains("<?"),
        "unsupported HTML markup"
    );
    static VOID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<(?:br|hr|img|wbr|col)(?:\s[^<>]*?)?\s*>").unwrap());
    let html = html.replace("&nbsp;", "&#160;");
    let html = VOID.replace_all(&html, |capture: &regex::Captures<'_>| {
        let tag = &capture[0];
        if tag.ends_with("/>") {
            tag.to_owned()
        } else {
            format!("{}/>", &tag[..tag.len() - 1])
        }
    });
    let mut wrapped = format!("<reader>{html}</reader>");
    let doc = Document::parse(&wrapped)
        .context("expected a balanced HTML fragment with XML-compatible markup")?;
    for comment in doc
        .descendants()
        .filter(Node::is_comment)
        .filter_map(|node| node.text())
    {
        ensure!(
            !comment.starts_with(['>', '-']),
            "unsupported HTML comment opening"
        );
    }
    let mut edits = BTreeMap::new();
    const HTML: &str = "a abbr b blockquote br caption cite code col colgroup dd del div dl dt em figcaption figure h1 h2 h3 h4 h5 h6 hr i img kbd li mark ol p pre q s samp section small span strong sub sup table tbody td th thead tfoot tr u ul var wbr";
    const MATH: &str = "math maction menclose merror mfenced mfrac mi mmultiscripts mn mo mover mpadded mphantom mprescripts mroot mrow ms mspace msqrt mstyle msub msubsup msup mtable mtd mtext mtr munder munderover none semantics annotation";
    const ATTRS: &str = "class title lang dir role aria-label aria-hidden alt width height loading rowspan colspan scope start reversed value type display mathvariant mathsize mathcolor mathbackground movablelimits fence stretchy separator lspace rspace accent accentunder form symmetric maxsize minsize largeop scriptlevel displaystyle columnalign rowalign columnspacing rowspacing notation encoding linethickness";
    for node in doc
        .root_element()
        .descendants()
        .filter(|node| node.is_element() && *node != doc.root_element())
    {
        let tag = node.tag_name();
        let name = tag.name();
        ensure!(
            match tag.namespace() {
                None | Some("http://www.w3.org/1999/xhtml") => HTML
                    .split_whitespace()
                    .chain(MATH.split_whitespace())
                    .any(|tag| tag == name),
                Some("http://www.w3.org/1998/Math/MathML") =>
                    MATH.split_whitespace().any(|tag| tag == name),
                _ => false,
            },
            "unsupported or unsafe element <{name}>"
        );
        for attr in node.attributes() {
            ensure!(
                attr.namespace().is_none(),
                "unsupported namespaced attribute {}",
                attr.name()
            );
            match (name, attr.name()) {
                ("a", "href") => {
                    let href = safe_href(root, base, attr.value())?;
                    let range = attr.range_value();
                    edits.insert(range.start, (range.end, href));
                }
                ("img", "src") => {
                    let file = local(root, base, attr.value())?;
                    ensure!(
                        is_raster(&file) && file.is_file(),
                        "missing or unsupported local image {}",
                        file.display()
                    );
                    let range = attr.range_value();
                    edits.insert(range.start, (range.end, file_url(&file)?));
                }
                (_, "id") => ensure!(
                    !attr.value().is_empty() && anchors.insert(attr.value().to_owned()),
                    "empty or duplicate translation anchor {}",
                    attr.value()
                ),
                (_, "style") => ensure!(
                    safe_style(attr.value()),
                    "unsupported or unsafe inline style"
                ),
                (_, key) => ensure!(
                    ATTRS.split_whitespace().any(|attr| attr == key),
                    "unsupported or unsafe attribute {key} on <{name}>"
                ),
            }
        }
    }
    for (start, (end, value)) in edits.into_iter().rev() {
        wrapped.replace_range(start..end, &value);
    }
    Ok(wrapped["<reader>".len()..wrapped.len() - "</reader>".len()].to_owned())
}

fn safe_style(style: &str) -> bool {
    style
        .split(';')
        .map(str::trim)
        .filter(|decl| !decl.is_empty())
        .all(|decl| {
            decl.split_once(':').is_some_and(|(key, value)| {
                let value = value.trim();
                match key.trim() {
                    "text-align" => matches!(value, "left" | "right" | "center" | "start" | "end"),
                    "vertical-align" => matches!(value, "top" | "middle" | "bottom" | "baseline"),
                    "width" => value.strip_suffix('%').is_some_and(|number| {
                        !number.is_empty()
                            && number
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || byte == b'.')
                    }),
                    _ => false,
                }
            })
        })
}

pub(super) fn safe_href(root: &Path, base: &Path, href: &str) -> Result<String> {
    ensure!(
        !href.is_empty() && !href.chars().any(char::is_control),
        "READER-LINK: invalid link"
    );
    if href.starts_with('#') {
        return Ok(escape(href));
    }
    let (file, fragment) = href.split_once('#').unwrap_or((href, ""));
    if matches!(file, "index.html" | "faithful.html" | "code.html") {
        return Ok(escape(href));
    }
    if let Some(link) = https(href) {
        return Ok(link);
    }
    let path = local(root, base, file)?;
    ensure!(
        path.is_file()
            && (is_raster(&path)
                || path.extension().is_some_and(|ext| ["pdf", "txt", "md"]
                    .iter()
                    .any(|safe| ext.eq_ignore_ascii_case(safe)))),
        "READER-LINK: missing or unsupported local target {href}"
    );
    let mut url = url::Url::from_file_path(&path)
        .map_err(|()| anyhow::anyhow!("invalid local link {href}"))?;
    if !fragment.is_empty() {
        url.set_fragment(Some(fragment));
    }
    Ok(escape(url.as_str()))
}

pub(super) fn https(text: &str) -> Option<String> {
    let url = url::Url::parse(text).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| escape(url.as_str()))
}

pub(super) fn is_raster(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["png", "jpg", "jpeg", "gif", "webp"]
            .iter()
            .any(|kind| ext.eq_ignore_ascii_case(kind))
    })
}

pub(super) fn items(row: &Yaml) -> impl Iterator<Item = &Yaml> {
    sequence(&row["links"])
}
