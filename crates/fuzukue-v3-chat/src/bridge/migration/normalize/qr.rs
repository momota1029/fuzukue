//! Import literal QR payloads as editable data. The renderer draws the
//! matrix offline, including the white border on dark slides.
use super::{command, group, option, skip_option, Document};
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
    pub(super) count: usize,
}

// Interpret only a literal QR code plus the standard white background.
// Other commands in the same cell must follow the regular import path.
fn qr_arguments(cell: &str) -> Option<(&str, &str, Option<f64>)> {
    let (mut before, t) = cell.split_once(r"\qrcode")?;
    let mut padding = None;
    loop {
        before = before.trim_start_matches(|c: char| c.is_whitespace() || c == '{');
        if before.is_empty() {
            break;
        }
        let (name, t) = command(before)?;
        let (v, rest) = group(t)?;
        before = match (name, v.trim()) {
            ("colorbox", "white") | ("color", "black") => rest,
            ("setlength", r"\fboxsep") => {
                let (length, tail) = group(rest)?;
                let pad = super::layout::points(length)? * 72.27 / 72.;
                if !(0. ..=90.).contains(&pad) {
                    return None;
                }
                padding = Some(pad);
                tail
            }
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
    Some((url, t, padding))
}

pub(super) fn table_cell(cell: &str) -> Option<String> {
    let (url, t, padding) = qr_arguments(cell)?;
    let text = super::verbatim::quoted(&payload(url)?, false);
    let height = option(t).and_then(|(opts, _)| {
        opts.split(',')
            .find_map(|s| s.trim().strip_prefix("height="))
    });
    let mut args = String::new();
    if let Some(height) = height {
        let mm = super::layout::points(height)? * 25.4 / 72.;
        if !(3. ..=60.).contains(&mm) {
            return None;
        }
        args.push_str(&format!("mm={}, ", super::jsclasses::decimal(mm)));
    }
    if let Some(pad) = padding.filter(|p| *p > 0.) {
        args.push_str(&format!("padding={}, ", super::jsclasses::decimal(pad)));
    }
    Some(format!(r#"\qrcode({args}"{text}")"#))
}

impl Document {
    pub(super) fn qr_panel(&mut self, raw: &[&str], size: usize, overlay: bool) -> Option<()> {
        if raw.len() > 4 || overlay && !self.slides {
            return None;
        }
        let values = raw.iter().map(|s| payload(s)).collect::<Option<Vec<_>>>()?;
        if values.is_empty() || self.qr.count + values.len() > 48 {
            return None;
        }
        self.qr.count += values.len();
        let strings = values
            .iter()
            .map(|url| format!("\"{}\"", super::verbatim::quoted(url, false)))
            .collect::<Vec<_>>();
        let height = if size == 60 {
            String::new()
        } else {
            format!("height = {size}, ")
        };
        let mut code = if let [text] = &strings[..] {
            format!(r"\qrcode({height}{text})")
        } else {
            format!(r"\qr_row({height}([{}]))", strings.join(", "))
        };
        if overlay {
            let width = (size + 4) * values.len() - 4;
            let name = if self.layout.theme.as_ref().is_some_and(|t| t.precise()) {
                "overlay"
            } else {
                "place"
            };
            code = format!(
                "\\{name}(x={},y={},width={},height={},wrap=false){{\n\n{code}\n\n}}",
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
            let (url, t, _) = qr_arguments(cell)?;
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
    fn table_padding_is_outside_the_printed_symbol() {
        assert_eq!(
            table_cell(
                r"{\setlength{\fboxsep}{14pt}\colorbox{white}{\qrcode[height=2.2cm,nolink]{ABC}}}"
            )
            .as_deref(),
            Some(r#"\qrcode(mm=22, padding=14, "ABC")"#)
        );
        assert!(table_cell(r"label \qrcode{ABC}").is_none());
        assert!(table_cell(r"\qrcode{ABC} label").is_none());
        assert!(table_cell(r"\qrcode[height=12cm]{ABC}").is_none());
        assert!(table_cell(r"\qrcode{\macro}").is_none());
    }

    #[test]
    fn literal_only() {
        assert_eq!(payload(r"a\_b\%23\&k=\#").unwrap(), "a_b%23&k=#");
        assert_eq!(payload(r"\macro"), None);
        let mut d = Document::default();
        assert!(d.qr_row(r"caption \qrcode{ABC}").is_none());
        assert!(d.qr_row(r"\qrcode{ABC}│\qrcode{\unknown}").is_none());
        assert_eq!(d.qr.count, 0);
        assert!(d
            .qr_row(r"\colorbox{white}{\qrcode[height=2cm]{ABC}}│\qrcode{DEF}")
            .is_some());
        assert_eq!(d.qr.count, 2);
        assert_eq!(
            d.markers.last().unwrap(),
            r#"\qr_row(height = 57, (["ABC", "DEF"]))"#
        );
    }
}
