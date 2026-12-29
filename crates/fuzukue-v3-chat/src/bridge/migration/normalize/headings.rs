//! Keep the heading format of small \@startsection wrappers in one
//! declaration. A bookmark inside the title supplies the destination and
//! outline level, independently of the class's numbered headings.
use super::*;

fn ex(raw: &str) -> Option<f64> {
    let v = raw.trim().strip_suffix("ex")?.trim().parse().ok()?;
    (0.0..=24.).contains(&v).then_some(v)
}

fn declaration(
    name: &str,
    args: [&str; 6],
    reservation: Option<(&str, bool, &str)>,
) -> Option<String> {
    let [_, level, indent, above, below, face] = args;
    if level.trim() != "#1" || !matches!(indent.trim(), r"\z@" | "0pt" | "0em") {
        return None;
    }
    let face = face.split_whitespace().collect::<String>();
    let large = match face.as_str() {
        r"\normalfont\normalsize\bfseries" | r"\normalfont\bfseries" => false,
        r"\normalfont\large\bfseries" => true,
        _ => return None,
    };
    let mut opts = vec![];
    if large {
        opts.push("large=true".to_owned());
    }
    let (above, shrink) = above
        .split_once("minus")
        .map_or((above, None), |(s, n)| (s, Some(n)));
    let (above, stretch) = above
        .split_once("plus")
        .map_or((above, None), |(s, n)| (s, Some(n)));
    for (key, value) in [
        ("above", Some(above)),
        ("below", Some(below)),
        ("stretch", stretch),
        ("shrink", shrink),
    ] {
        if let Some(v) = value {
            opts.push(format!("{key}={}", jsclasses::decimal(ex(v)?)));
        }
    }
    if let Some((cmd, star, size)) = reservation {
        if cmd != "needspace" || star {
            return None;
        }
        opts.push(format!("keep={}", line_count(size)?));
    }
    opts.push(format!("\"{name}\""));
    Some(format!("heading_style({})", opts.join(", ")))
}

fn line_count(size: &str) -> Option<u16> {
    match size.trim().strip_suffix(r"\baselineskip")?.trim() {
        "" => Some(1),
        n => n.parse().ok().filter(|n| (1..=1024).contains(n)),
    }
}

fn page_extent(size: &str) -> Option<(&'static str, f64)> {
    let size = size.trim();
    if let Some(n) = size.strip_suffix(r"\baselineskip") {
        let n: f64 = match n.trim() {
            "" | "+" => 1.,
            "-" => -1.,
            v => v.parse().ok()?,
        };
        return (n.abs() <= 1024.).then_some(("lines", n));
    }
    // Font-relative units and computed lengths cannot be replaced by
    // absolute points without knowing the current font or registers.
    if size.ends_with("ex") {
        return None;
    }
    let pt = layout::points(size)? * 72.27 / 72.;
    (pt.abs() <= 8191.).then_some(("points", pt))
}

fn reservation(prefix: &str) -> Option<(&str, bool, &str)> {
    let (cmd, tail) = [r"\needspace", r"\Needspace"]
        .into_iter()
        .find_map(|name| prefix.split_once(name).map(|(_, t)| (&name[1..], t)))?;
    let (size, _) = group(tail.trim_start_matches('*'))?;
    Some((cmd, tail.starts_with('*'), size))
}

impl Document {
    fn bookmark_level(&self, rank: &str) -> Option<i8> {
        let expanded = self.expanded_key(rank.trim());
        expanded
            .as_deref()
            .unwrap_or(rank.trim())
            .parse::<i8>()
            .ok()
            .filter(|n| (-1..=8).contains(n))
    }

    fn bookmark_text(mark: &str) -> Option<String> {
        let short = mark.trim();
        (!short.is_empty() && !short.contains(['\\', '{', '}', '$', '\n', '\r', '\t']))
            .then(|| verbatim::quoted(short, false))
    }

