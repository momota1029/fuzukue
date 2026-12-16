//! Small static scanner. Never expand macros or follow TeX inputs.
use super::*;
use anyhow::bail;
use serde_json::json;

pub fn from_beamer(input: &str) -> Result<Deck> {
    from_beamer_with_resolver(input, |_| Ok(None))
}

/// Only simple relative PNG/JPEG names reach this callback. Callers should
/// resolve against an explicit asset map and bound reads before allocating.
pub fn from_beamer_with_resolver(
    input: &str,
    mut resolve: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
) -> Result<Deck> {
    if let Some(deck) = write::snapshot(input)? {
        return Ok(deck);
    }
    ensure!(input.len() <= 4 * 1024 * 1024, "Beamer input exceeds 4 MiB");
    let clean = comments(input);
    let clean = redact_paths(&clean);
    let mut rest: &str = &clean;
    let mut deck = Deck::new("");
    let mut section = String::new();
    let mut pending = String::new();
    let mut count = 0;
    let mut image_bytes = 0;
    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let start = rest;
        let cmd = command(&mut rest);
        let mut frame = false;
        match cmd {
            "title" | "section" | "subsection" | "author" | "date" | "subtitle" => {
                optional(&mut rest)?;
                let value = arg(&mut rest)?;
                ensure!(value.len() <= 4096, "heading too long");
                let heading = plain(value);
                match cmd {
                    "title" => deck.title = heading,
                    "section" | "subsection" => section = heading,
                    _ => {
                        deck.extra.insert(cmd.to_string(), json!(heading));
                    }
                }
                if unsupported(value) {
                    keep(&mut pending, start, rest);
                }
            }
            "documentclass" | "usepackage" | "usetheme" | "usecolortheme" => {
                optional(&mut rest)?;
                arg(&mut rest)?;
            }
            "begin" => {
                let env = arg(&mut rest)?;
                if env == "frame" {
                    frame = true;
                } else if env != "document" {
                    keep(&mut pending, start, rest);
                }
            }
            "end" => {
                if arg(&mut rest)? != "document" {
                    keep(&mut pending, start, rest);
                }
            }
            "frame" => frame = true,
            "note" if !deck.slides.is_empty() => {
                note(&mut rest, deck.slides.last_mut().unwrap())?;
            }
            "" => {
                line(&mut rest);
                keep(&mut pending, start, rest);
            }
            _ => {
                arguments(&mut rest)?;
                keep(&mut pending, start, rest);
            }
        }
        if !frame {
            continue;
        }
        ensure!(deck.slides.len() < MAX_SLIDES, "too many Beamer frames");
        optional(&mut rest)?;
        let mut slide = Slide::new(format!("s{}", deck.slides.len() + 1), "");
        if !section.is_empty() {
            slide.extra.insert("section".into(), json!(section));
        }
        let body = if cmd == "frame" {
            arg(&mut rest)?
        } else {
            if let Some(title) = group(&mut rest, '{', '}')? {
                slide.title = plain(title);
                if unsupported(title) {
                    pending.push_str(title);
                    pending.push('\n');
                }
            }
            until(&mut rest, r"\end{frame}")?
        };
        let mut reader = Frame {
            slide: &mut slide,
            line: Line::default(),
            source: String::new(),
            count: &mut count,
            image_bytes: &mut image_bytes,
            resolve: &mut resolve,
        };
        if !pending.trim().is_empty() {
            reader.raw(&pending)?;
            pending.clear();
        }
        reader.read(body, &deck.title)?;
        if slide.title.is_empty() {
            slide.title = section.clone();
        }
        if !slide.title.is_empty() && !slide.items.iter().any(|i| i.text == slide.title) {
            let mut heading = Item::new("heading", "text", [32., 12., 896., 54.]);
            heading.text = slide.title.clone();
            heading.bold = true;
            heading.font_size = 30.;
            slide.items.insert(0, heading);
        }
        layout(&mut slide);
        deck.slides.push(slide);
    }
    let last = deck.slides.last_mut().context("no Beamer frame found")?;
    if !pending.trim().is_empty() {
        Frame {
            slide: last,
            line: Line::default(),
            source: String::new(),
            count: &mut count,
            image_bytes: &mut image_bytes,
            resolve: &mut resolve,
        }
        .raw(&pending)?;
        layout(last);
    }
    to_json(&deck)?;
    Ok(deck)
}

