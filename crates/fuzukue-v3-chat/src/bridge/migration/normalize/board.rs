//! Import a fixed-coordinate picture one object at a time. Interpret only
//! literal dimensions and text. No TeX package code is executed.
use super::{command, environments, group, layout, strip_comments, verbatim::quoted, Document};
use std::fmt::Write;

fn number(s: &str) -> Option<f64> {
    let s = s.trim();
    let n = if let Some(("fpeval", tail)) = command(s) {
        let (expr, after) = group(tail)?;
        if !after.trim().is_empty() {
            return None;
        }
        expression(expr)?
    } else {
        s.parse::<f64>().ok()?
    };
    (n.is_finite() && n.abs() <= 1_000_000.).then_some(n)
}

// Small arithmetic used by the package for centred captions, e.g.
// y + h/2 - 32. Deliberately exclude macro calls and nested evaluation.
fn expression(s: &str) -> Option<f64> {
    if s.len() > 192 {
        return None;
    }
    let mut s = s.trim();
    let mut op = '+';
    let (mut sum, mut product) = (0., 0.);
    loop {
        let end = s
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(s.len());
        let value = s[..end].parse::<f64>().ok()?;
        match op {
            '+' | '-' => {
                sum += product;
                product = if op == '+' { value } else { -value };
            }
            '*' => product *= value,
            '/' if value != 0. => product /= value,
            _ => return None,
        }
        s = s[end..].trim_start();
        if s.is_empty() {
            return Some(sum + product);
        }
        op = s.chars().next()?;
        s = s[op.len_utf8()..].trim_start();
    }
}

fn decimal(n: f64) -> String {
    let s = format!("{n:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.to_owned()
    }
}

fn ink(s: &str) -> Option<String> {
    let hex = s.trim();
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let color = u32::from_str_radix(hex, 16).ok()?;
    Some(format!(
        "ink({}, {}, {})",
        color >> 16,
        (color >> 8) & 255,
        color & 255
    ))
}

