//! Compatibility with the Markdown PLAN and per-slide JSON used by slides.py.
//! Reject sources without a faithful revision calculation rather than refreshing
//! their anchors using an unrelated file or card hash.
mod html;
pub(crate) mod sources;
use super::{read_anchors, save_anchors, workspace_paths};
use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Deserialize)]
struct Config {
    plan: String,
    html: Option<toml::Value>,
    #[serde(default)]
    sources: BTreeMap<String, Source>,
}

#[derive(Deserialize)]
struct Source {
    kind: String,
    path: String,
    route: Option<String>,
    #[serde(default)]
    evidence: BTreeMap<String, String>,
}

fn live(
    workspace: &Path,
    config: &Path,
    with_html: bool,
    preview: Option<(&mut String, bool)>,
) -> Result<Vec<(String, Value)>> {
    let cfg: Config = toml::from_str(&fs::read_to_string(config)?)?;
    let dir = config.parent().context("missing slide directory")?;
    let plan = workspace_paths::resolve(workspace, dir, Path::new(&cfg.plan))?;
    ensure!(plan.is_file(), "expected a PLAN file");
    let text = fs::read_to_string(plan)?;
    let entry = Regex::new(r"^\s*-\s+\*\*([0-9]+)\.")?;
    let heading = Regex::new(r"^#{1,6}\s")?;
    let field = Regex::new(r"^\s*-\s+\*\*(Slide ID|Evidence|Structural)\*\*:\s*(.*)$")?;
    let id_pattern = Regex::new(r"^`([a-z][a-z0-9]*(?:-[a-z0-9]+)*)`$")?;
    let evidence = Regex::new(r"^`[^`]+`(?:\s*,\s*`[^`]+`)*$")?;
    let symbols =
        Regex::new(r"(?i)\*\*(Symbols introduced|Symbols used|Assumed known)\*\*\s*:(.*)")?;
    let tick = Regex::new(r"`([^`]+)`")?;
    let mut assumed = BTreeSet::new();
    let mut defined = BTreeSet::new();
    let mut blocks = Vec::new();
    let mut active = false;
    for line in text.lines() {
        if let Some(c) = entry.captures(line) {
            ensure!(
                c[1].parse::<usize>()? == blocks.len() + 1,
                "PLAN numbering must start at 1 and be contiguous"
            );
            blocks.push(vec![&line[c.get(0).unwrap().end()..]]);
            active = true;
        } else if heading.is_match(line) {
            active = false;
        } else if active {
            blocks.last_mut().unwrap().push(line.trim_end());
        }
        if let Some(c) = symbols.captures(line) {
            if c[1].eq_ignore_ascii_case("Assumed known") {
                assumed.extend(tick.captures_iter(&c[2]).map(|m| m[1].to_owned()));
            }
        }
    }
    ensure!(!blocks.is_empty(), "empty PLAN");
    let mut seen = BTreeSet::new();
    let mut frames = Vec::new();
    let mut cache = sources::Cache::default();
    let mut resolved = BTreeMap::<String, Value>::new();
    for lines in blocks {
        let mut fields = BTreeMap::new();
        let mut used = Vec::new();
        let mut introduced = BTreeSet::new();
        for line in &lines[1..] {
            if let Some(c) = field.captures(line) {
                ensure!(
                    fields.insert(c[1].to_owned(), c[2].to_owned()).is_none(),
                    "duplicate PLAN field {}",
                    &c[1]
                );
            }
            if let Some(c) = symbols.captures(line) {
                if c[1].eq_ignore_ascii_case("Symbols introduced") {
                    introduced.extend(
                        c[2].split(';')
                            .filter_map(|part| tick.captures(part).map(|name| name[1].to_owned())),
                    );
                } else if c[1].eq_ignore_ascii_case("Symbols used") {
                    used.extend(tick.captures_iter(&c[2]).map(|m| m[1].to_owned()));
                }
            }
        }
        let id = id_pattern
            .captures(fields.get("Slide ID").context("missing Slide ID")?)
            .context("invalid Slide ID")?[1]
            .to_owned();
        ensure!(seen.insert(id.clone()), "duplicate Slide ID {id}");
        for symbol in introduced {
            ensure!(
                defined.insert(symbol.clone()) || assumed.contains(&symbol),
                "{id}: symbol introduced again: {symbol}"
            );
        }
        for symbol in used {
            ensure!(
                defined.contains(&symbol) || assumed.contains(&symbol),
                "{id}: undefined symbol {symbol}"
            );
        }
        let mut sources = BTreeMap::new();
        match (fields.get("Structural"), fields.get("Evidence")) {
            (Some(reason), None) if !reason.trim().is_empty() => {}
            (None, Some(refs)) if evidence.is_match(refs) => {
                for reference in tick.captures_iter(refs) {
                    let name = &reference[1];
                    let (alias, locator) =
                        name.split_once(':').context("expected alias:locator")?;
                    let source = cfg.sources.get(alias).context("unknown evidence alias")?;
                    ensure!(
                        !locator.trim().is_empty() && !sources.contains_key(name),
                        "missing or repeated evidence locator"
                    );
                    let value = if let Some(version) = resolved.get(name) {
                        version.clone()
                    } else {
                        let value =
                            sources::version(workspace, dir, &cfg, source, locator, &mut cache)
                                .with_context(|| format!("{id}: {name}"))?;
                        resolved.insert(name.to_owned(), value.clone());
                        value
                    };
                    sources.insert(name.to_owned(), value);
                }
            }
            _ => bail!("{id}: specify either Structural or backticked Evidence"),
        }
        let plan = format!("{:x}", Sha256::digest(lines.join("\n").trim().as_bytes()));
        frames.push((id, json!({"plan":plan,"sources":sources})));
    }
    if with_html {
        html::annotate(workspace, dir, &cfg, &mut frames, preview)?;
    }
    Ok(frames)
}

