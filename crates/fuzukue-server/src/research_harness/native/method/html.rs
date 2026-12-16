use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_reading::{external::external_command_for, html::escape};
use regex::{Captures, Regex};

use super::check::{code_lines, diagnostics, message, record_state, status_label, Level};
use super::reader::figures::{Figure, Figures};
use super::{read, resolve, sequence, Args, Card, Json, Root, Yaml, LOCALE};
use super::run::capture;

pub(super) const CSS: &str = include_str!("../../../../../../skills/method-harness/assets/native-preview.css");
const SCRIPTS: &str = include_str!("../../../../../../skills/method-harness/assets/native-preview-scripts.html");
const COMMENT_LAYER: &str = include_str!("../../../../../../skills/writing-harness/assets/comment-layer.js");
const SEPARATOR: &str = "\u{3001}";

type Related<'a> = std::collections::HashMap<&'a str, Vec<(&'a str, &'a str)>>;

pub(super) struct Preview<'a> {
    root: &'a Root,
    route: &'a str,
    in_route: HashSet<&'a str>,
    reverse: Related<'a>,
    math: BTreeMap<String, String>,
    tool_missing: bool,
    route_figures: Option<&'a Figures<'a>>,
}

pub(super) fn command(root: &Root, args: &Args<'_>) -> Result<()> {
    let route = args.get("--route").expect("required option");
    let options = root.routes.get(route).with_context(|| message("html_no_route", &[route]))?;
    let cache = root.path.join(".cache/math.json");
    let math = if cache.is_file() { serde_json::from_str(&read(&cache)?)? } else { BTreeMap::new() };
    let mut preview = Preview {
        root, route, in_route: root.route_ids(route).into_iter().collect(),
        reverse: root.reverse(), math, tool_missing: false, route_figures: None,
    };
    let output = args.get("--out").filter(|out| !out.is_empty()).map_or_else(|| {
        let name = args.get("--name").filter(|name| !name.is_empty()).unwrap_or(route);
        root.path.join("out").join(format!("{name}.html"))
    }, PathBuf::from);
    let html = preview.build(options)?;
    create_parent(&output)?;
    fs::write(&output, &html)?;
    create_parent(&cache)?;
    fs::write(&cache, serde_json::to_vec(&preview.math)?)?;
    let kb = format!("{:.0}", html.len() as f64 / 1000.0);
    println!("{}", message("html_result", &[&output.to_string_lossy(), &kb]));
    Ok(())
}

fn create_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

