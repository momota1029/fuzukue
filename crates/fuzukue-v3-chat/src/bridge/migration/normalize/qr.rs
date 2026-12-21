//! Encode literal QR payloads offline. The document contains vector runs,
//! not a bitmap cache or an instruction to retrieve the URL.
use super::{command, group, option, skip_option, Document};
use qrcodegen::{QrCode, QrCodeEcc};
use std::fmt::Write;

const HELPER: &str = r#"my tex_modules(x0:float,unit:float,runs:list (float,float,float)) =
    for run in runs:
        my (x,y,k) = run
        fill(ink(0,0,0),rect(pt(x0+x*unit,y*unit),pt(x0+(x+k)*unit,(y+1)*unit)))
"#;

fn payload(raw: &str) -> Option<String> {
    let value = raw
        .trim()
        .replace(r"\_", "_")
        .replace(r"\&", "&")
        .replace(r"\%", "%")
        .replace(r"\#", "#");
    if value.is_empty()
        || value.len() > 220
        || value.contains(['\\', '{', '}'])
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Some(value)
}

fn points(t: &str) -> usize {
    option(t)
        .and_then(|p| {
            p.0.split(',').find_map(|s| {
                let value = s.trim().strip_prefix("height=")?;
                let (num, k) = if let Some(cm) = value.strip_suffix("cm") {
                    (cm, 72. / 2.54)
                } else if let Some(mm) = value.strip_suffix("mm") {
                    (mm, 72. / 25.4)
                } else {
                    (value.strip_suffix("pt")?, 1.)
                };
                Some((num.parse::<f64>().ok()? * k).round() as usize)
            })
        })
        .unwrap_or(60)
        .clamp(30, 90)
}

#[derive(Default)]
pub(super) struct Codes {
    pub(super) helpers: String,
    count: usize,
}

impl Codes {
    // A four-module white border is needed even on dark slides. Merge
    // horizontal runs so that adjacent dark modules have no seams.
    fn register(&mut self, urls: &[String], size: usize) -> Option<usize> {
        if urls.is_empty() || urls.len() > 4 || self.count + urls.len() > 48 {
            return None;
        }
        let width = (size + 4) * urls.len() - 4;
        let mut decl = String::new();
        let id = self.count;
        let _ = writeln!(decl, "my texqr{id} = drawing({}00,{size}00,{{", width);
        let _ = writeln!(
            decl,
            "    fill(ink(255,255,255),rect(pt(0,0),pt({width}00,{size}00)))"
        );
        for (index, url) in urls.iter().enumerate() {
            let qr = QrCode::encode_text(url, QrCodeEcc::Medium).ok()?;
            let n = qr.size();
            let step = size as f64 * 100. / (n + 8) as f64;
            let _ = writeln!(decl, "    tex_modules({}00,{step:.5},[", index * (size + 4));
            for y in 0..n {
                let mut x = 0;
                decl.push_str("        ");
                while x < n {
                    if !qr.get_module(x, y) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < n && qr.get_module(x, y) {
                        x += 1;
                    }
                    let _ = write!(decl, "({},{},{}),", start + 4, y + 4, x - start);
                }
                decl.push('\n');
            }
            decl.push_str("    ])\n");
        }
        decl.push_str("})\n");
        if self.helpers.len() + decl.len() > 360_000 {
            return None;
        }
        if id == 0 {
            self.helpers.push_str(HELPER);
        }
        self.helpers.push_str(&decl);
        self.count += urls.len();
        Some(id)
    }
}

impl Document {
    pub(super) fn qr_panel(&mut self, raw: &[&str], size: usize, overlay: bool) -> Option<()> {
        if raw.len() > 4 || overlay && !self.slides {
            return None;
        }
        let values = raw.iter().map(|s| payload(s)).collect::<Option<Vec<_>>>()?;
        let id = self.qr.register(&values, size)?;
        for url in &values {
            self.notes.insert(format!("QR コードの内容: {url}"));
        }
        let mut code = format!("\\tex_pic{{\n\n\\texqr{id};\n\n}}");
        if overlay {
            let width = (size + 4) * values.len() - 4;
            code = format!(
                "\\place(x={},y={},width={},height={},wrap=false){{\n\n{code}\n\n}}",
                428 - width,
                234 - size,
                width + 4,
                size + 7
            );
        }
        self.paragraph();
        self.emit(code);
        self.paragraph();
        Some(())
    }