fn pdf_order(destinations: &str, ids: &[&str]) -> Result<()> {
    let entry = Regex::new(r#"^\s*([0-9]+)\s+\[.*\]\s+"([^"]+)"\s*$"#)?;
    let label = Regex::new(r"^slide-([a-z][a-z0-9]*(?:-[a-z0-9]+)*)<([0-9]+)>$")?;
    let mut pages = BTreeMap::new();
    for row in destinations.lines() {
        if let Some(c) = entry.captures(row) {
            let page = c[1].parse::<u32>()?;
            let labels = pages.entry(page).or_insert_with(Vec::new);
            if let Some(m) = label.captures(&c[2]) {
                labels.push((m[1].to_owned(), &m[2] == "1"));
            }
        }
    }
    let mut order = Vec::new();
    let mut starts = Vec::new();
    for (page, labels) in &pages {
        ensure!(
            labels.len() == 1,
            "expected one slide label on PDF page {page}"
        );
        let (name, start) = &labels[0];
        if order.last() != Some(&name.as_str()) {
            order.push(name.as_str());
        }
        if *start {
            starts.push(name.as_str());
            println!("PDF p.{page}: {name}");
        }
    }
    ensure!(
        order == ids && starts == ids,
        "PDF frame order differs from PLAN"
    );
    Ok(())
}

pub(super) fn run(workspace: &Path, config: &Path, command: &str, args: &[String]) -> Result<bool> {
    let with_html = command == "preview" || args.iter().any(|a| a == "--html");
    let with_comments = command == "preview" && args.iter().any(|a| a == "--with-comments");
    let filtered = args
        .iter()
        .filter(|a| *a != "--html" && (!with_comments || *a != "--with-comments"))
        .cloned()
        .collect::<Vec<_>>();
    let args = filtered.as_slice();
    let mut content = String::new();
    let frames = live(
        workspace,
        config,
        with_html,
        (command == "preview").then_some((&mut content, with_comments)),
    )?;
    let ids = frames.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
    let path = config.with_file_name("slide-anchors.json");
    let original = read_anchors(&path)?;
    let mut saved: BTreeMap<String, Value> = original
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()?
        .unwrap_or_default();
    ensure!(
        saved
            .values()
            .all(|value| value["plan"].is_string() && value["sources"].is_object()),
        "invalid PLAN anchors"
    );
    match command {
        "check" | "preview" => {
            if command == "preview" {
                ensure!(
                    matches!(args,[flag, file] if flag == "--out" && file.ends_with(".html")),
                    "preview requires --out FILE.html [--with-comments]"
                );
            } else if let [flag, file] = args {
                ensure!(flag == "--pdf", "expected --pdf FILE");
                let pdf = workspace_paths::resolve(workspace, workspace, Path::new(file))?;
                ensure!(pdf.is_file(), "expected a PDF");
                let out = std::process::Command::new("pdfinfo")
                    .arg("-dests")
                    .arg(pdf)
                    .output()?;
                ensure!(out.status.success(), "could not read PDF destinations");
                pdf_order(std::str::from_utf8(&out.stdout)?, &ids)?;
            } else {
                ensure!(args.is_empty(), "expected check [--pdf FILE]");
            }
            let mut ok = true;
            for (id, frame) in &frames {
                if let Some(record) = saved.remove(id) {
                    for key in ["plan", "sources"]
                        .into_iter()
                        .chain(with_html.then_some("html"))
                    {
                        if record[key] != frame[key] {
                            println!("STALE {id}: {key} changed");
                            ok = false;
                        }
                    }
                } else {
                    println!("UNANCHORED {id}");
                    ok = false;
                }
            }
            for id in saved.keys() {
                println!("REMOVED {id}");
                ok = false;
            }
            if ok {
                if command == "preview" {
                    super::write_export(workspace, &args[1], content.as_bytes())?;
                } else {
                    println!("Slide plan and evidence anchors are current.");
                }
            }
            Ok(ok)
        }
        "anchor" => {
            let all = args == ["--all"];
            ensure!(
                all || (!args.is_empty() && args.iter().all(|id| ids.contains(&id.as_str()))),
                "expected --all or known Slide IDs"
            );
            if all {
                ensure!(
                    saved
                        .iter()
                        .all(|(id, v)| ids.contains(&id.as_str())
                            || v.as_object().unwrap().len() == 2),
                    "removed frames contain review data; reconcile them before --all"
                );
                saved.retain(|id, _| ids.contains(&id.as_str()));
            }
            for (id, frame) in &frames {
                if all || args.contains(id) {
                    let dst = saved.entry(id.clone()).or_insert_with(|| json!({}));
                    dst["plan"] = frame["plan"].clone();
                    dst["sources"] = frame["sources"].clone();
                    if with_html {
                        dst["html"] = frame["html"].clone();
                    }
                }
            }
            ensure!(
                frames == live(workspace, config, with_html, None)?,
                "PLAN or evidence changed during review"
            );
            save_anchors(&path, &serde_json::to_vec_pretty(&saved)?, &original)?;
            Ok(true)
        }
        _ => bail!("expected PLAN check, preview or anchor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_frame_hashes_partial_updates_and_review_data() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let config = dir.join("slide-harness.toml");
        fs::write(
            &config,
            "plan='PLAN.md'\n[sources.data]\nkind='file'\npath='data.txt'\n",
        )?;
        let plan="- **1. Opening**\n  - **Slide ID**: `start`\n  - **Structural**: Agenda\n- **2. Test**\n  - **Slide ID**: `test`\n  - **Evidence**: `data:item`\n";
        fs::write(dir.join("PLAN.md"), plan)?;
        fs::write(dir.join("data.txt"), "abc")?;
        let anchors = dir.join("slide-anchors.json");
        let check = || run(&dir, &config, "check", &[]);
        let anchor = |id: &str| run(&dir, &config, "anchor", &[id.to_owned()]);
        assert!(!check()?);
        assert!(anchor("--all")? && check()?);
        let mut stored: Value = serde_json::from_slice(&fs::read(&anchors)?)?;
        assert_eq!(
            stored["start"]["plan"],
            "d7b98f7fb78f28cb2965732b6098f1fbac1502dcf145132f561795559313dce0"
        );
        assert_eq!(
            stored["test"]["sources"]["data:item"],
            json!([
                "file",
                "data.txt",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            ])
        );
        stored["test"]["review"] = json!("retain");
        fs::write(&anchors, serde_json::to_vec(&stored)?)?;
        fs::write(dir.join("data.txt"), "changed")?;
        assert!(anchor("start")? && !check()? && anchor("test")? && check()?);
        let after = fs::read(&anchors)?;
        assert_eq!(
            serde_json::from_slice::<Value>(&after)?["test"]["review"],
            "retain"
        );
        fs::write(dir.join("PLAN.md"), plan.replace("2. Test", "3. Test"))?;
        assert!(anchor("--all").is_err());
        assert_eq!(fs::read(anchors)?, after);
        Ok(())
    }

    #[test]
    fn labeled_pdf_order_includes_overlay_pages() {
        let labels = "1 [ XYZ ] \"slide-a<1>\"\n2 [ XYZ ] \"slide-a<2>\"\n3 [ XYZ ] \"slide-b<1>\"";
        assert!(pdf_order(labels, &["a", "b"]).is_ok());
        assert!(pdf_order(labels, &["b", "a"]).is_err());
        assert!(pdf_order(&labels.replace("slide-a<2>", "missing"), &["a", "b"]).is_err());
    }
}

#[cfg(test)]
mod evidence_tests {
    use super::*;
    #[test]
    fn cross_harness_html_tracks_earlier_targets_and_preserves_reviews() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let put = |name: &str, text: &str| -> Result<()> {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, text)?;
            Ok(())
        };
        let config = root.join("slide-harness.toml");
        put(
            "slide-harness.toml",
            r#"
plan = "PLAN.md"
[sources.math]
kind = "writing"
path = "Manuscript"
[sources.alg]
kind = "method"
path = "Algorithm"
[sources.lit]
kind = "literature"
path = "Corpus"
[sources.diagram]
kind = "file"
path = "diagram.svg"
[html]
slides = "html"
stylesheet = "style.css"
style_card = "style.md"
assets = ["diagram"]
"#,
        )?;
        for source in ["Manuscript", "Algorithm", "Corpus"] {
            put(
                &format!("{source}/harness.toml"),
                "[project]\nname='Demo'\n",
            )?;
        }
        put(
            "Manuscript/cards/definitions/a.md",
            "---\nid: a\nkind: definition\n---\n## Statement\nNumber.\n",
        )?;
        put(
            "Algorithm/src/origin.md",
            "---\nid: origin\nkind: source\ncode_root: impl\n---\n",
        )?;
        put("Algorithm/impl/toy.rs", "fn main() {}\n")?;
        put("Algorithm/pool/test/b.md","---\nid: b\nkind: step\ncode: {src: origin, file: toy.rs, lines: [1, 1]}\n---\n## 説明\nSynthetic step.\n")?;
        put(
            "Corpus/pool/claims/demo.md",
            "---\nid: demo\nkind: claim\n---\n## Finding\nFinding here.\n",
        )?;
        put("PLAN.md","- **1. Goal**\n  - **Slide ID**: `intro`\n  - **Evidence**: `math:a`, `lit:demo`\n- **2. Step**\n  - **Slide ID**: `impl`\n  - **Evidence**: `alg:b`\n")?;
        put("style.css", "body{}")?;
        put("style.md", "Light")?;
        put("diagram.svg", "<svg/>")?;
        put(
            "html/intro.html",
            r#"<div data-target="proof"><img src="/html/asset/diagram"><p>Proof.</p></div>"#,
        )?;
        put(
            "html/impl.html",
            r#"<em data-from="intro#proof">Example</em>"#,
        )?;
        put("reviews/html-comments/impl.json", "private comment")?;
        let check = || run(&root, &config, "check", &["--html".into()]);
        let anchor = |id: &str| run(&root, &config, "anchor", &[id.into(), "--html".into()]);
        let path = root.join("slide-anchors.json");
        assert!(anchor("--all")? && check()?);
        let data: Value = serde_json::from_slice(&fs::read(&path)?)?;
        // Cross-checked with slides.py check --html on these exact synthetic inputs.
        assert_eq!(data["impl"]["sources"]["alg:b"][3], "ba74046d");
        assert!(data["impl"]["html"]["earlier_targets"]["intro#proof"].is_string());
        put("diagram.svg", "<svg id='new'/>")?;
        assert!(run(&root, &config, "check", &[])?);
        assert!(!check()? && anchor("intro")? && !check()? && anchor("impl")? && check()?);
        put("style.css", "body{color:green}")?;
        assert!(!check()?);
        put("style.css", "body{}")?;
        for (name, text) in [
            ("Algorithm/impl/toy.rs", "updated"),
            (
                "Corpus/pool/claims/demo.md",
                "---\nid: demo\nkind: claim\n---\n## Finding\nChanged.\n",
            ),
            (
                "Manuscript/cards/definitions/a.md",
                "---\nid: a\nkind: definition\n---\nEdited.\n",
            ),
        ] {
            let before = fs::read_to_string(root.join(name))?;
            put(name, text)?;
            assert!(!check()?);
            put(name, &before)?;
        }
        let before = fs::read(&path)?;
        put("html/intro.html", "<i data-from='impl#unavailable'></i>")?;
        assert!(anchor("--all").is_err());
        assert_eq!(fs::read(path)?, before);
        assert_eq!(
            fs::read_to_string(root.join("reviews/html-comments/impl.json"))?,
            "private comment"
        );
        Ok(())
    }
}
