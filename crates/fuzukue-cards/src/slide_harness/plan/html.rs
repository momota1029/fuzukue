//! Static HTML versioning and offline preview. No JavaScript or external resources.
mod comments;
mod preview;
use super::*;
use sources::digest;

#[derive(Deserialize)]
struct Options {
    slides: String,
    style_card: Option<String>,
    stylesheet: Option<String>,
    #[serde(default)]
    assets: Vec<String>,
}

pub(super) fn annotate(
    workspace: &Path,
    dir: &Path,
    cfg: &Config,
    frames: &mut [(String, Value)],
    preview: Option<(&mut String, bool)>,
) -> Result<()> {
    let (mut preview, mut notes) = match preview {
        Some((out, true)) => (Some(out), comments::load(workspace, dir)?),
        Some((out, false)) => (Some(out), BTreeMap::new()),
        None => (None, BTreeMap::new()),
    };
    let opt: Options = cfg.html.clone().context("missing [html]")?.try_into()?;
    let path = |name: &str| workspace_paths::resolve(workspace, dir, Path::new(name));
    let mut styles = BTreeMap::new();
    for (key, file) in [
        ("style_card", opt.style_card),
        ("stylesheet", opt.stylesheet),
    ] {
        if let Some(name) = file {
            styles.insert(key, digest(&path(&name)?)?);
        }
    }
    let mut assets = BTreeMap::new();
    for alias in opt.assets {
        let item = cfg
            .sources
            .get(&alias)
            .filter(|s| s.kind == "file")
            .context("HTML assets must be file sources")?;
        let image = path(&item.path)?;
        ensure!(
            image
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg"
                )),
            "invalid image extension"
        );
        assets.insert(alias, digest(&image)?);
    }
    let mut files = BTreeMap::new();
    for file in fs::read_dir(path(&opt.slides)?)? {
        let file = file?;
        let p = file.path();
        if p.extension().is_none_or(|ext| ext != "html") {
            continue;
        }
        ensure!(
            file.file_type()?.is_file(),
            "expected an HTML fragment file"
        );
        let id = p
            .file_stem()
            .and_then(|name| name.to_str())
            .context("invalid HTML filename")?;
        ensure!(
            frames.iter().any(|(key, _)| key == id),
            "HTML frame outside PLAN: {id}"
        );
        files.insert(id.to_owned(), p);
    }
    ensure!(!files.is_empty(), "missing HTML frames");
    let image = Regex::new(r#"src="/html/asset/([a-z][a-z0-9-]*)""#)?;
    let mut earlier = BTreeMap::<String, String>::new();
    if let Some(out) = preview.as_deref_mut() {
        out.push_str(preview::HEADER);
    }
    for (number, (id, frame)) in frames.iter_mut().enumerate() {
        let Some(file) = files.get(id) else {
            frame["html"] = Value::Null;
            continue;
        };
        let raw = fs::read_to_string(file)?
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let mut body = String::new();
        let mut offset = 0;
        for hit in image.captures_iter(&raw) {
            let m = hit.get(0).unwrap();
            let hash = assets.get(&hit[1]).context("undeclared HTML image")?;
            body.push_str(&raw[offset..m.end() - 1]);
            body.push_str(&format!("?v={}\"", &hash[..16]));
            offset = m.end();
        }
        body.push_str(&raw[offset..]);
        let mut render = preview
            .as_deref_mut()
            .map(|out| preview::Slide::start(out, id, number + 1, workspace, dir, cfg, &assets));
        let (targets, links) = targets(&body, render.as_mut())?;
        let fingerprint = format!("{:x}", Sha256::digest(&body));
        if let Some(slide) = render {
            if let Some(records) = notes.remove(id) {
                comments::append(slide.out, &records, &fingerprint[..16], &targets)?;
            }
            slide.finish(frame, &links)?;
        }
        let mut version = json!({"frame":&fingerprint[..16],"style":styles});
        for link in links {
            let value = earlier
                .get(&link)
                .with_context(|| format!("{id}: missing earlier target {link}"))?;
            version["earlier_targets"][&link] = Value::String(value.clone());
        }
        for (key, hash) in targets {
            earlier.insert(format!("{id}#{key}"), hash);
        }
        frame["html"] = version;
    }
    if let Some(out) = preview {
        if !notes.is_empty() {
            eprintln!(
                "{} commented slide(s) missing from reviewed HTML",
                notes.len()
            );
        }
        out.push_str("</main></body></html>\n");
    }
    Ok(())
}