    // A table of QR codes may use colorbox wrappers for white backgrounds.
    // Consume only cells containing a QR code and no other visible content.
    pub(super) fn qr_row(&mut self, row: &str) -> Option<()> {
        if !row.contains(r"\qrcode") {
            return None;
        }
        let mut urls = Vec::new();
        let mut size = 90;
        for cell in row.split('│') {
            let (prefix, t) = cell.split_once(r"\qrcode")?;
            let mut before = prefix;
            loop {
                before = before.trim_start_matches(|c: char| c.is_whitespace() || c == '{');
                if before.is_empty() {
                    break;
                }
                let (name, t) = command(before)?;
                let (v, rest) = group(t)?;
                before = match (name, v.trim()) {
                    ("colorbox", "white") | ("color", "black") => rest,
                    ("setlength", r"\fboxsep") => group(rest)?.1,
                    _ => return None,
                };
            }
            let (url, rest) = group(skip_option(t))?;
            if !rest
                .trim_matches(|c: char| c.is_whitespace() || c == '}')
                .is_empty()
            {
                return None;
            }
            urls.push(url);
            size = size.min(points(t));
        }
        self.qr_panel(&urls, size, false)
    }

    pub(super) fn qr_overlay(&mut self, region: &str, depth: usize) -> anyhow::Result<bool> {
        let Some((t, url, caption)) = overlay_nodes(region) else {
            return Ok(false);
        };
        if self.qr_panel(&[url], points(t), true).is_none() {
            return Ok(false);
        }
        if let Some(text) = caption {
            self.emit(format!(
                "\\place(x=213,y={},width=215,height=27,wrap=false){{\n\n",
                221 - points(t)
            ));
            self.render(text, depth + 1)?;
            self.emit("\n\n}");
            self.paragraph();
        }
        Ok(true)
    }

    pub(super) fn single_qr(&mut self, t: &str, url: &str, original: &str) {
        if self.qr_panel(&[url], points(t), false).is_none() {
            self.unresolved(original);
        }
    }
}

fn corner_node(s: &str) -> Option<(&str, &str)> {
    let (opt, t) = option(s.trim_start().strip_prefix(r"\node")?)?;
    if !opt.contains("anchor=south east") {
        return None;
    }
    let t = t
        .trim_start()
        .strip_prefix("at")?
        .trim_start()
        .strip_prefix("($(current page.south east)+(")?;
    let (offset, t) = t.split_once(")$)")?;
    if !offset
        .chars()
        .all(|c| c.is_ascii_digit() || "-+.cm, pt".contains(c))
    {
        return None;
    }
    let (body, t) = group(t)?;
    Some((body.trim(), t.trim_start().strip_prefix(';')?.trim()))
}

fn overlay_nodes(s: &str) -> Option<(&str, &str, Option<&str>)> {
    let (opt, t) = option(
        s.strip_prefix(r"\begin{tikzpicture}")?
            .strip_suffix(r"\end{tikzpicture}")?,
    )?;
    if !opt.split(',').any(|s| s.trim() == "overlay") {
        return None;
    }
    let (qr, tail) = corner_node(t)?;
    let args = qr.strip_prefix(r"\qrcode")?;
    let (url, end) = group(skip_option(args))?;
    if !end.trim().is_empty() {
        return None;
    }
    let caption = if tail.is_empty() {
        None
    } else {
        let (text, rest) = corner_node(tail)?;
        if !rest.is_empty() || text.contains(r"\qrcode") {
            return None;
        }
        Some(text)
    };
    Some((args, url, caption))
}

pub(super) fn is_corner_loop(body: &str) -> bool {
    let Some((_, t)) = body.split_once(r"\foreach") else {
        return false;
    };
    let Some((variable, t)) = command(t.trim_start()) else {
        return false;
    };
    let Some((list, t)) = skip_option(t)
        .trim_start()
        .strip_prefix("in")
        .and_then(group)
    else {
        return false;
    };
    if list.trim() != "#1" || body.matches('#').count() != 1 || body.matches(r"\node").count() != 1
    {
        return false;
    }
    let Some((node, tail)) = group(t) else {
        return false;
    };
    if !tail
        .trim_start_matches(|c: char| c.is_whitespace() || c == '%')
        .starts_with(r"\end{tikzpicture}")
    {
        return false;
    }
    let Some((_, qr)) = node.split_once(r"\qrcode") else {
        return false;
    };
    node.contains("current page.south east")
        && group(skip_option(qr))
            .is_some_and(|(s, rest)| s == format!("\\{variable}") && rest.trim() == "};")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_only() {
        assert_eq!(payload(r"a\_b\%23\&k=\#").unwrap(), "a_b%23&k=#");
        assert_eq!(payload(r"\macro"), None);
        let mut d = Document::default();
        assert!(d.qr_row(r"caption \qrcode{ABC}").is_none());
        assert!(d.qr_row(r"\qrcode{ABC}│\qrcode{\unknown}").is_none());
        assert!(d.qr.helpers.is_empty());
        assert!(d
            .qr_row(r"\colorbox{white}{\qrcode[height=2cm]{ABC}}│\qrcode{DEF}")
            .is_some());
        assert_eq!(d.qr.count, 2);
        assert!(d.qr.helpers.contains("drawing(11800,5700"));
    }
}
