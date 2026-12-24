//! Convert a colored frame and its title as a single editable block.
//! The marked-up body is still processed by the ordinary paragraph reader.
use super::*;

fn unwrap(value: &str) -> &str {
    group(value)
        .filter(|(_, t)| t.trim().is_empty())
        .map_or(value, |x| x.0)
}
fn options(raw: &str) -> Option<BTreeMap<&str, &str>> {
    let mut keys = BTreeMap::new();
    for field in fields(raw, ',')? {
        let (key, value) = field.split_once('=').unwrap_or((field, ""));
        keys.insert(key.trim(), unwrap(value.trim()));
    }
    Some(keys)
}
fn west(s: &str) -> Option<(f64, &str)> {
    let (width, s) = group(s)?;
    let (_, s) = group(s)?;
    let (ink, _) = group(s)?;
    Some((dim(width)?, ink.trim()))
}
fn dim(value: &str) -> Option<f64> {
    layout::points(value).filter(|v| (0.0..=120.).contains(v))
}
fn number(n: f64) -> String {
    let r = (n * 1000.).round() / 1000.;
    format!("{r:?}")
}

// TeX also has a picture-mode \makebox(x,y). That form stays with the
// picture reader. A text-mode box is measured against the current line.
pub(super) fn text_box(t: &str) -> Option<(String, &str, &str)> {
    let mut named = Vec::new();
    let mut rest = t;
    if let Some((width, tail)) = option(t) {
        let width = width.trim();
        let scale = |s: &str| {
            if s.trim().is_empty() {
                Some(1.)
            } else {
                s.trim().parse::<f64>().ok()
            }
        };
        let (key, n, limit) = if let Some(v) = width.strip_suffix("em") {
            ("em", scale(v)?, 256.)
        } else if let Some(v) = [r"\linewidth", r"\columnwidth", r"\textwidth"]
            .iter()
            .find_map(|unit| width.strip_suffix(unit))
        {
            ("fraction", scale(v)?, 2.)
        } else {
            ("width", layout::points(width)?, 4096.)
        };
        if !(0.0..=limit).contains(&n) {
            return None;
        }
        named.push(format!("{key}={}", number(n)));
        let (pos, after) = option(tail).unwrap_or(("c", tail));
        let align = match pos.trim() {
            "l" => "left",
            "r" => "right",
            "s" => "spread",
            "c" | "" => "center",
            _ => return None,
        };
        if align != "center" {
            named.push(format!(r#"align="{align}""#));
        }
        rest = after;
    }
    let (text, after) = group(rest)?;
    if text.contains("\n\n")
        || text.contains(r"\begin")
        || text.contains(r"\par ")
        || text.contains(r"\\")
        || text.contains("$$")
    {
        return None;
    }
    let spec = if named.is_empty() {
        String::new()
    } else {
        format!("({})", named.join(", "))
    };
    Some((spec, text, after))
}

#[test]
fn width_follows_the_containing_line() {
    let (s, body, tail) = text_box(r"[.4\linewidth][r]{$x$}y").unwrap();
    assert_eq!(
        (s.as_str(), body, tail),
        (r#"(fraction=0.4, align="right")"#, "$x$", "y")
    );
    assert!(text_box(r"(12,8){in a picture}").is_none());
    assert!(text_box(r"[NaNbp]{bad}").is_none());
}
fn appearance(opts: &BTreeMap<&str, &str>, preamble: &str, notes: &mut BTreeSet<String>) -> String {
    let mut args = Vec::new();
    let west = opts.get("borderline west").and_then(|s| west(s));
    let border = west
        .map(|(_, c)| c)
        .or_else(|| opts.get("colframe").copied());
    for (key, name, default) in [
        ("fill", opts.get("colback").copied(), [242; 3]),
        ("stroke", border, [64; 3]),
    ] {
        let Some(name) = name else {
            continue;
        };
        if let Some(ink) = theme::color(preamble, name) {
            if ink != default {
                let [r, g, b] = ink;
                args.push(format!("{key}=({r},{g},{b})"));
            }
        } else {
            notes.insert(format!("囲みの色 {name} を既定色で表示"));
        }
    }
    let line = if let Some((width, _)) = west {
        args.push("bar=true".into());
        Some(width)
    } else if opts.contains_key("frame hidden") {
        Some(0.)
    } else {
        opts.get("boxrule").and_then(|v| dim(v))
    };
    if let Some(w) = line.filter(|v| (v - 0.5).abs() > 0.002 && *v <= 32.) {
        args.push(format!("weight={}", number(w)));
    }
    let mm = 72. / 25.4;
    let sep = opts.get("boxsep").and_then(|v| dim(v)).unwrap_or(mm);
    let pad = ["left", "top", "right", "bottom"];
    if opts.contains_key("boxsep") || pad.iter().any(|k| opts.contains_key(k)) {
        let mut values = Vec::new();
        for (i, k) in pad.into_iter().enumerate() {
            let v = opts.get(k).and_then(|v| dim(v)).unwrap_or(if i % 2 == 0 {
                4. * mm
            } else {
                2. * mm
            });
            values.push(number((sep + v).min(144.)));
        }
        args.push(format!("padding=({})", values.join(",")));
    }
    if args.is_empty() {
        String::new()
    } else {
        format!("({})", args.join(", "))
    }
}
impl Document {
    pub(super) fn callout<'s>(&mut self, tail: &'s str, depth: usize) -> Result<Option<&'s str>> {
        let (raw, s) = option(tail).unwrap_or(("", tail));
        let Some((body, after)) = environments::parts(s, "tcolorbox") else {
            return Ok(None);
        };
        let Some(opts) = options(raw) else {
            return Ok(None);
        };
        let preamble = &self.text[..self.preamble_end];
        let spec = appearance(&opts, preamble, &mut self.notes);
        let ink = opts
            .get("coltext")
            .and_then(|v| theme::color(preamble, v))
            .filter(|v| *v != [0; 3]);
        self.paragraph();
        self.emit(format!(r"\callout{spec}["));
        if let Some(title) = opts.get("title") {
            self.render_title(title, depth + 1)?;
        }
        self.emit("]{\n\n");
        if let Some([r, g, b]) = ink {
            self.emit(format!("\\textcolor({r},{g},{b}){{\n\n"));
        }
        self.scopes.push(BTreeMap::new());
        let old = self.body_face;
        self.render(body.trim(), depth + 1)?;
        if self.body_face != old {
            self.set_body_face(old);
        }
        self.restore_bindings();
        self.paragraph();
        if ink.is_some() {
            self.emit("}\n\n");
        }
        self.emit("}");
        self.paragraph();
        Ok(Some(after))
    }
}

#[test]
fn title_and_mixed_color_are_independent() {
    let raw =
        r"title={A, $B$},colframe=teal!60!black,borderline west={2pt}{0pt}{blue},colback=black!2";
    let opts = options(raw).unwrap();
    let arg = appearance(&opts, "", &mut BTreeSet::new());
    assert_eq!(opts["title"], "A, $B$");
    assert!(
        arg.contains("stroke=(0,0,255)")
            && arg.contains("bar=true")
            && arg.contains("weight=1.993"),
        "{arg}"
    );
}