fn literal(text: &str) -> String {
    // Keep unambiguous prose editable in place, quoting only markup.
    if text.is_empty()
        || text.contains([
            '\\', '$', '[', ']', '{', '}', '*', '%', '~', '\u{60}', '_', '<', '>', '|',
        ])
        || text.contains("//")
        || text.contains("/*")
        || text.starts_with(['#', '-', '+', '/'])
    {
        format!(r#"\chars("{}")"#, quoted(text, false))
    } else {
        text.to_owned()
    }
}

fn words(mut s: &str, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let mut out = String::new();
    while !s.is_empty() {
        if let Some((cmd, t)) = command(s) {
            match cmd {
                "textsubscript" => {
                    let (digits, tail) = group(t)?;
                    for b in digits.bytes() {
                        if !b.is_ascii_digit() {
                            return None;
                        }
                        out.push(char::from_u32(0x2080 + u32::from(b - b'0'))?);
                    }
                    s = tail;
                }
                "textbf" | "emph" | "textit" => {
                    let (text, tail) = group(t)?;
                    let style = if cmd == "textbf" { "strong" } else { "emph" };
                    write!(out, r"\{style}[{}]", words(text, depth + 1)?).ok()?;
                    s = tail;
                }
                "quad" => {
                    out.push('\u{2003}');
                    s = t.trim_start();
                }
                "#" | "%" | "&" | "_" | "$" | "{" | "}" | " " => {
                    out.push_str(&literal(cmd));
                    s = t;
                }
                _ => return None,
            }
        } else {
            let end = s.find('\\').unwrap_or(s.len());
            if s[..end].contains(['{', '}', '$']) {
                return None;
            }
            out.push_str(&literal(&s[..end].replace('~', "\u{a0}")));
            s = &s[end..];
        }
    }
    Some(out)
}

fn label(text: &str) -> Option<(bool, String)> {
    let normal = text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
    let text = normal.as_str();
    if let Some(("textbf", t)) = command(text) {
        if let Some((v, tail)) = group(t) {
            if tail.trim().is_empty() {
                return Some((true, words(v, 0)?));
            }
        }
    }
    Some((false, words(text, 0)?))
}

// The last complete assignment in the opening code wins. A reference
// to gdpage elsewhere does not change the environment's unit.
fn unit(mut text: &str) -> Option<f64> {
    let mut value = None;
    while let Some((_, after)) = text.split_once(r"\setlength") {
        let (key, t) = group(after)?;
        let (v, t) = group(t)?;
        if key.trim() == r"\unitlength" {
            let mm = layout::points(v.trim())? * 25.4 / 72.;
            value = (0.0001..=20.).contains(&mm).then_some(mm);
        }
        text = t;
    }
    value
}

struct Page {
    mm: f64,
}
impl Page {
    fn length(&self, v: f64) -> String {
        decimal(self.mm * v)
    }
    fn area(&self, [x, y, w, h]: [f64; 4]) -> String {
        format!(
            "{}, {}, {}, {}",
            self.length(x),
            self.length(y),
            self.length(w),
            self.length(h)
        )
    }
    fn objects(&self, body: &str) -> Option<String> {
        let mut s = body.trim();
        let mut output = Vec::new();
        while !s.is_empty() {
            if output.len() >= 32 {
                return None;
            }
            let (cmd, mut rest) = command(s)?;
            let count = match cmd {
                "GDtext" => 7,
                "GDrect" => 5,
                _ => return None,
            };
            let mut args = vec![];
            for _ in 0..count {
                let (a, t) = group(rest)?;
                args.push(a);
                rest = t;
            }
            output.push(self.shape(cmd, &args)?);
            s = rest.trim_start();
        }
        (!output.is_empty()).then(|| output.join("\n\n"))
    }
    fn shape(&self, cmd: &str, args: &[&str]) -> Option<String> {
        let x = number(args[0])?;
        let y = number(args[1])?;
        let w = number(args[2])?;
        if x < 0. || y < 0. || w <= 0. {
            return None;
        }
        match cmd {
            "GDtext" => self.text(
                [x, y, w, number(args[4])?],
                args[3],
                args[5],
                label(args[6])?,
            ),
            "GDrect" => self.rect([x, y, w, number(args[3])?], args[4]),
            _ => None,
        }
    }
    fn rect(&self, area: [f64; 4], color: &str) -> Option<String> {
        if area[3] <= 0. {
            return None;
        }
        Some(format!(r"\rect_at({}, {})", self.area(area), ink(color)?))
    }
    fn text(
        &self,
        [x, y, w, size]: [f64; 4],
        align: &str,
        color: &str,
        (bold, body): (bool, String),
    ) -> Option<String> {
        let side = match align.trim() {
            "l" => "",
            "c" => r#"align = "center", "#,
            "r" => r#"align = "right", "#,
            _ => return None,
        };
        let weight = if bold { "bold = true, " } else { "" };
        let pt = self.mm * size * 72.27 / 25.4;
        if !(1.0..=72.0).contains(&pt) {
            return None;
        }
        Some(format!(
            r"\text_box({side}{weight}{}, {}, {}, {}, {})[{body}]",
            self.length(x),
            self.length(y),
            self.length(w),
            self.length(size),
            ink(color)?
        ))
    }
}

impl Document {
    fn board_object(&mut self, page: &Page, cmd: &str, args: &[&str]) -> Option<String> {
        if matches!(cmd, "GDtext" | "GDrect") {
            return page.shape(cmd, args);
        }
        let x = number(args[0])?;
        let y = number(args[1])?;
        let w = number(args[2])?;
        if x < 0. || y < 0. || w <= 0. {
            return None;
        }
        let h = number(args[3])?;
        if h <= 0. {
            return None;
        }
        let area = [x, y, w, h];
        let path = args[if cmd == "GDpanel" { 7 } else { 4 }].trim();
        if path.is_empty() || path.contains(['{', '}', '\\', '#', '\n', '\r', '%']) {
            return None;
        }
        let request = format!(r"\includegraphics{{{path}}}");
        let file = self.images.get(&request).cloned();
        if cmd == "GDphoto" {
            if let Some((arity, body)) = self.macros.get(cmd) {
                // Follow the actual package's optional-picture branch. Its
                // labels, colours and offsets may differ between revisions.
                if *arity == 7 {
                    if let Some(("IfFileExists", t)) = command(body.trim()) {
                        let (_, t) = group(t)?;
                        let (yes, t) = group(t)?;
                        let (no, _) = group(t)?;
                        if file.is_none() {
                            self.media_requests.insert(request.clone());
                            if let Some(data) = environments::substitute(no, args) {
                                if let Some(output) = page.objects(&data) {
                                    return Some(output);
                                }
                            }
                        } else if h > 39. {
                            if let Some((_, caption)) = yes.split_once(r"\GDtext") {
                                let source = format!(r"\GDtext{caption}");
                                if let Some(data) = environments::substitute(&source, args) {
                                    if let Some(line) = page.objects(&data) {
                                        let name = file.as_ref()?;
                                        self.placed_images.insert(name.clone());
                                        return Some(format!(
                                            "\\image_at(fit = \"bottom\", {}, \"{}\")\n\n{line}",
                                            page.area([x, y, w, h - 39.]),
                                            quoted(name, false)
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                self.notes.insert(
                    "GDphoto の定義が標準形式と違うため、画像枠と説明文の位置は照合が必要".into(),
                );
            }
            let first = words(args[5], 0)?;
            let second = words(args[6], 0)?;
            if let Some(name) = file.filter(|_| h > 39.) {
                self.placed_images.insert(name.clone());
                let line = page.text(
                    [x, y + h - 19.5, w, 22.],
                    "c",
                    "1C567C",
                    (true, format!("{first}\u{2003}{second}")),
                )?;
                return Some(format!(
                    "\\image_at(fit = \"bottom\", {}, \"{}\")\n\n{line}",
                    page.area([x, y, w, h - 39.]),
                    quoted(&name, false)
                ));
            }
            self.media_requests.insert(request);
            let mid = y + h * 0.5;
            return Some(
                [
                    page.rect(area, "EDF3F5")?,
                    page.text([x, mid - 32., w, 28.], "c", "1C567C", (true, first))?,
                    page.text([x, mid + 12., w, 22.], "c", "526B7C", (false, second))?,
                    page.text(
                        [x, mid + 52., w, 19.],
                        "c",
                        "006F66",
                        (true, "画像を貼る".into()),
                    )?,
                ]
                .join("\n\n"),
            );
        }
        let mut trim = String::new();
        if cmd == "GDpanel" {
            let image_w = number(args[4])?;
            let image_h = number(args[5])?;
            let mut vals = args[6]
                .split_whitespace()
                .map(|v| number(v.strip_suffix("bp")?));
            let [l, b, r, t] = [vals.next()??, vals.next()??, vals.next()??, vals.next()??];
            if vals.next().is_some()
                || l.min(b).min(r).min(t) < 0.
                || l + r >= image_w
                || b + t >= image_h
            {
                return None;
            }
            trim = format!(
                "trim = crop({}, {}, {}, {}), ",
                decimal(l / image_w),
                decimal(t / image_h),
                decimal(r / image_w),
                decimal(b / image_h)
            );
        }
        let Some(name) = file else {
            self.media_requests.insert(request);
            return None;
        };
        self.placed_images.insert(name.clone());
        Some(format!(
            r#"\image_at({trim}{}, "{}")"#,
            page.area(area),
            quoted(&name, false)
        ))
    }

    pub(super) fn board(&mut self, body: &str) {
        let mm = self.extensions.opening("gdpage").and_then(unit);
        if mm.is_none() {
            self.notes.insert("gdpage の単位を確認できないため 0.1 mm を使用。gdbeamer.sty を原稿と一緒に置くと単位を読み取れる".into());
        }
        let page = Page {
            mm: mm.unwrap_or(0.1),
        };
        let clean = strip_comments(body);
        let mut s = clean.trim();
        self.paragraph();
        while !s.is_empty() {
            let Some((cmd, mut t)) = command(s) else {
                self.unresolved(s);
                break;
            };
            let count = match cmd {
                "GDimage" | "GDrect" => 5,
                "GDpanel" => 8,
                "GDtext" | "GDphoto" => 7,
                _ => 0,
            };
            let mut args = vec![];
            while args.len() < count {
                let Some((v, tail)) = group(t) else { break };
                args.push(v);
                t = tail;
            }
            if count == 0 {
                while let Some((_, tail)) = group(t) {
                    t = tail
                }
            }
            if let Some(code) = (args.len() == count && count > 0)
                .then(|| self.board_object(&page, cmd, &args))
                .flatten()
            {
                self.emit(code);
            } else {
                self.unresolved(&s[..s.len() - t.len()]);
            }
            self.paragraph();
            s = t.trim_start();
        }
    }

    pub(super) fn speaker_notes(&mut self, body: &str) -> Option<()> {
        let clean = strip_comments(body);
        let mut lines = Vec::new();
        let mut rest = clean.as_str();
        while !rest.is_empty() {
            // A control word must end here. In particular, do not cut the
            // leading letters off \partial, \paragraph or escaped \\par.
            let mut next = rest;
            let mut s = rest;
            rest = "";
            while !next.is_empty() {
                if let Some((cmd, tail)) = command(next) {
                    if cmd == "par" {
                        s = &s[..s.len() - next.len()];
                        rest = tail;
                        break;
                    }
                    next = tail;
                } else {
                    next = &next[next.chars().next()?.len_utf8()..];
                }
            }
            let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if !line.is_empty() {
                lines.push(words(&line, 0)?)
            }
        }
        if !lines.is_empty() {
            self.paragraph();
            self.emit(format!("\\speaker_notes{{\n\n{}\n\n}}", lines.join("\n\n")));
            self.paragraph();
        }
        Some(())
    }
}