fn comments(input: &str) -> String {
    let mut out = String::new();
    for row in input.lines() {
        let mut escaped = false;
        let mut end = row.len();
        for (i, c) in row.char_indices() {
            if !escaped && c == '%' {
                let comment = row[i + 1..].trim();
                if comment.starts_with("slide-id:") || comment.starts_with("source:") {
                    out.push_str(&row[..i]);
                    out.push('\n');
                    out.push('%');
                    // Sanitize before parsing, even for comments inside raw blocks.
                    let (key, value) = comment.split_once(':').unwrap();
                    out.push_str(key);
                    out.push(':');
                    out.push_str(&attribution(value));
                    end = 0;
                } else {
                    end = i;
                }
                break;
            }
            escaped = c == '\\' && !escaped;
        }
        out.push_str(&row[..end]);
        out.push('\n');
    }
    out
}

// Redact literal absolute file arguments even inside notes and unsupported
// environments. Never turn a redacted filename into a resolvable asset.
fn redact_paths(text: &str) -> std::borrow::Cow<'_, str> {
    static LOCAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?m)(^|[\s{="'(,\[])"#,
            r#"(?:(?:[A-Za-z]:[/\\]|~\\|\\\\[^\\/\s{}]+\\)[^\s{}"'<>,\[\]$]+"#,
            r#"|(?:/|~/|file:/+)[^\s{}"'<>,\[\]$\\]+)"#
        ))
        .unwrap()
    });
    LOCAL.replace_all(text, |caps: &regex::Captures<'_>| {
        let prefix = &caps[1];
        let path = &caps[0][prefix.len()..];
        // A single denominator after whitespace is ordinary math.
        if prefix.trim().is_empty()
            && path
                .strip_prefix('/')
                .is_some_and(|s| !s.contains(['/', '.', '\\']))
        {
            caps[0].to_owned()
        } else {
            format!("{prefix}[外部パス省略]")
        }
    })
}

// Keep escaped punctuation in the same editable run as the surrounding text.
fn body_text(s: &mut &str) -> String {
    let mut text = String::new();
    loop {
        let end = s.find(['\\', '$', '%', '\n']).unwrap_or(s.len());
        text.push_str(&s[..end]);
        *s = &s[end..];
        let Some(c) = s.strip_prefix('\\').and_then(|tail| tail.chars().next()) else {
            break;
        };
        if !"%&#_{}$".contains(c) {
            break;
        }
        text.push(c);
        *s = &s[2..];
    }
    text
}

fn note(s: &mut &str, slide: &mut Slide) -> Result<()> {
    optional(s)?;
    let value = arg(s)?;
    if !slide.notes.is_empty() {
        slide.notes.push('\n');
    }
    slide.notes.push_str(value);
    Ok(())
}

fn keep(out: &mut String, start: &str, rest: &str) {
    out.push_str(&start[..start.len() - rest.len()]);
    out.push('\n');
}
fn line<'a>(s: &mut &'a str) -> &'a str {
    let (head, tail) = s.split_once('\n').unwrap_or((s, ""));
    *s = tail;
    head
}
fn until<'a>(s: &mut &'a str, delimiter: &str) -> Result<&'a str> {
    let (head, tail) = s
        .split_once(delimiter)
        .context("unclosed Beamer environment or math")?;
    *s = tail;
    Ok(head)
}
fn command<'a>(s: &mut &'a str) -> &'a str {
    let Some(after) = s.strip_prefix('\\') else {
        return "";
    };
    let mut n = after.bytes().take_while(u8::is_ascii_alphabetic).count();
    if n == 0 {
        n = after.chars().next().map_or(0, char::len_utf8);
    }
    *s = &after[n..];
    &after[..n]
}
fn group<'a>(s: &mut &'a str, open: char, close: char) -> Result<Option<&'a str>> {
    let Some(after) = s.trim_start().strip_prefix(open) else {
        return Ok(None);
    };
    let mut escaped = false;
    let mut depth = 1;
    for (pos, c) in after.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
        }
        if c == open {
            depth += 1;
            ensure!(depth <= 64, "TeX nesting exceeds 64");
        }
        if c == close {
            depth -= 1;
            if depth == 0 {
                *s = &after[pos + close.len_utf8()..];
                return Ok(Some(&after[..pos]));
            }
        }
    }
    bail!("unclosed TeX argument")
}
fn arg<'a>(s: &mut &'a str) -> Result<&'a str> {
    group(s, '{', '}')?.context("missing TeX argument")
}
fn optional(s: &mut &str) -> Result<()> {
    group(s, '<', '>')?;
    group(s, '[', ']')?;
    Ok(())
}
fn arguments(s: &mut &str) -> Result<()> {
    if let Some(rest) = s.strip_prefix('*') {
        *s = rest;
    }
    loop {
        let before = s.len();
        optional(s)?;
        group(s, '{', '}')?;
        if before == s.len() {
            return Ok(());
        }
    }
}
fn plain(text: &str) -> String {
    static SIMPLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\(textbf|textit|emph|underline|textrm|textsf|texttt)\{([^{}]*)\}").unwrap()
    });
    let mut s = text.trim().to_string();
    for _ in 0..8 {
        if !SIMPLE.is_match(&s) {
            break;
        }
        s = SIMPLE.replace_all(&s, "$2").into_owned();
    }
    for c in ['%', '&', '_', '#', '$', '{', '}'] {
        s = s.replace(&format!("\\{c}"), &c.to_string());
    }
    s.replace(r"\\", "\n")
}
fn unsupported(s: &str) -> bool {
    plain(s).contains('\\')
}