// Restrict target extraction to balanced static fragments. Hash the exact extent
// of each element, including nested children and both tags. Never hash just text.
fn targets(
    body: &str,
    mut render: Option<&mut preview::Slide<'_>>,
) -> Result<(BTreeMap<String, String>, BTreeSet<String>)> {
    use std::sync::LazyLock;
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)<!--.*?-->|<(/?)([a-zA-Z][a-zA-Z0-9:-]*)(?:[^'"<>]|"[^"]*"|'[^']*')*>"#)
            .unwrap()
    });
    static ATTR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\s+([a-z_:][-a-z0-9_:.]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?"#)
            .unwrap()
    });
    static VALID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$").unwrap());
    let mut stack = Vec::<(String, Option<String>, usize, bool)>::new();
    let mut targets = BTreeMap::new();
    let mut links = BTreeSet::new();
    let mut last = 0;
    for tag in TOKEN.captures_iter(body) {
        let range = tag.get(0).unwrap();
        let text = &body[last..range.start()];
        let math = stack.last().filter(|item| item.3);
        // Legacy math fragments can use literal comparisons such as x<0.
        ensure!(
            math.is_some() || !text.contains('<'),
            "unsupported HTML syntax"
        );
        if let Some(slide) = render.as_deref_mut() {
            if let Some((name, ..)) = math {
                slide.formula(text, name == "div")?;
            } else {
                slide.out.push_str(text);
            }
        }
        last = range.end();
        if range.as_str().starts_with("<!--") {
            continue;
        }
        let name = tag[2].to_ascii_lowercase();
        ensure!(
            !matches!(name.as_str(), "script" | "style" | "textarea" | "title"),
            "unsupported raw HTML element {name}"
        );
        if !tag[1].is_empty() {
            let (open, id, start, _) = stack.pop().context("unmatched HTML closing tag")?;
            ensure!(open == name, "unbalanced HTML fragment");
            if let Some(slide) = render.as_deref_mut() {
                slide.tag(&name, &tag[0], true, &ATTR)?;
            }
            if let Some(id) = id {
                targets.insert(id, format!("{:x}", Sha256::digest(&body[start..last])));
            }
            continue;
        }
        let mut id = None;
        let mut formula = false;
        for field in ATTR.captures_iter(&tag[0]) {
            let value = (2..=4)
                .find_map(|n| field.get(n))
                .map_or("", |m| m.as_str());
            match field[1].to_ascii_lowercase().as_str() {
                "data-math" => formula = matches!(name.as_str(), "div" | "span"),
                "data-target" => {
                    ensure!(
                        VALID.is_match(value)
                            && id.is_none()
                            && targets.insert(value.to_owned(), String::new()).is_none(),
                        "invalid or duplicate data-target"
                    );
                    id = Some(value.to_owned());
                }
                "data-from" => {
                    ensure!(
                        value
                            .split_once('#')
                            .is_some_and(|(s, t)| VALID.is_match(s) && VALID.is_match(t)),
                        "invalid data-from"
                    );
                    links.insert(value.to_owned());
                }
                _ => {}
            }
        }
        if let Some(slide) = render.as_deref_mut() {
            if let Some(key) = id.as_deref() {
                slide.target(key)?;
            }
            slide.tag(&name, &tag[0], false, &ATTR)?;
        }
        if tag[0].ends_with("/>")
            || matches!(
                name.as_str(),
                "area"
                    | "base"
                    | "br"
                    | "col"
                    | "embed"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "source"
                    | "track"
                    | "wbr"
            )
        {
            if let Some(id) = id {
                targets.insert(id, format!("{:x}", Sha256::digest(&tag[0])));
            }
        } else {
            stack.push((name, id, range.start(), formula));
        }
    }
    ensure!(
        stack.is_empty() && !body[last..].contains('<'),
        "unclosed or unsupported HTML fragment"
    );
    if let Some(slide) = render {
        slide.out.push_str(&body[last..]);
    }
    Ok((targets, links))
}