    pub(super) fn standalone_bookmark<'s>(&self, tail: &'s str) -> Option<(String, &'s str)> {
        let (rank, mark, rest) = layout::pdf_bookmark(tail)?;
        let title = Self::bookmark_text(mark)?;
        let level = self.bookmark_level(rank)?;
        let prefix = match level {
            0 => String::new(),
            -1 => "level = -1, ".into(),
            n => format!("level={n}, "),
        };
        Some((format!(r#"\bookmark({prefix}"{title}")"#), rest))
    }

    pub(super) fn bookmark_option(&self, rank: &str, mark: &str, title: &str) -> Option<String> {
        if self.layout.js.is_none() || self.slides {
            return None;
        }
        let level = self.bookmark_level(rank).filter(|n| *n >= 0)?;
        let mut args = format!("bookmark={level}");
        if mark.trim() != title.trim() {
            if let Some(short) = Self::bookmark_text(mark) {
                args.push_str(&format!(r#", bookmark_title="{short}""#));
            }
        }
        Some(args)
    }

    pub(super) fn trailing_bookmark<'s>(
        &self,
        tail: &'s str,
        title: &str,
    ) -> Option<(String, &'s str)> {
        let tail = tail.trim_start();
        let tail = tail
            .strip_prefix(r"\phantomsection")
            .unwrap_or(tail)
            .trim_start();
        let (rank, mark, end) = layout::pdf_bookmark(tail.strip_prefix(r"\pdfbookmark")?)?;
        Some((self.bookmark_option(rank, mark, title)?, end))
    }

    pub(super) fn adjust_page(&mut self, starred: bool, size: &str) {
        if let Some((unit, value)) = page_extent(size).filter(|_| !self.slides) {
            let mode = if starred { "compact=true, " } else { "" };
            let n = jsclasses::decimal(value);
            self.paragraph();
            self.emit(format!(r"\enlarge_page({mode}{unit}={n})"));
            self.paragraph();
        } else {
            self.notes.insert("ページの高さ指定を確認".into());
        }
    }

    pub(super) fn reserve_lines(&mut self, cmd: &str, starred: bool, size: &str) {
        if let Some(lines) = line_count(size).filter(|_| !self.slides) {
            let mode = match (cmd, starred) {
                ("Needspace", true) => "fill=true, ",
                ("Needspace", false) => "exact=true, ",
                _ => "",
            };
            self.paragraph();
            self.emit(format!(r"\need_lines({mode}{lines})"));
            self.paragraph();
        } else {
            self.notes
                .insert("改ページ位置を本文の高さに合わせて再計算".into());
        }
    }

    fn heading_definition(
        &mut self,
        cmd: &str,
        fields: [&str; 6],
        keep: Option<(&str, bool, &str)>,
    ) -> Option<String> {
        if self.layout.js.is_none() || self.slides {
            return None;
        }
        let raw = fields[0].trim();
        let familiar = (3..=38).contains(&raw.len())
            && raw.starts_with(|ch: char| ch.is_ascii_lowercase())
            && raw.bytes().all(|b| b.is_ascii_alphabetic())
            && [
                "unit", "part", "heading", "head", "topic", "title", "section",
            ]
            .iter()
            .any(|end| raw.ends_with(end))
            && !matches!(
                raw,
                "part" | "heading" | "title" | "section" | "subsection" | "subsubsection" | "head"
            );
        let generated = raw.strip_prefix("localHeading").is_some_and(|suffix| {
            suffix.len() <= 10 && suffix.bytes().all(|b| b.is_ascii_uppercase())
        });
        let base = if familiar || generated {
            raw
        } else {
            "localHeading"
        };
        // TeX control words consist of letters. Keep independently scoped
        // definitions separate on re-export, including in split documents.
        let used =
            self.local_styles.len() + self.stacks.len() + self.aliases.len() + self.macros.len();
        for mut n in 0..=used {
            let mut name = base.to_string();
            while n > 0 {
                n -= 1;
                name.insert(base.len(), char::from(b'A' + (n % 26) as u8));
                n /= 26;
            }
            let style = declaration(&name, fields, keep)?;
            if self
                .local_styles
                .get(&name)
                .is_some_and(|old| old != &style)
                || self.stacks.values().any(|old| old == &name)
                || self.aliases.contains_key(&name)
                || name != cmd && self.macros.contains_key(&name)
            {
                continue;
            }
            self.local_styles.insert(name.clone(), style);
            return Some(name);
        }
        None
    }

    pub(super) fn local_heading<'s>(
        &mut self,
        cmd: &str,
        body: &str,
        args: &[&str],
        mut rest: &'s str,
        depth: usize,
    ) -> Result<Option<&'s str>> {
        let Some((prefix, mut t)) = body.split_once(r"\@startsection") else {
            return Ok(None);
        };
        let mut fields = [""; 6];
        for field in &mut fields {
            let Some((value, tail)) = group(t) else {
                return Ok(None);
            };
            *field = value;
            t = tail;
        }
        let Some((title, after)) = t.trim_start().strip_prefix('*').and_then(group) else {
            return Ok(None);
        };
        let (label, visible) = if let [_, text] = args {
            // An exported heading takes the outline depth and title.
            // An editor may have changed either one and moved the label.
            let after = after.split_whitespace().collect::<String>();
            if title.trim() != "#2"
                || after != r"\bookmark[level=#1,depth=8,dest=\@currentHref]{#2}"
            {
                return Ok(None);
            }
            let label = crossrefs::adjacent_label(rest).map(|(label, end)| {
                rest = end;
                self.expanded_key(label).unwrap_or_else(|| label.to_owned())
            });
            (label, *text)
        } else if let [_, _, text] = args {
            let Some((key, tail)) = command(title.trim()) else {
                return Ok(None);
            };
            let Some((3, bookmark)) = self.macros.get(key) else {
                return Ok(None);
            };
            if !bookmark.contains(r"\bookmark") || !tail.trim_end().ends_with("#3") {
                return Ok(None);
            }
            let label = bookmark
                .split_once(r"\label")
                .and_then(|(_, t)| group(t))
                .and_then(|(s, _)| environments::substitute(s, args));
            (label, *text)
        } else {
            return Ok(None);
        };
        let keep = reservation(prefix);
        self.paragraph();
        let level = args[0]
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|n| (1..=8).contains(n));
        if let Some((level, name)) =
            level.and_then(|n| self.heading_definition(cmd, fields, keep).map(|s| (n, s)))
        {
            let key = label
                .and_then(|key| self.register_target(&key, false))
                .map(|key| format!(r#", ref="{key}""#))
                .unwrap_or_default();
            self.emit(format!("\\{name}(level={level}{key})["));
        } else {
            if let Some((cmd, star, size)) = keep {
                self.reserve_lines(cmd, star, size);
            }
            if let Some(label) = label {
                self.page_anchor(&label);
            }
            self.paragraph();
            let name = match args[0].trim() {
                "0" | "1" => "section",
                "2" => "subsection",
                _ => "subsubsection",
            };
            self.emit(format!("\\{name}_title["));
        }
        self.render_title(visible, depth + 1)?;
        self.emit("]");
        self.paragraph();
        Ok(Some(rest))
    }
}