fn relative(path: &str) -> bool {
    path.len() <= 512
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with(['.', ' '])
                && part
                    .chars()
                    .all(|c| c.is_alphanumeric() || " -_.".contains(c))
        })
        && path.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpeg" | "jpg")
        })
}

fn attribution(comment: &str) -> String {
    // Harness card paths may be absolute. Retain the ID, pin and line locator.
    let text = comment.split("; card:").next().unwrap().trim();
    if text.starts_with("http://") || text.starts_with("https://") {
        return text.into();
    }
    if text.starts_with(['/', '\\', '~']) || text.contains(":\\") || text.contains(":/") {
        return text.rsplit(['/', '\\']).next().unwrap_or("").into();
    }
    text.to_string()
}

type Resolver<'a> = dyn FnMut(&str) -> Result<Option<Vec<u8>>> + 'a;
struct Frame<'a> {
    slide: &'a mut Slide,
    line: Line,
    source: String,
    count: &'a mut usize,
    image_bytes: &'a mut usize,
    resolve: &'a mut Resolver<'a>,
}
impl Frame<'_> {
    fn add(&mut self, kind: &str, text: &str) -> Result<&mut Item> {
        self.push(kind, text, false)
    }
    fn inline(&mut self, kind: &str, text: &str) -> Result<&mut Item> {
        self.push(kind, text, true)
    }
    fn push(&mut self, kind: &str, text: &str, inline: bool) -> Result<&mut Item> {
        *self.count += 1;
        ensure!(
            *self.count <= MAX_ITEMS && self.slide.items.len() < 1024,
            "too many Beamer items"
        );
        ensure!(
            text.len() <= MAX_TEXT && self.source.len() <= 2048,
            "Beamer text or attribution too long"
        );
        let mut item = Item::new(
            format!("i{}", self.slide.items.len() + 1),
            kind,
            [MARGIN, 0., BODY_WIDTH, 1.],
        );
        item.text = text.into();
        item.source = self.source.clone();
        if inline && !text.contains('\n') && (kind != "math" || write::math(text)) {
            self.line.place(&mut item);
        } else {
            self.line = Line::default();
        }
        self.slide.items.push(item);
        Ok(self.slide.items.last_mut().unwrap())
    }
    fn inline_math(&mut self, bullet: &mut String, text: &str) -> Result<()> {
        if !bullet.is_empty() {
            self.inline("text", bullet.trim_end())?;
            self.line.space = bullet.ends_with(' ');
            bullet.clear();
        }
        self.inline("math", text)?;
        Ok(())
    }
    fn raw(&mut self, text: &str) -> Result<()> {
        let item = self.add("raw", text)?;
        item.color = "#9E3518".into();
        item.extra
            .insert("warning".into(), json!("未変換の TeX（実行しない）"));
        Ok(())
    }
    fn image(&mut self, path: &str, original: &str) -> Result<()> {
        if !relative(path) {
            return self.raw(if path.contains(['/', '\\', ':']) {
                r"\includegraphics{[外部パス省略]}"
            } else {
                original
            });
        }
        let bytes = (self.resolve)(path)?;
        let src = if let Some(bytes) = bytes {
            ensure!(bytes.len() <= MAX_IMAGE, "image exceeds 8 MiB");
            *self.image_bytes += bytes.len();
            ensure!(
                *self.image_bytes <= 20 * 1024 * 1024,
                "resolved images exceed 20 MiB"
            );
            assets::embed(&bytes)?
        } else {
            String::new()
        };
        let item = self.add("image", path)?;
        item.extra.insert("tex".into(), json!(original));
        if src.is_empty() {
            item.extra.insert("warning".into(), json!("画像未添付"));
            item.text = format!("画像未添付　{path}");
        }
        item.src = src;
        Ok(())
    }
    fn read(&mut self, mut s: &str, title: &str) -> Result<()> {
        let mut lists: Vec<Option<usize>> = Vec::new();
        let mut bullet = String::new();
        while !s.is_empty() {
            let trimmed = s.trim_start();
            let space = &s[..s.len() - trimmed.len()];
            if space.matches('\n').count() >= 2 {
                self.line = Line::default();
            } else if !space.is_empty() {
                self.line.space = true;
            }
            s = trimmed;
            if s.is_empty() {
                break;
            }
            let start = s;
            if s.starts_with('%') {
                self.line = Line::default();
                let comment = &line(&mut s)[1..];
                if let Some(id) = comment.strip_prefix("slide-id:") {
                    self.source = id.to_owned();
                }
                if let Some(source) = comment.strip_prefix("source:") {
                    if !self.source.is_empty() {
                        self.source.push_str(" · ");
                    }
                    self.source.push_str(source);
                }
                continue;
            }
            if s.starts_with('$') {
                let delimiter = if s.starts_with("$$") { "$$" } else { "$" };
                s = &s[delimiter.len()..];
                let math = until(&mut s, delimiter)?;
                if delimiter == "$" {
                    self.inline_math(&mut bullet, math)?;
                } else {
                    self.add("math", math)?;
                }
                continue;
            }
            let text = body_text(&mut s);
            if !text.is_empty() {
                self.inline("text", &format!("{bullet}{}", text.trim()))?;
                self.line.space = text.ends_with(char::is_whitespace);
                bullet.clear();
                continue;
            }
            let cmd = command(&mut s);
            match cmd {
                "titlepage" => {
                    self.slide.title = title.into();
                    let item = self.add("text", title)?;
                    item.bold = true;
                    item.align = "center".into();
                    item.font_size = 36.;
                }
                "frametitle" | "framesubtitle" | "section" | "subsection" | "paragraph" => {
                    self.line = Line::default();
                    optional(&mut s)?;
                    let text = arg(&mut s)?;
                    if unsupported(text) {
                        self.raw(&start[..start.len() - s.len()])?;
                    }
                    if cmd == "frametitle" {
                        self.slide.title = plain(text);
                    } else {
                        let item = self.add("text", &plain(text))?;
                        item.bold = true;
                        item.font_size = 26.;
                    }
                }
                "note" => note(&mut s, self.slide)?,
                "begin" => {
                    self.line = Line::default();
                    let env = arg(&mut s)?;
                    match env {
                        "itemize" | "enumerate" | "description" => {
                            ensure!(lists.len() < 32, "list nesting exceeds 32");
                            lists.push((env == "enumerate").then_some(0));
                        }
                        "center" | "figure" | "flushleft" | "flushright" => (),
                        "block" | "alertblock" | "exampleblock" => {
                            self.add("text", &plain(arg(&mut s)?))?.bold = true;
                        }
                        _ => {
                            let body = until(&mut s, &format!("\\end{{{env}}}"))?;
                            if matches!(
                                env,
                                "equation" | "equation*" | "displaymath" | "align" | "align*"
                            ) {
                                self.add("math", body)?;
                            } else {
                                self.raw(&start[..start.len() - s.len()])?;
                            }
                        }
                    }
                }
                "end" => {
                    self.line = Line::default();
                    if matches!(arg(&mut s)?, "itemize" | "enumerate" | "description") {
                        bullet.clear();
                        lists.pop();
                    }
                }
                "item" => {
                    self.line = Line::default();
                    group(&mut s, '<', '>')?;
                    bullet = if let Some(label) = group(&mut s, '[', ']')? {
                        format!("{label} ")
                    } else if let Some(Some(n)) = lists.last_mut() {
                        *n += 1;
                        format!("{n}. ")
                    } else {
                        "・".into()
                    };
                }
                "includegraphics" => {
                    optional(&mut s)?;
                    let path = arg(&mut s)?;
                    self.image(path, &start[..start.len() - s.len()])?;
                }
                "href" | "url" => {
                    let url = arg(&mut s)?;
                    let label = if cmd == "href" { arg(&mut s)? } else { url };
                    let link = plain(url);
                    if valid_link(&link) && !unsupported(label) {
                        self.inline("text", &format!("{bullet}{}", plain(label)))?
                            .link = link;
                    } else {
                        self.raw(&start[..start.len() - s.len()])?;
                    }
                    bullet.clear();
                }
                "textbf" | "emph" | "textit" | "underline" | "texttt" | "textrm" | "textsf"
                | "alert" | "textcolor" | "caption" => {
                    let color = if cmd == "textcolor" { arg(&mut s)? } else { "" };
                    let label = arg(&mut s)?;
                    if unsupported(label) {
                        self.raw(&start[..start.len() - s.len()])?;
                    } else {
                        let text = format!("{bullet}{}", plain(label));
                        let item = if cmd == "caption" {
                            self.add("text", &text)?
                        } else {
                            self.inline("text", &text)?
                        };
                        item.bold = matches!(cmd, "textbf" | "alert") || label.contains(r"\textbf");
                        item.extra.insert("format".into(), json!(cmd));
                        if matches!(cmd, "alert") || color == "red" {
                            item.color = "#CC2222".into();
                        }
                        if color == "blue" {
                            item.color = "#174CB4".into();
                        }
                    }
                    bullet.clear();
                }
                "(" => self.inline_math(&mut bullet, until(&mut s, r"\)")?)?,
                "[" => {
                    self.add("math", until(&mut s, r"\]")?)?;
                }
                "\\" | "par" | "centering" | "pause" | "smallskip" | "medskip" | "bigskip" => {
                    self.line = Line::default();
                }
                _ => {
                    arguments(&mut s)?;
                    self.raw(&start[..start.len() - s.len()])?;
                }
            }
        }
        Ok(())
    }
}