impl<'a> Preview<'a> {
    pub(super) fn offline(root: &'a Root, route: &'a str, ids: &[&'a str]) -> Self {
        Preview {
            root, route, in_route: ids.iter().copied().collect(),
            reverse: root.reverse(), math: BTreeMap::new(), tool_missing: true, route_figures: None,
        }
    }

    pub(super) fn route_reader(root: &'a Root, route: &'a str, ids: &[&'a str], figures: &'a Figures<'a>) -> Self {
        Self { route_figures: Some(figures), ..Self::offline(root, route, ids) }
    }

    pub(super) fn route_figure(&self, id: &str) -> Option<&Figure> {
        self.route_figures?.get(id)
    }

    pub(super) fn evidence_page(&mut self, title: &str, ids: &[&str]) -> Result<String> {
        let title = escape(title);
        let (meta, back) = if self.route_figures.is_some() {
            (super::reader::ROUTE_CSP, "ルート読本に戻る")
        } else {
            ("", "通読に戻る")
        };
        let mut page = format!("<!doctype html><html lang=\"ja\"><meta charset=\"utf-8\">{meta}<title>{title}</title><style>{CSS}</style><body data-mode=\"read\"><main><h1>{title}</h1><p><a href=\"index.html\">{back}</a></p>");
        for &id in ids {
            if let Some(card) = self.root.card(id) {
                self.card(&mut page, id, card, false)?;
            }
        }
        page.push_str("</main>");
        page.push_str(&SCRIPTS.trim_end_matches('\n').replace("%COMMENT_LAYER%", COMMENT_LAYER));
        page.push_str("</body></html>");
        Ok(page)
    }

    pub(super) fn used_tex_fallback(&self) -> bool {
        !self.math.is_empty()
    }

    fn build(&mut self, route: &Yaml) -> Result<String> {
        let title = escape(route["title"].as_str().unwrap_or(self.route));
        let route_name = escape(self.route);
        let route_show = route["show"].as_str().unwrap_or("full");
        let sections = sequence(&route["sections"]).collect::<Vec<_>>();
        let visible = |item: &Yaml| item["show"].as_str().filter(|show| !show.is_empty()).unwrap_or(route_show) == "gist";
        let deeper = sections.iter().any(|section| sequence(&section["items"]).any(visible));
        let free = if route["order"].as_str() == Some("free") { message("html_free", &[]) } else { String::new() };
        let overview = message("html_overview", &[]);
        let read = message("html_read", &[]);
        let deep = if deeper { format!("<button data-m=\"dig\">{}</button>", message("html_deep", &[])) } else { String::new() };
        let mut page = format!(concat!(
            "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
            "<title>{title}</title><style>{css}</style></head><body data-mode=\"read\">",
            "<header class=\"top\"><b>{title}</b><span class=\"chip\">route: {route_name}{free}</span>",
            "<button data-m=\"overview\">{overview}</button><button data-m=\"read\">{read}</button>{deep}</header><main><nav class=\"toc\">"
        ), title = title, css = CSS, route_name = route_name, free = free, overview = overview, read = read, deep = deep);
        for (index, section) in sections.iter().enumerate() {
            let title = escape(section["title"].as_str().unwrap_or(""));
            write!(page, "<a href=\"#s{index}\">{title}</a>")?;
        }
        let issues = diagnostics(self.root, Some(self.route))?;
        let counts = [Level::Err, Level::Warn, Level::Info].map(|level| {
            issues.iter().filter(|issue| issue.level == level).count().to_string()
        });
        let help = message("html_help", &counts.each_ref().map(String::as_str));
        let read_help = message(if deeper { "html_help_deep" } else { "html_help_read" }, &[]);
        let comments = message("html_help_comment", &[]);
        write!(page, "</nav><p class=\"meta\">{help}{read_help}{comments}</p>")?;
        for (index, section) in sections.into_iter().enumerate() {
            let title = self.inline(section["title"].as_str().unwrap_or(""), false);
            write!(page, "<h2 class=\"sec\" id=\"s{index}\">{title}</h2>")?;
            for item in sequence(&section["items"]) {
                if let Some(id) = item.as_str().or_else(|| item["card"].as_str()) {
                    if let Some(card) = self.root.card(id) {
                        self.card(&mut page, id, card, visible(item))?;
                    }
                }
            }
        }
        page.push_str("</main>");
        page.push_str(&SCRIPTS.trim_end_matches('\n').replace("%COMMENT_LAYER%", COMMENT_LAYER));
        page.push_str("</body></html>");
        Ok(page)
    }

    fn card(&mut self, page: &mut String, id: &str, card: &Card, gist_only: bool) -> Result<()> {
        let kind = card.kind();
        let title = card.text("title", id);
        let label = escape(&format!("[{}/{id}] {title}", self.route));
        let class = if gist_only { "gist-only" } else { "" };
        let kind_html = escape(kind);
        let title = self.inline(&title, false);
        write!(page, "<article class=\"card k-{kind_html} {class}\" id=\"c-{id}\" data-card-id=\"{id}\" data-comment-label=\"{label}\"><div class=\"hd\"><h3>{title}</h3><span class=\"chip\">{kind_html}</span>")?;
        if kind != "run" {
            let status = card.text("status", "stated");
            let recorded = if self.route_figures.is_some() { "カード記載 " } else { "" };
            write!(page, "<span class=\"chip st-{}\">{recorded}{}</span>", escape(&status), escape(status_label(&status)))?;
        }
        if let Some(origin @ ("ai-written" | "ai-standin")) = card.get("origin").as_str() {
            write!(page, "<span class=\"chip ai\">{}</span>", escape(&LOCALE.origins[origin]))?;
        }
        let mut stale = false;
        let mut legacy_figure = false;
        for (id, stamp) in card.get("anchors").as_mapping().into_iter().flatten() {
            if let Some((id, target)) = id.as_str().and_then(|id| self.root.card(id).map(|card| (id, card))) {
                match self.root.anchor_status(id, target, self.route_figures, stamp.as_str())? {
                    super::AnchorStatus::Current => {}
                    super::AnchorStatus::Changed => stale = true,
                    super::AnchorStatus::LegacyFigure => legacy_figure = true,
                }
            }
        }
        if kind == "step" {
            if let Some(fingerprint) = card.get("code")["fp"].as_str().filter(|fp| !fp.is_empty()) {
                stale |= self.root.code_hash(card)?.as_deref() != Some(fingerprint);
            }
        }
        if legacy_figure {
            write!(page, "<span class=\"chip stale\">{}</span>", message("html_legacy_figure", &[]))?;
        }
        if stale {
            write!(page, "<span class=\"chip stale\">{}</span>", message("html_stale", &[]))?;
        }
        write!(page, "<span class=\"cid\">{id}</span></div>")?;
        if self.route_figures.is_some() {
            let path = card.path.strip_prefix(&self.root.path)?;
            write!(page, "<p class=\"meta\">カード <code>{}</code></p>", escape(&super::super::portable_path(path)))?;
        }
        if super::check::is_present(card.get("gist")) {
            write!(page, "<div class=\"gist\">{}</div>", self.inline(&card.text("gist", ""), true))?;
        }
        page.push_str("<div class=\"full\">");
        match kind {
            "figure" => self.figure(page, id, card)?,
            "step" => self.code(page, id, card)?,
            _ => {}
        }
        let line_notes = message("line_notes", &[]);
        for (heading, text) in &card.sections {
            if kind != "step" || heading != &line_notes {
                write!(page, "<div class=\"sub\">{}</div>{}", escape(heading), self.blocks(text))?;
            }
        }
        if kind == "run" {
            self.run_details(page, id, card)?;
        }
        page.push_str("</div>");
        let related = self.related(id, card)?;
        if !related.is_empty() {
            write!(page, "<div class=\"meta full\">{}</div>", related.join("<br>"))?;
        }
        page.push_str("</article>");
        Ok(())
    }

    fn figure(&self, page: &mut String, id: &str, card: &Card) -> Result<()> {
        if let Some(image) = card.get("image").as_str().filter(|path| !path.is_empty()) {
            let data = if self.route_figures.is_some() {
                self.route_figure(id).filter(|figure| figure.inline_png).map(|figure| STANDARD.encode(&figure.bytes))
            } else {
                let asset = self.root.path.join(image);
                if asset.is_file() && asset.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
                    Some(STANDARD.encode(fs::read(asset)?))
                } else {
                    None
                }
            };
            if let Some(data) = data {
                let alt = card.get("alt").as_str().filter(|text| !text.is_empty()).map_or_else(|| card.text("title", ""), str::to_owned);
                write!(page, "<figure class=\"source-figure\"><img src=\"data:image/png;base64,{data}\" alt=\"{}\"></figure>", escape(&alt))?;
            } else {
                write!(page, "<p class=\"meta\">{}</p>", message("html_image_missing", &[]))?;
            }
        }
        Ok(())
    }

    fn code(&mut self, page: &mut String, id: &str, card: &Card) -> Result<()> {
        static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*-?\s*(\d+)(?:-(\d+))?:\s*(.*)$").unwrap());
        let code = match code_lines(self.root, card)? {
            Ok(code) => code,
            Err(error) => {
                write!(page, "<p class=\"meta\">{}</p>", message("html_code_missing", &[&escape(&error)]))?;
                return Ok(());
            }
        };
        let name = message("line_notes", &[]);
        let notes = card.sections.iter().find(|(heading, _)| heading == &name)
            .map(|(_, text)| text.as_str()).unwrap_or("");
        let mut by_line = BTreeMap::<i64, Vec<(Option<&str>, &str)>>::new();
        for line in notes.lines() {
            if let Some(note) = LINE.captures(line) {
                if let Ok(number) = note[1].parse() {
                    by_line.entry(number).or_default().push((note.get(2).map(|note| note.as_str()), note.get(3).unwrap().as_str()));
                }
            }
        }
        let url = file_url(&code.path)?;
        write!(page, "<p class=\"meta\"><a href=\"{url}\">{}</a></p><div class=\"code\">", message("html_code_link", &[]))?;
        let mut in_pre = false;
        for (number, line) in (code.first..=code.last).zip(&code.lines) {
            if let Some(notes) = by_line.get(&number) {
                if in_pre {
                    page.push_str("</pre>");
                    in_pre = false;
                }
                for (end, text) in notes {
                    let lines = end.map_or_else(|| number.to_string(), |end| format!("{number}\u{2013}{end}"));
                    write!(page, "<div class=\"note\"><span class=\"n\">{}</span>{}</div>",
                        message("html_line_notes", &[&lines]), self.inline(text, true))?;
                }
            }
            if in_pre {
                page.push('\n');
            } else {
                page.push_str("<pre class=\"cb\">");
                in_pre = true;
            }
            write!(page, "<span class=\"code-line\" id=\"c-{id}-L{number}\"><span class=\"ln\">{number}</span> {}</span>", escape(line))?;
        }
        if in_pre {
            page.push_str("</pre>");
        }
        let filename = escape(card.get("code")["file"].as_str().unwrap_or(""));
        let lang = escape(&card.text("lang", ""));
        write!(page, "</div><div class=\"meta\">{filename} {}\u{2013}{} \u{b7} {lang}", code.first, code.last)?;
        if let Some(variant) = card.get("variant_of").as_str().filter(|variant| self.in_route.contains(variant)) {
            write!(page, " \u{b7} <a href=\"#c-{variant}\">{}</a>", message("html_variant", &[&escape(variant)]))?;
        }
        page.push_str("</div>");
        Ok(())
    }

    fn run_details(&self, page: &mut String, id: &str, card: &Card) -> Result<()> {
        if let Some(code_root) = self.root.code_root(card.get("src").as_str()) {
            for filename in card.refs("files") {
                let path = code_root.join(filename);
                if self.route_figures.is_some() {
                    write!(page, "<p class=\"meta\">{}</p>", message("html_run_file", &[&escape(filename)]))?;
                } else if path.is_file() {
                    write!(page, "<p class=\"meta\"><a href=\"{}\">{}</a></p>", file_url(&path)?,
                        message("html_run_file", &[&escape(filename)]))?;
                }
            }
        }
        let path = self.root.path.join("runs").join(format!("{id}.json"));
        if !path.is_file() {
            write!(page, "<div class=\"meta\">{}</div>", message("html_run_missing", &[]))?;
            return Ok(());
        }
        let record: Json = serde_json::from_str(&read(&path)?)?;
        let state = match record_state(self.root, id)? {
            Some("ok") if self.route_figures.is_some() => "保存記録は現行".to_owned(),
            Some("ok") => message("html_run_valid", &[]),
            Some("stale") => message("html_run_stale", &[]),
            Some("failed") => message("html_run_failed", &[]),
            _ => String::new(),
        };
        let title = message("html_run_meta", &[
            &escape(record["date"].as_str().unwrap_or("")), &escape(&record["exit"].to_string()), &state,
        ]);
        let stdout = record["stdout"].as_str().unwrap_or("").chars().take(800).collect::<String>();
        write!(page, "<div class=\"meta\">{title}</div><pre class=\"cb\">{}</pre>", escape(&stdout))?;
        Ok(())
    }

    fn related(&mut self, id: &str, card: &Card) -> Result<Vec<String>> {
        let mut meta = Vec::new();
        for field in ["requires", "realizes", "shows", "evidence", "produced_by", "references"] {
            let mut links = Vec::new();
            for target in card.refs(field) {
                if let Some(card) = self.root.card(target) {
                    let title = self.inline(&card.text("title", target), false);
                    if self.in_route.contains(target) {
                        links.push(format!("<a href=\"#c-{target}\">{title}</a>"));
                    } else {
                        links.push(format!("<span class=\"ref out\" title=\"{}\">{title}</span>", message("html_off_route", &[])));
                    }
                }
            }
            if !links.is_empty() {
                meta.push(format!("{}: {}", message(&format!("html_{field}"), &[]), links.join(SEPARATOR)));
            }
        }
        let mut used = HashSet::new();
        let users = self.reverse.get(id).into_iter().flatten().filter_map(|(target, field)| {
            (matches!(*field, "requires" | "realizes" | "shows" | "references") && self.in_route.contains(target)
                && used.insert(*target)).then_some(*target)
        }).collect::<Vec<_>>();
        if !users.is_empty() {
            let users = users.into_iter().map(|target| {
                let title = self.inline(&self.root.card(target).unwrap().text("title", target), false);
                format!("<a href=\"#c-{target}\">{title}</a>")
            }).collect::<Vec<_>>();
            meta.push(format!("{}: {}", message("html_used", &[]), users.join(SEPARATOR)));
        }
        let mut citations = Vec::new();
        for source in sequence(card.get("sources")) {
            let Some((id, card)) = source["src"].as_str().and_then(|id| self.root.card(id).map(|card| (id, card))) else { continue };
            let title = card.text("title", id);
            let loc = source["loc"].as_str().unwrap_or("");
            let mut citation = escape(&format!("{title} {loc}"));
            if let Some((file, page)) = card.get("file").as_str().zip(source["pdf_page"].as_u64().filter(|page| *page > 0)) {
                let pdf = self.root.path.join(file);
                if pdf.is_file() && pdf.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) {
                    citation = format!("<a href=\"{}#page={page}\">{citation}</a>", file_url(&pdf)?);
                }
            }
            citations.push(citation);
        }
        if !citations.is_empty() {
            meta.push(format!("{}: {}", message("html_sources", &[]), citations.join(SEPARATOR)));
        }
        Ok(meta)
    }

