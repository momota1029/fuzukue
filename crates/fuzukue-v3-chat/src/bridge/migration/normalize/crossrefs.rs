//! Keep the reference itself live when cleveref supplies a prefix. Resolve
//! kind from the labelled object (including forward references and shared
//! counters), never by guessing from a label's spelling.
use super::*;

type ReferenceNames = BTreeMap<(String, bool), (String, String)>;

pub(super) fn clever_command(cmd: &str) -> bool {
    matches!(
        cmd,
        "cref" | "Cref" | "crefrange" | "Crefrange" | "namecref" | "nameCref" | "labelcref"
    )
}

// A separator can include leading and trailing spaces. Unlike a heading,
// " and~" must retain both its breakable space and its tie to the number.
// Never copy a user-defined control word into a live style command.
fn literal_conjunction(mut text: &str) -> Option<String> {
    let mut out = String::new();
    while let Some(c) = text.chars().next() {
        if let Some((cmd, tail)) = command(text) {
            text = tail;
            match cmd {
                "nobreakspace" => {
                    text = tail.trim_start_matches(' ');
                    text = text.strip_prefix("{}").unwrap_or(text);
                    out.push('\u{a0}');
                }
                " " | "&" | "#" | "$" | "_" | "%" | "{" | "}" => out.push_str(cmd),
                _ => return None,
            }
        } else if let Some((mark, n)) = text_ligature(text) {
            out.push(mark);
            text = &text[n..];
        } else {
            text = &text[c.len_utf8()..];
            match c {
                '\\' | '{' | '}' | '#' | '$' | '&' | '%' | '^' | '_' => return None,
                '~' => out.push('\u{a0}'),
                ' ' => {
                    out.push(' ');
                    text = text.trim_start_matches(' ');
                }
                c if c.is_control() => return None,
                _ => out.push(c),
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

#[derive(Default)]
pub(super) struct CrossRefs {
    names: BTreeMap<String, (String, String)>,
    declared: BTreeSet<(String, bool)>,
    live_names: ReferenceNames,
    active: bool,
    groups: BTreeMap<usize, usize>,
    // Only a direct \Cref in math sets its name as individual variables.
    // A reference inside \text keeps the surrounding text face.
    pub(super) math_names: BTreeSet<usize>,
    name_in_link: bool,
    capitalize: bool,
    full_names: bool,
    unsorted: bool,
    uncompressed: bool,
    capital: BTreeMap<String, (String, String)>,
    labels: BTreeMap<String, String>,
    pub(super) aliases: BTreeMap<String, String>,
    urls: BTreeSet<String>,
    pub(super) page_anchors: BTreeSet<String>,
    fixed: BTreeSet<String>,
    // Markers can precede their destination. If a target remains absent,
    // drop only the delimiters, leaving its editable label in place.
    jumps: Vec<Jump>,
    inside_link: bool,
    pub(super) prose_labels: BTreeSet<String>,
    pub(super) inline_labels: BTreeSet<String>,
}

struct Jump {
    key: String,
    open: usize,
    close: usize,
    destination: Destination,
}

enum Destination {
    Point,
    Label,
    LinkedNumber,
}

// TeX authors use \hyperref[k]{\textsf{(\ref*{k})}} to link a styled
// number. Yumark's reference already has that link. Wrapping the text
// around it again would create separate links on both parentheses.
fn same_number(mut body: &str, key: &str) -> bool {
    // Limit repeated scans of nested groups in a long custom link.
    for _ in 0..8 {
        body = body.trim();
        if let Some(inner) = body.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            body = inner;
            continue;
        }
        let Some((cmd, args)) = command(body) else {
            return false;
        };
        let Some((inner, rest)) = group(args.strip_prefix('*').unwrap_or(args)) else {
            return false;
        };
        if !rest.trim().is_empty() {
            return false;
        }
        match cmd {
            "ref" | "pageref" | "eqref" => return inner == key,
            "textsf" | "textbf" | "textrm" | "textit" | "emph" => body = inner,
            _ => return false,
        }
    }
    false
}

// amsmath saves the original \label as \ltx@label. A document may
// attach additional reference keys to one display using this literal name.
// Never expand the contents of an arbitrary \csname.
pub(super) fn adjacent_label(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    s.strip_prefix(r"\label")
        .or_else(|| s.strip_prefix(r"\csname ltx@label\endcsname"))
        .or_else(|| s.strip_prefix(r"\alsoLabel"))
        .and_then(group)
}

// A distinct, literal list title is editable on its own. Never copy TeX
// control sequences into a display string or bind two different spellings.
pub(super) fn contents_option(
    meta: &HeadingMetadata<'_>,
    cmd: &str,
    title: &str,
) -> Option<String> {
    if meta.matching_titles(cmd, title).is_some() {
        return Some("toc=true".into());
    }
    let (level, short) = meta.contents?;
    let short = short.trim();
    if level != cmd
        || short.is_empty()
        || short.contains([
            '\\', '$', '%', '#', '~', '^', '&', '_', '{', '}', '\n', '\r',
        ])
    {
        return None;
    }
    Some(format!(r#"toc_title="{}""#, verbatim::quoted(short, false)))
}

// A separate phantom section gives this line its own destination. Entries
// paired with a visible heading have already been consumed with the heading.
pub(super) fn contents_entry(tail: &str) -> Option<(String, &str)> {
    let ("addcontentsline", args) = command(tail.trim_start())? else {
        return None;
    };
    let ("toc", args) = group(args)? else {
        return None;
    };
    let (level @ ("chapter" | "part" | "section" | "subsection" | "subsubsection"), args) =
        group(args)?
    else {
        return None;
    };
    let (title, rest) = group(args)?;
    let title = title.trim();
    if title.is_empty()
        || title.contains(['\\', '$', '%', '#', '~', '^', '&', '_', '{', '}'])
        || title.chars().any(char::is_control)
    {
        return None;
    }
    Some((
        format!(
            r#"\contents_entry("{level}", "{}")"#,
            verbatim::quoted(title, false)
        ),
        rest,
    ))
}

impl CrossRefs {
    pub(super) fn options(&mut self, preamble: &str) {
        if !preamble.contains("cleveref") {
            return;
        }
        let clean = strip_comments(preamble);
        for (command, tail) in jsclasses::preamble_commands(&clean) {
            let Some((options, rest)) = (match command {
                "PassOptionsToPackage" => group(tail),
                "usepackage" | "RequirePackage" => option(tail),
                _ => None,
            }) else {
                continue;
            };
            if !group(rest).is_some_and(|(s, _)| s.split(',').any(|k| k.trim() == "cleveref")) {
                continue;
            }
            for flag in options.split(',').map(str::trim) {
                match flag {
                    "nameinlink" => self.name_in_link = true,
                    "capitalise" | "capitalize" => self.capitalize = true,
                    "noabbrev" => self.full_names = true,
                    "nosort" | "sort" | "compress" | "sort&compress" => {
                        self.unsorted = matches!(flag, "nosort" | "compress");
                        self.uncompressed = matches!(flag, "nosort" | "sort");
                    }
                    _ => {}
                }
            }
        }
    }

    // Wait for the ordinary label pass to resolve aliases, collisions
    // and forward references. A missing key stays visible in the draft.
    pub(super) fn group(&self, id: usize, cmd: &str, mut text: &str) -> Option<(String, usize)> {
        let &count = self.groups.get(&id)?;
        let initial = text.len();
        let mut names = Vec::with_capacity(count);
        for i in 0..count {
            if i > 0 {
                text = text.strip_prefix(',')?.trim_start();
            }
            let (name, tail) = text.strip_prefix(r"\ref:")?.split_once(';')?;
            if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return None;
            }
            names.push(name);
            text = tail;
        }
        // An immediately following semicolon terminates the Yumark
        // command. Supply that terminator so the author's punctuation
        // survives, just as it does after a single \ref:key;.
        let end = if text.starts_with(';') { ";" } else { "" };
        Some((
            format!(r#"{cmd}("{}"){end}"#, names.join(", ")),
            initial - text.len(),
        ))
    }

    pub(super) fn settings(&self, macros: &BTreeMap<String, (usize, String)>) -> Vec<String> {
        if !self.active {
            return vec![];
        }
        let mut out = vec![];
        let mut flags: Vec<_> = [
            (self.name_in_link, "linked=true"),
            (self.capitalize, "capitalize=true"),
            (self.full_names, "full=true"),
            (self.unsorted, "sort=false"),
            (self.uncompressed, "compress=false"),
        ]
        .into_iter()
        .filter_map(|(on, flag)| on.then(|| flag.to_owned()))
        .collect();
        for (key, command) in [
            ("pair", "crefpairconjunction"),
            ("middle", "crefmiddleconjunction"),
            ("final", "creflastconjunction"),
            ("range", "crefrangeconjunction"),
        ] {
            if let Some((0, body)) = macros.get(command) {
                if let Some(text) = literal_conjunction(body) {
                    flags.push(format!(r#"{key}="{}""#, verbatim::quoted(&text, false)));
                }
            }
        }
        if !flags.is_empty() {
            out.push(format!("\\ref_style({})", flags.join(", ")));
        }
        for ((kind, capital), (one, many)) in &self.live_names {
            let plural = if one == many {
                String::new()
            } else {
                format!(r#", plural="{many}""#)
            };
            let form = if *capital { ", capital=true" } else { "" };
            out.push(format!(r#"\ref_name("{kind}", "{one}"{plural}{form})"#));
        }
        out
    }

    pub(super) fn after_aliases<'s>(&self, key: &str, mut tail: &'s str) -> &'s str {
        while let Some((other, rest)) = adjacent_label(tail) {
            if self.aliases.get(other.trim()).map(String::as_str) != Some(key.trim()) {
                break;
            }
            tail = rest;
        }
        tail
    }

    pub(super) fn add_external(&mut self, external: &Catalog) {
        for (key, name) in external.entries() {
            self.labels
                .entry(key.to_owned())
                .or_insert_with(|| name.to_owned());
        }
    }
    pub(super) fn declaration<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        if cmd == "DeclareUrlCommand" {
            let (name, t) = arg(t)?;
            let (_, after) = group(t)?;
            self.urls.insert(name.strip_prefix('\\')?.into());
            return Some(after);
        }
        if !matches!(cmd, "crefname" | "Crefname") {
            return None;
        }
        let (kind, t) = group(t)?;
        let (one, t) = group(t)?;
        let (many, after) = group(t)?;
        let names = if cmd == "Crefname" {
            &mut self.capital
        } else {
            &mut self.names
        };
        names.insert(
            kind.to_owned(),
            (jsclasses::heading(one)?, jsclasses::heading(many)?),
        );
        self.declared.insert((kind.to_owned(), cmd == "Crefname"));
        Some(after)
    }

    pub(super) fn collect(
        &mut self,
        mut body: &str,
        declarations: Option<&statements::Statements>,
    ) {
        let mut current = "";
        let mut seen = BTreeSet::new();
        let mut statement = None;
        let mut stack = vec![];
        while !body.is_empty() {
            if let Some(t) = opaque(body) {
                body = t;
                continue;
            }
            let Some((cmd, t)) = command(body) else {
                body = &body[body.chars().next().unwrap().len_utf8()..];
                continue;
            };
            body = t;
            match cmd {
                "begin" => {
                    let Some((kind, t)) = group(t) else {
                        continue;
                    };
                    stack.push((current, statement));
                    // The current theorem's counter survives a display
                    // or another nested group. A label *inside* that
                    // group, however, may identify a different object.
                    statement = declarations
                        .filter(|decl| decl.has(kind))
                        .and_then(|_| skip_option(t).trim_start().strip_prefix(r"\label"))
                        .and_then(group)
                        .map(|(key, _)| key.trim())
                        .filter(|key| !key.is_empty() && !key.contains('\\'));
                    current =
                        match kind.trim_end_matches('*') {
                            "equation" | "align" | "alignat" | "gather" | "eqnarray"
                            | "multline" => "equation",
                            "longtable" => "table",
                            "aligned" | "alignedat" | "gathered" | "split" | "center"
                            | "minipage" => current,
                            name => name,
                        };
                    body = t;
                }
                "[" => {
                    stack.push((current, statement.take()));
                    current = "equation";
                }
                "end" => {
                    (current, statement) = stack.pop().unwrap_or(("", None));
                    if let Some((_, t)) = group(t) {
                        body = t;
                    }
                }
                "]" => (current, statement) = stack.pop().unwrap_or(("", None)),
                "refstepcounter" | "caption" | "item" | "phantomsection" => statement = None,
                "part" | "chapter" | "section" | "subsection" | "subsubsection" | "paragraph" => {
                    statement = None;
                    current = cmd
                }
                "label" => {
                    if let Some((key, t)) = group(skip_option(t)) {
                        // An item can contain its own page target even inside
                        // a theorem. A nested display belongs to its own
                        // counter. Do not invent a number for a bare \ref.
                        let in_list = matches!(current, "enumerate" | "itemize" | "description");
                        if !seen.insert(key.trim()) {
                            self.prose_labels.remove(key.trim());
                            self.inline_labels.remove(key.trim());
                        } else if (stack.is_empty() || in_list) && !key.trim().is_empty() {
                            self.prose_labels.insert(key.trim().to_owned());
                            if in_list || current == "paragraph" {
                                self.inline_labels.insert(key.trim().to_owned());
                            }
                        }
                        if !current.is_empty() && current.len() <= 80 {
                            self.labels.insert(key.trim().to_owned(), current.into());
                        }
                        let mut primary = key.trim();
                        if let Some(first) = statement {
                            if !primary.is_empty() && !primary.contains('\\') && primary != first {
                                self.aliases.insert(primary.into(), first.into());
                                primary = first;
                            }
                        }
                        body = t;
                        while let Some((other, after)) = adjacent_label(body) {
                            seen.insert(other.trim());
                            self.prose_labels.remove(other.trim());
                            if !key.is_empty()
                                && !other.is_empty()
                                && other.trim() != primary
                                && !key.contains('\\')
                                && !other.contains('\\')
                            {
                                self.labels.insert(other.trim().into(), current.into());
                                self.aliases.insert(other.trim().into(), primary.into());
                            }
                            body = after;
                        }
                    }
                }
                _ => (),
            }
        }
    }

    pub(super) fn english_names(&mut self) {
        for (kind, name, plural) in [
            ("chapter", "Chapter", "Chapters"),
            ("section", "Section", "Sections"),
            ("subsection", "Section", "Sections"),
            ("subsubsection", "Section", "Sections"),
            ("figure", "Figure", "Figures"),
            ("table", "Table", "Tables"),
            ("equation", "Equation", "Equations"),
            ("theorem", "Theorem", "Theorems"),
            ("thm", "Theorem", "Theorems"),
            ("lemma", "Lemma", "Lemmas"),
            ("lem", "Lemma", "Lemmas"),
            ("definition", "Definition", "Definitions"),
            ("defn", "Definition", "Definitions"),
            ("proposition", "Proposition", "Propositions"),
            ("prop", "Proposition", "Propositions"),
            ("corollary", "Corollary", "Corollaries"),
            ("cor", "Corollary", "Corollaries"),
            ("remark", "Remark", "Remarks"),
            ("rem", "Remark", "Remarks"),
            ("example", "Example", "Examples"),
            ("exercise", "Exercise", "Exercises"),
        ] {
            if !self.names.contains_key(kind) {
                self.names.insert(
                    kind.into(),
                    (name.to_ascii_lowercase(), plural.to_ascii_lowercase()),
                );
                self.capital
                    .entry(kind.into())
                    .or_insert_with(|| (name.into(), plural.into()));
            }
        }
    }

    pub(super) fn name(&self, what: &str, cap: bool, many: bool) -> Option<&str> {
        let pair = self
            .capital
            .get(what)
            .filter(|_| cap)
            .or_else(|| self.names.get(what));
        if let Some(pair) = pair {
            return Some(if many { &pair.1 } else { &pair.0 });
        }
        Some(match what {
            "chapter" => "章",
            "section" | "subsection" | "subsubsection" => "節",
            "equation" => "式",
            "figure" => "図",
            "table" => "表",
            "theorem" | "thm" => "定理",
            "lemma" | "lem" => "補題",
            "definition" | "defn" => "定義",
            "proposition" | "prop" => "命題",
            "corollary" | "cor" => "系",
            "remark" | "rem" => "注意",
            "example" => "例",
            "exercise" => "演習問題",
            _ => return None,
        })
    }
}

// Preserve the URI as entered, including the fragment. Reject TeX control
// sequences, credentials and local actions. No resource is fetched here.
fn web_address(s: &str) -> bool {
    s.len() <= 4096
        && (s.starts_with("https://") || s.starts_with("http://"))
        && !s.split_once("://").is_some_and(|(_, rest)| {
            rest.starts_with('/')
                || rest
                    .split(['/', '?', '#'])
                    .next()
                    .is_some_and(|h| h.contains('@'))
        })
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b))
        && url::Url::parse(s)
            .is_ok_and(|u| u.has_host() && u.username().is_empty() && u.password().is_none())
}

impl Document {
    fn link_text(&self, value: &str) -> String {
        self.literal_value(value)
            .as_deref()
            .unwrap_or(value)
            .replace(r"\_", "_")
            .replace(r"\%", "%")
            .replace(r"\#", "#")
            .replace(r"\&", "&")
            .replace(r"\$", "$")
    }

    pub(super) fn hyperlink<'s>(
        &mut self,
        cmd: &str,
        t: &'s str,
        depth: usize,
    ) -> Result<Option<&'s str>> {
        if matches!(cmd, "url" | "nolinkurl" | "path") || self.crossrefs.urls.contains(cmd) {
            if let Some((value, after)) = group(t) {
                let value = self.link_text(value);
                if cmd == "url" && !self.crossrefs.inside_link && web_address(&value) {
                    self.emit(format!(r#"\url("{}")"#, verbatim::quoted(&value, false)));
                } else if cmd != "url" && !value.is_empty() && !value.contains(['\r', '\n']) {
                    // A declared URL command or \path often holds a long file
                    // name or theorem identifier. It must remain literal and
                    // breakable, never an active link or an unbreakable word.
                    self.emit(format!(r#"\code("{}")"#, verbatim::quoted(&value, false)));
                } else {
                    self.plain_or_literal(&value);
                }
                return Ok(Some(after));
            }
            return Ok(None);
        }
        let (key, tail) = match cmd {
            "href" => group(skip_option(t)),
            "hyperlink" => group(t),
            "hyperref" => option(t),
            _ => None,
        }
        .unwrap_or(("", t));
        if key.is_empty() && tail == t {
            return Ok(None);
        }
        let Some((body, after)) = group(tail) else {
            return Ok(None);
        };
        let key = self.link_text(key);
        let raw = key.trim();
        let external = cmd == "href";
        // As in reference(), expand constants at the call site, before
        // another inclusion can redefine the prefix. Leave URLs alone.
        let expanded = if external {
            None
        } else {
            self.expanded_key(raw)
        };
        let key = expanded.as_deref().unwrap_or(raw);
        let bind = !self.crossrefs.inside_link
            && !body.contains("\n\n")
            && !body.contains(r"\begin{")
            && !body.contains(r"\par")
            && (!external || web_address(key));
        if bind && !external {
            let destination = if cmd == "hyperlink" {
                Destination::Point
            } else if same_number(body, raw) {
                Destination::LinkedNumber
            } else {
                Destination::Label
            };
            self.internal_link(key, destination, |doc| doc.render_title(body, depth + 1))?;
        } else if bind {
            self.emit(format!(r#"\link("{}")["#, verbatim::quoted(key, false)));
            self.crossrefs.inside_link = true;
            let result = self.render_title(body, depth + 1);
            self.crossrefs.inside_link = false;
            result?;
            self.emit("]");
        } else {
            if external {
                self.notes
                    .insert(format!("リンク先は移行記録に保持: {key}"));
            }
            self.render_title(body, depth + 1)?;
        }
        Ok(Some(after))
    }

    // The title of a navigation shortcut and each field of a fixed-width
    // index can have their own destination. Preserve only explicit links.
    pub(super) fn field_link(
        &mut self,
        template: &str,
        field: &str,
        key: &str,
        value: &str,
        render: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if self.crossrefs.inside_link || value.contains("\n\n") || value.contains(r"\begin{") {
            return render(self);
        }
        let label = template.match_indices(r"\hyperref").find_map(|(i, cmd)| {
            let (label, tail) = option(template[i + cmd.len()..].trim_start())?;
            let (content, _) = group(tail.trim_start())?;
            if content.trim() != field {
                return None;
            }
            match label.trim() {
                "#1" => Some(key.trim().to_owned()),
                "eq:#1" => Some(format!("eq:{}", key.trim())),
                _ => None,
            }
        });
        let Some(label) = label else {
            return render(self);
        };
        let expanded = self.expanded_key(&label);
        let label = expanded.as_deref().unwrap_or(&label);
        self.internal_link(label, Destination::Label, render)
    }

    fn internal_link(
        &mut self,
        key: &str,
        destination: Destination,
        render: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let open = self.markers.len();
        self.emit("");
        self.crossrefs.inside_link = true;
        let result = render(self);
        self.crossrefs.inside_link = false;
        result?;
        let close = self.markers.len();
        self.emit("");
        let label = if matches!(destination, Destination::Point) {
            key
        } else {
            self.crossrefs.aliases.get(key).map_or(key, String::as_str)
        };
        self.crossrefs.jumps.push(Jump {
            key: label.to_owned(),
            open,
            close,
            destination,
        });
        Ok(())
    }

    // A run-in heading or a hyperref phantom section has a location
    // but need not step any counter. Do not invent a printed number.
    pub(super) fn page_anchor(&mut self, key: &str) -> bool {
        self.named_anchor(key, None)
    }
    pub(super) fn named_anchor(&mut self, key: &str, number: Option<&str>) -> bool {
        !self.slides && self.link_target(key, number)
    }
    // An explicit hypertarget can also denote a point *within* a slide.
    // Let the ordinary frame importer handle numbered frame labels.
    pub(super) fn link_target(&mut self, key: &str, number: Option<&str>) -> bool {
        let Some(key) = self.register_target(key, number.is_some()) else {
            return false;
        };
        if let Some(number) = number {
            self.emit(format!(r#"\anchor(number = "{number}", "{key}")"#));
        } else {
            self.emit(format!(r#"\anchor("{key}")"#));
        }
        true
    }
    pub(super) fn register_target(&mut self, key: &str, numbered: bool) -> Option<String> {
        let expanded = self.expanded_key(key);
        let key = expanded.as_deref().unwrap_or(key);
        if key.is_empty()
            || key.len() > 200
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || "-_:.+/".contains(c))
            || self.crossrefs.aliases.contains_key(key)
            || self.captions.get(key).is_some()
            || !self.crossrefs.page_anchors.insert(key.into())
        {
            return None;
        }
        if numbered {
            self.crossrefs.fixed.insert(key.into());
        }
        Some(key.to_owned())
    }

    // Resolve after rendering so a page link can precede its destination.
    // Leave ordinary numbered anchors with the TeX importer. Each generated
    // marker is unique, and the delimiters are forbidden in the source.
    pub(super) fn resolve_page_anchors(&mut self) {
        if !self.slides {
            self.rewrite_page_anchors();
        }
    }

    // The importer assigns unique Yumark identifiers. Use those exact
    // names both for forward links and when replaying the map during sync.
    pub(in super::super) fn resolve_links(&mut self, map: &serde_json::Value) {
        if self.crossrefs.jumps.is_empty() {
            return;
        }
        let mut targets = BTreeMap::new();
        for item in map["items"].as_array().into_iter().flatten() {
            if self.slides && item["kind"] != "frame" {
                continue;
            }
            let Some(label) = item["label"].as_str() else {
                continue;
            };
            let target = item["target"].as_str().filter(|name| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
            targets
                .entry(label)
                .and_modify(|v| *v = None)
                .or_insert(target);
        }
        for Jump {
            key,
            open,
            close,
            destination,
        } in self.crossrefs.jumps.drain(..)
        {
            // Only the default stage and <1> denote a frame's first page.
            let label = if self.slides {
                key.strip_suffix("<1>").unwrap_or(&key)
            } else {
                &key
            };
            if self.crossrefs.page_anchors.contains(&key) {
                self.markers[open] = format!(r#"\jump("{key}")["#);
                self.markers[close] = "]".into();
            } else if self.slides && matches!(destination, Destination::LinkedNumber) {
                // The slide importer already chose the linked command.
                // Removing the star restores that link even for an equation,
                // which is recorded within a frame, not in the frame index.
                for marker in &mut self.markers[open + 1..close] {
                    if matches!(marker.as_str(), r"\plain_ref" | r"\page_number") {
                        marker.clear();
                    }
                }
            } else if let Some(target) = targets
                .get(label)
                .copied()
                .flatten()
                .filter(|_| self.slides || !matches!(destination, Destination::Point))
            {
                if matches!(destination, Destination::LinkedNumber) {
                    // The starred inner number has no link of its own.
                    // Its enclosing hyperref supplies exactly that link,
                    // with the same destination. Keep it as one atom.
                    for marker in &mut self.markers[open + 1..close] {
                        match marker.as_str() {
                            r"\plain_ref" => *marker = r"\number_ref".into(),
                            r"\page_number" => *marker = r"\pageref".into(),
                            _ => {}
                        }
                    }
                    continue;
                }
                let command = if self.slides { "slide_link" } else { "link_to" };
                self.markers[open] = format!(r#"\{command}("{target}")["#);
                self.markers[close] = "]".into();
            } else {
                self.notes
                    .insert(format!("リンクの表示名を保持。参照先を確認: {key}"));
            }
        }
    }

    fn rewrite_page_anchors(&mut self) {
        if self.crossrefs.page_anchors.is_empty() {
            return;
        }
        let mut out = String::new();
        let mut from = 0;
        let mut cuts = Vec::new();
        for (pos, _) in self.text.match_indices('\u{e000}') {
            let Some((id, rest)) = self.text[pos + '\u{e000}'.len_utf8()..].split_once('\u{e001}')
            else {
                break;
            };
            let Ok(id) = id.parse::<usize>() else {
                continue;
            };
            let Some(marker) = self.markers.get_mut(id).filter(|m| {
                matches!(
                    m.as_str(),
                    r"\pageref" | r"\page_number" | r"\number_ref" | r"\paren_ref"
                )
            }) else {
                continue;
            };
            let Some((key, after)) = rest.strip_prefix(r"\ref").and_then(group) else {
                continue;
            };
            if self.crossrefs.page_anchors.contains(key) {
                *marker = if marker == r"\page_number" {
                    format!(r#"\anchor_page(link=false,"{key}")"#)
                } else if marker == r"\pageref" {
                    format!(r#"\anchor_page("{key}")"#)
                } else if self.crossrefs.fixed.contains(key) {
                    let link = format!(r#"\anchor_ref("{key}")"#);
                    if marker == r"\paren_ref" {
                        format!("({link})")
                    } else {
                        link
                    }
                } else {
                    continue;
                };
                let cut = self.text.len() - rest.len();
                out.push_str(&self.text[from..cut]);
                from = self.text.len() - after.len();
                cuts.push((cut, from, out.len()));
            }
        }
        if from != 0 {
            // The reader uses byte offsets into the normalized TeX. Removing
            // a reference must also move every later statement, figure and
            // equation tag, even in an ordinary (non-card) TeX document.
            let revised = |at: usize| {
                let i = cuts.partition_point(|&(start, _, _)| start < at);
                if i == 0 {
                    at
                } else {
                    let (_, end, dest) = cuts[i - 1];
                    dest + at.saturating_sub(end)
                }
            };
            for at in self.card_offsets.iter_mut().flatten() {
                *at = revised(*at);
            }
            self.statements.reindex(revised);
            self.numbering.reindex(revised);
            out.push_str(&self.text[from..]);
            self.text = out;
        }
    }

    pub(super) fn math_link(&mut self, cmd: &str, key: &str) -> String {
        let marker = self.markers.len();
        let link = self.math_text_link(cmd, key);
        if matches!(cmd, "cref" | "Cref")
            && !key.contains(',')
            && self.numbering.links.contains_key(&marker)
        {
            self.crossrefs.math_names.insert(marker);
        }
        link
    }

    pub(super) fn math_text_link(&mut self, cmd: &str, key: &str) -> String {
        if cmd == "autoref" && !key.contains(',') && self.external_number(key, false).is_none() {
            return self.math_number(key, super::numbering::MathLink::Auto);
        }
        if !matches!(cmd, "cref" | "Cref" | "autoref") {
            return self.math_reference(key, matches!(cmd, "eqref" | "myref"));
        }
        let mut out = String::new();
        for (n, k) in key.split(',').map(str::trim).enumerate() {
            if n > 0 {
                out.push_str(", ");
            }
            let mut parens = false;
            let mut named = false;
            let primary = self.crossrefs.aliases.get(k).map_or(k, String::as_str);
            if let Some(kind) = self.crossrefs.labels.get(primary) {
                parens = kind == "equation" && cmd != "autoref";
                // Like a prose cleveref, a single reference follows the
                // shared counter (or its explicit aliascnt reference kind).
                let kind = if cmd != "autoref" && !key.contains(',') {
                    self.statements.counter(kind).unwrap_or(kind)
                } else {
                    kind.as_str()
                };
                let auto = (cmd == "autoref")
                    .then(|| self.macros.get(&format!("{kind}autorefname")))
                    .flatten()
                    .filter(|(n, _)| *n == 0)
                    .map(|(_, name)| name.trim());
                if let Some(name) = auto
                    .or_else(|| {
                        self.crossrefs
                            .name(kind, cmd != "cref" || self.crossrefs.capitalize, false)
                    })
                    .or_else(|| self.theorems.get(kind).map(String::as_str))
                    .filter(|s| s.chars().all(|c| c.is_alphanumeric() || c == ' '))
                {
                    named = true;
                    out.push_str(name);
                    if name.is_ascii() {
                        out.push(' ');
                    }
                }
            }
            let marker = self.markers.len();
            out.push_str(&self.math_reference(k, parens));
            if !named && self.numbering.links.contains_key(&marker) {
                self.numbering.infer_name.insert(marker, cmd != "cref");
            }
        }
        out
    }

    // Local targets can keep their families live in Yumark and in
    // the exported TeX. External labels and literal figure numbers still
    // have to use the captured number from the contributing file.
    fn live_clever(&mut self, key: &str, extra: &mut ReferenceNames) -> bool {
        if self.slides
            || self.layout.js.is_none() && self.layout.ams.is_none() && !self.captions.live
            || self.crossrefs.page_anchors.contains(key)
            || self.external_number(key, false).is_some()
        {
            return false;
        }
        let Some(kind) = self.crossrefs.labels.get(key) else {
            return false;
        };
        let canonical = match kind.as_str() {
            "section" | "subsection" | "subsubsection" => "section",
            "chapter" | "equation" => kind.as_str(),
            "figure" | "table" if self.captions.live => kind.as_str(),
            _ => match self.statements.counter(kind) {
                Some(counter) => counter,
                None => return false,
            },
        };
        let plain = |name: &str| {
            !name.is_empty()
                && name.chars().all(|c| {
                    c.is_alphanumeric() || matches!(c, ' ' | '\u{a0}' | '-' | '.' | '–' | '—')
                })
        };
        // Even "Table" can be an intentional override. If only one form
        // was supplied, cleveref changes case on the first token of the
        // other form. Preserve that distinction across both writers.
        let mut authored = false;
        for (capital, names) in [
            (false, &self.crossrefs.names),
            (true, &self.crossrefs.capital),
        ] {
            let key = (canonical.to_owned(), capital);
            if !self.crossrefs.declared.contains(&key) {
                continue;
            }
            let Some((one, many)) = names.get(canonical) else {
                return false;
            };
            if !plain(canonical) || !plain(one) || !plain(many) {
                return false;
            }
            extra.insert(key, (one.clone(), many.clone()));
            authored = true;
        }
        // Abbreviated counter keys such as thm still need their English
        // expansion. Ordinary English names are already built in.
        if !authored {
            if let Some((one, many)) = self.crossrefs.names.get(canonical) {
                if one != canonical || many != &format!("{canonical}s") {
                    extra.insert((canonical.to_owned(), false), (one.clone(), many.clone()));
                }
            }
        }
        true
    }

    pub(super) fn clever<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        if !clever_command(cmd) {
            return None;
        }
        let (list, mut tail) = group(t.trim_start_matches('*'))?;
        let list = strip_comments(list);
        let mut keys: Vec<_> = list.split(',').map(str::trim).collect();
        let last_key;
        let range = cmd.ends_with("range");
        if range {
            let (last, t) = group(tail)?;
            last_key = strip_comments(last);
            keys.push(last_key.trim());
            tail = t;
        }
        if keys.len() > 256
            || keys
                .iter()
                .any(|k| k.is_empty() || k.contains(['\\', '{', '}', '%']))
        {
            return None;
        }
        let mut terms = BTreeMap::new();
        if matches!(cmd, "Cref" | "cref")
            && !t.starts_with('*')
            && keys.iter().all(|key| self.live_clever(key, &mut terms))
        {
            self.crossrefs.active = true;
            self.crossrefs.live_names.extend(terms);
            if keys.len() > 1 {
                self.crossrefs.groups.insert(self.markers.len(), keys.len());
            }
            self.emit(if cmd == "Cref" { r"\Cref" } else { r"\cref" });
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    self.text.push_str(", ");
                }
                self.reference(key, false);
            }
            return Some(tail);
        }
        let english =
            self.layout.ams.is_some() || self.layout.js.as_ref().is_some_and(|js| js.english);
        let separator = |last| {
            if !english {
                "、"
            } else if last {
                " and "
            } else {
                ", "
            }
        };
        let mut i = 0;
        while i < keys.len() {
            let kind = self
                .crossrefs
                .labels
                .get(keys[i])
                .cloned()
                .unwrap_or_default();
            let mut end = i + 1;
            while end < keys.len() && self.crossrefs.labels.get(keys[end]) == Some(&kind) {
                end += 1;
            }
            if i > 0 {
                self.text.push_str(separator(end == keys.len()));
            }
            if cmd != "labelcref" {
                if let Some(name) = self
                    .crossrefs
                    .name(&kind, cmd.contains('C'), end > i + 1)
                    .or_else(|| self.theorems.get(&kind).map(String::as_str))
                {
                    if name.chars().all(|c| c.is_alphanumeric() || c == '\u{a0}') {
                        self.text.push_str(name);
                        if name.is_ascii() {
                            self.text.push(' ');
                        }
                    } else {
                        self.emit(format!("\\chars(\"{}\")", verbatim::quoted(name, false)));
                    }
                } else if cmd.starts_with("name") {
                    self.notes.insert(format!("参照名を確認: {}", keys[i]));
                }
            }
            if !cmd.starts_with("name") {
                for (at, key) in keys[i..end].iter().enumerate() {
                    if at > 0 {
                        self.text.push_str(if range {
                            "–"
                        } else {
                            separator(i + at + 1 == end)
                        });
                    }
                    if self.external_ref(key, kind == "equation", false) {
                        continue;
                    }
                    if !self.captions.live {
                        if let Some((_, number)) = self.captions.get(key) {
                            self.text.push_str(number);
                            continue;
                        }
                    }
                    if !self.slides {
                        self.emit(if kind == "equation" {
                            r"\paren_ref"
                        } else {
                            r"\number_ref"
                        });
                    }
                    self.reference(key, false);
                }
            }
            i = end;
        }
        Some(tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_wrapped_reference_supplies_its_own_link() {
        for body in [
            r"\textsf{(\ref*{x})}",
            r"(\emph{\eqref{x}})",
            r"\pageref{x}",
            r"\pageref*{x}",
        ] {
            assert!(same_number(body, "x"), "{body}");
        }
        for body in [
            r"\ref{x} and more",
            r"(\ref{y})",
            r"p. \pageref*{x}",
            r"\url{x}",
        ] {
            assert!(!same_number(body, "x"), "{body}");
        }
    }

    #[test]
    fn article_links_distinguish_labels_points_and_ambiguous_destinations() -> Result<()> {
        let input = r"\documentclass{article}
\begin{document}
\hyperref[first]{First} \hyperref[amb]{Duplicate} \hyperlink{first}{Point}
\hyperref[bad]{Unsafe} \hyperref[other]{Other}.
\end{document}";
        let mut doc = Document::parse(input, false)?;
        doc.resolve_links(&serde_json::json!({"items":[
            {"kind":"heading","label":"first","target":"sec_first"},
            {"kind":"heading","label":"amb","target":"sec_amb"},
            {"kind":"equation","label":"amb","target":"eq_amb"},
            {"kind":"heading","label":"bad","target":"not\"plain"}
        ]}));
        let commands: Vec<_> = doc
            .markers
            .iter()
            .filter(|v| v.starts_with(r"\link_to("))
            .map(String::as_str)
            .collect();
        assert_eq!(commands, [r#"\link_to("sec_first")["#]);
        for k in ["first", "amb", "bad", "other"] {
            assert!(
                doc.notes.iter().any(|s| s.ends_with(&format!(": {k}"))),
                "{:?}",
                doc.notes
            );
        }
        Ok(())
    }

    #[test]
    fn index_links_keep_their_field_and_the_go_caption_owns_its_link() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\newcommand{\lineitem}[4]{\noindent\makebox[.28\linewidth][l]{\hyperref[#1]{$#2$}}#3\hfill #4\par}
\newcommand{\itemeq}[3]{\noindent\makebox[.26\linewidth][l]{$#2$}\makebox[.60\linewidth][l]{\hyperref [eq:#1] {#3}}\hfill\eqref{eq:#1}\par}
\newcommand{\go}[2]{\hyperref[#1]{#2}\,\scriptsize p.\pageref*{#1}}
\newcommand{\jumpname}[2]{\hyperref[#1]{#2}}
\begin{document}
\lineitem{first}{K}{空間}{A}
\itemeq{two}{E}{期待値}
\go{first}{定理}
\jumpname{first}{ここ}
\lineitem{unknown}{X}{変数}{B}
\end{document}";
        let mut doc = Document::parse(input, false)?;
        doc.resolve_links(&serde_json::json!({"items":[
            {"kind":"heading","label":"first","target":"sec_first"},
            {"kind":"equation","label":"eq:two","target":"eq_two"}
        ]}));
        let commands: Vec<_> = doc
            .markers
            .iter()
            .filter(|v| v.starts_with(r"\link_to(") || *v == r"\page_number")
            .map(String::as_str)
            .collect();
        let first = r#"\link_to("sec_first")["#;
        assert_eq!(
            commands,
            [
                first,
                r#"\link_to("eq_two")["#,
                first,
                r"\page_number",
                first
            ]
        );
        assert_eq!(doc.text.matches(r"\ref{first}").count(), 1);
        assert!(doc.notes.iter().any(|s| s.ends_with(": unknown")));
        Ok(())
    }

    #[test]
    fn a_run_in_title_with_a_destination_does_not_add_a_numbered_heading() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\newcommand{\sub}[1]{\par\addvspace{1ex}\noindent #1\par}
\newcommand{\go}[2]{\hyperref[#1]{#2}\,\scriptsize p.\pageref*{#1}}
\begin{document}
\go{point:one}{移動}
\sub{別の表示}\phantomsection\label{point:one}
Text
\end{document}";
        let mut doc = Document::parse(input, false)?;
        doc.resolve_page_anchors();
        doc.resolve_links(&serde_json::json!({"items":[]}));
        for part in [
            r#"\anchor("point:one")"#,
            r#"\jump("point:one")["#,
            r#"\anchor_page(link=false,"point:one")"#,
        ] {
            assert!(
                doc.markers.iter().any(|m| m == part),
                "{part} in {:?}",
                doc.markers
            );
        }
        assert!(!doc.text.contains(r"\subsection"));
        Ok(())
    }

    #[test]
    fn cleveref_conjunctions_stay_in_the_style_not_in_the_label_list() -> Result<()> {
        let input = r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage[nameinlink]{cleveref}
\newcommand{\crefpairconjunction}{および}
\newcommand{\crefmiddleconjunction}{，}
\newcommand{\creflastconjunction}{，および}
\newcommand{\crefrangeconjunction}{から}
\begin{document}
\section{甲}\label{a}
\section{乙}\label{b}
\Cref{a,b}。
\end{document}";
        let doc = Document::parse(input, false)?;
        assert_eq!(
            doc.crossrefs.settings(&doc.macros)[0],
            r#"\ref_style(linked=true, pair="および", middle="，", final="，および", range="から")"#
        );
        assert_eq!(
            doc.crossrefs.groups.values().copied().collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(literal_conjunction(" or~").as_deref(), Some(" or\u{a0}"));
        assert_eq!(
            literal_conjunction(r" or\nobreakspace").as_deref(),
            Some(" or\u{a0}")
        );
        assert_eq!(literal_conjunction(r" \& ").as_deref(), Some(" & "));
        assert_eq!(literal_conjunction(" -- ").as_deref(), Some(" – "));
        assert!(literal_conjunction(r"\unknown{Text}").is_none());
        assert!(literal_conjunction("#1").is_none());
        Ok(())
    }

    #[test]
    fn upper_only_and_unused_names_do_not_generate_extra_settings() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{cleveref}
\Crefname{section}{Main section}{Main sections}
\crefname{figure}{Panel}{Panels}
\begin{document}
\section{First}\label{s}
\Cref{s} and \cref{s}.
\end{document}";
        let doc = Document::parse(input, false)?;
        assert_eq!(
            doc.crossrefs.settings(&doc.macros),
            [r#"\ref_name("section", "Main section", plural="Main sections", capital=true)"#]
        );
        Ok(())
    }

    #[test]
    fn abbreviated_ams_environments_follow_the_article_language() {
        let mut refs = CrossRefs::default();
        assert_eq!(refs.name("lem", true, false), Some("補題"));
        refs.english_names();
        assert_eq!(refs.name("lem", true, false), Some("Lemma"));
        assert_eq!(refs.name("prop", false, true), Some("propositions"));
        assert_eq!(refs.name("thm", false, false), Some("theorem"));
    }

    #[test]
    fn alias_scope_ends_when_another_counter_is_stepped() {
        let mut defs = statements::Statements::default();
        defs.declare("defn", "定義", None, None, false);
        let mut refs = CrossRefs::default();
        refs.collect(
            r"\begin{defn}\label{a}
              \begin{enumerate}\item\label{item}text\end{enumerate}
              \[\label{eq}x=y\]
              more \label{b}\label{c}
              \refstepcounter{other}\label{other}
              \end{defn}\label{after}",
            Some(&defs),
        );
        assert_eq!(refs.aliases.len(), 2);
        assert_eq!(refs.aliases["b"], "a");
        assert_eq!(refs.aliases["c"], "a");
        assert!(refs.prose_labels.contains("item"));
        assert!(!refs.prose_labels.contains("eq"));
        assert!(!refs.prose_labels.contains("a"));
    }

    #[test]
    fn heading_labels_can_follow_invisible_navigation_metadata() {
        let tail = "\\phantomsection% note\n\\addcontentsline{toc}{chapter}{Title}\\markboth{X}{Y}\\label{part}body";
        let info = heading_metadata(tail);
        assert_eq!(info.label, Some(("part", "body")));
        assert_eq!(info.contents, Some(("chapter", "Title")));
        let after =
            heading_metadata(r"\label{key}\markright{X}\addcontentsline{toc}{section}{After}");
        assert_eq!(after.contents, Some(("section", "After")));
        assert_eq!(
            heading_metadata(r"\markright{X}text\label{later}").label,
            None
        );
        let other = heading_metadata(r"\addcontentsline{lof}{figure}{X}\label{later}");
        assert_eq!(other.label, None);
        assert_eq!(other.contents, None);
        let broken = heading_metadata(r"\label{safe}\addcontentsline{toc}{section}{");
        assert_eq!(broken.label.map(|l| l.0), Some("safe"));
        assert_eq!(broken.contents, None);
    }
}