const MARGIN: f64 = 32.;
const BODY_WIDTH: f64 = WIDTH - 2. * MARGIN;

// Only inline runs advance this cursor. A block, a new list item or a hard
// break resets it. No parser state is stored in the editable document.
#[derive(Default)]
struct Line {
    right: f64,
    space: bool,
}

impl Line {
    fn place(&mut self, item: &mut Item) {
        let em = item.font_size;
        let gap = if self.space { 0.3 * em } else { 0. };
        item.w = (run_width(&item.text, item.kind == "math") * em).min(BODY_WIDTH);
        if self.right > 0. && self.right + gap + item.w <= WIDTH - MARGIN {
            item.x = self.right + gap;
        }
        self.right = item.x + item.w;
        self.space = false;
    }
}

// Approximate em widths without loading fonts or expanding TeX. Count a math
// control word once, leave room for operator glue and use smaller scripts.
fn run_width(text: &str, math: bool) -> f64 {
    let mut chars = text.chars().peekable();
    let mut width = 0.15;
    let mut script = false;
    while let Some(c) = chars.next() {
        let advance = match c {
            '\\' if math => {
                while chars.peek().is_some_and(char::is_ascii_alphabetic) {
                    chars.next();
                }
                0.9
            }
            '_' | '^' if math => {
                script = true;
                continue;
            }
            '{' | '}' | ' ' if math => continue,
            '=' | '<' | '>' | '+' | '-' if math => 1.35,
            ' ' | '.' | ',' | ':' | ';' | 'i' | 'l' | '!' => 0.33,
            'm' | 'w' | 'M' | 'W' => 0.95,
            _ if c.is_ascii_uppercase() => 0.78,
            _ if c.is_ascii() => 0.6,
            _ => 1.,
        };
        width += if script { 0.75 * advance } else { advance };
        script = false;
    }
    width
}

fn layout(slide: &mut Slide) {
    let first = usize::from(slide.items.first().is_some_and(|i| i.id == "heading"));
    let top = if first == 0 { 24. } else { 74. };
    let body = &mut slide.items[first..];
    let rows = body.iter().filter(|i| i.x == MARGIN).count();
    let row = (HEIGHT - top - 18.) / rows.max(1) as f64;
    let mut y = top;
    let mut height = 0.;
    for item in body {
        if item.x == MARGIN {
            y += height;
            height = if item.w == BODY_WIDTH || item.kind == "image" {
                row
            } else {
                row.min(2. * item.font_size)
            };
        }
        item.y = y;
        item.h = height * 0.95;
        if item.kind == "image" {
            item.w = item.h.min(BODY_WIDTH);
        }
        item.font_size = item.font_size.min((row * 0.7).max(1.));
    }
}