    pub(super) fn blocks(&mut self, text: &str) -> String {
        static BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n").unwrap());
        static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-*] ").unwrap());
        let mut html = String::new();
        for paragraph in BLANK.split(text.trim()) {
            let lines = paragraph.split('\n').collect::<Vec<_>>();
            if lines.iter().all(|line| ITEM.is_match(line)) {
                html.push_str("<ul>");
                for line in lines {
                    let item = ITEM.replace(line, "");
                    html.push_str(&format!("<li>{}</li>", self.inline(&item, true)));
                }
                html.push_str("</ul>");
            } else {
                html.push_str(&format!("<p>{}</p>", self.inline(&lines.join(" "), true)));
            }
        }
        html
    }

    fn inline(&mut self, text: &str, links: bool) -> String {
        static MATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\$\$.+?\$\$|\$[^$\n]+?\$").unwrap());
        let mut html = String::new();
        let mut previous = 0;
        for math in MATH.find_iter(text) {
            html.push_str(&self.inline_text(&text[previous..math.start()], links));
            html.push_str(&self.math(math.as_str()));
            previous = math.end();
        }
        html.push_str(&self.inline_text(&text[previous..], links));
        html
    }

    fn inline_text(&mut self, text: &str, links: bool) -> String {
        static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x60([^\x60]+)\x60").unwrap());
        static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*(.+?)\*\*").unwrap());
        static REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([a-z][a-z0-9-]*)\]\]").unwrap());
        let text = escape(text);
        let text = CODE.replace_all(&text, "<code>$1</code>");
        let text = BOLD.replace_all(&text, "<b>$1</b>");
        REF.replace_all(&text, |capture: &Captures<'_>| {
            let id = &capture[1];
            if links && self.in_route.contains(id) {
                if let Some(card) = self.root.card(id) {
                    let title = self.inline(&card.text("title", id), false);
                    return format!("<a class=\"ref\" href=\"#c-{id}\">{title}</a>");
                }
            }
            format!("<span class=\"ref out\">{id}</span>")
        }).into_owned()
    }

    fn math(&mut self, text: &str) -> String {
        let display = text.starts_with("$$");
        let tex = text.trim_matches('$');
        let key = format!("{}{tex}", if display { "D" } else { "I" });
        if let Some(math) = self.math.get(&key) {
            return math.clone();
        }
        let delim = if display { "$$" } else { "$" };
        let input = format!("{delim}{tex}{delim}");
        let mut html = escape(&input);
        if !self.tool_missing {
            match external_command_for("pandoc", None, true) {
                Ok(mut command) => {
                    command.args(["-f", "markdown+tex_math_dollars", "-t", "html", "--mathml"]);
                    if let Ok((0, output, _)) = capture(command, Duration::from_secs(30), Some(&input)) {
                        if output.contains("<math") {
                            let output = output.trim();
                            let output = output.strip_prefix("<p>").unwrap_or(output);
                            html = output.strip_suffix("</p>").unwrap_or(output).to_owned();
                        }
                    }
                }
                Err(error) => {
                    eprintln!("{error:#}");
                    self.tool_missing = true;
                }
            }
        }
        self.math.insert(key, html.clone());
        html
    }
}

pub(super) fn file_url(path: &Path) -> Result<String> {
    let path = resolve(path)?;
    let url = url::Url::from_file_path(&path).map_err(|()| anyhow::anyhow!("invalid file path {}", path.display()))?;
    Ok(escape(url.as_str()))
}
