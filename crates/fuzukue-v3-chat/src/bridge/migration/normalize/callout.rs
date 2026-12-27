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

pub(super) fn styles(preamble: &str) -> BTreeMap<String, String> {
    let mut styles = BTreeMap::new();
    if !preamble.contains(r"\tcbset") {
        return styles;
    }
    for spec in strip_comments(preamble).split(r"\tcbset").skip(1) {
        if let Some((body, _)) = group(spec) {
            for (key, value) in options(body).unwrap_or_default() {
                if let Some(name) = key.strip_suffix("/.style") {
                    if !value.contains('#') {
                        styles.insert(name.trim().to_owned(), value.to_owned());
                    }
                }
            }
        }
    }
    styles
}

// Options after a style override that style, including local titles.
fn box_options<'a>(
    raw: &'a str,
    styles: &'a BTreeMap<String, String>,
) -> Option<BTreeMap<&'a str, &'a str>> {
    let mut result = BTreeMap::new();
    for field in fields(raw, ',')? {
        if let Some(value) = styles.get(field.trim()) {
            result.extend(options(value)?);
        } else {
            result.extend(options(field)?);
        }
    }
    Some(result)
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

fn balanced(opts: &BTreeMap<&str, &str>) -> bool {
    !opts.keys().any(|k| {
        matches!(
            *k,
            "before"
                | "after"
                | "nobeforeafter"
                | "force nobeforeafter"
                | "on line"
                | "before skip"
                | "after skip"
                | "before skip balanced"
                | "after skip balanced"
                | "beforeafter skip"
                | "beforeafter skip balanced"
        )
    })
}

// The default balanced spacing is resolved by the frame after wrapping.
// When a box overrides it, keep the literal skips in their original units.
fn slide_gaps(opts: &BTreeMap<&str, &str>, em: f64, in_column: bool) -> [String; 2] {
    if ["nobeforeafter", "force nobeforeafter", "on line"]
        .iter()
        .any(|k| opts.contains_key(k))
    {
        return Default::default();
    }
    let baseline = match em.round() as usize {
        8 => 9.5,
        9 => 11.,
        10 => 12.,
        11 => 13.6,
        12 => 14.5,
        14 => 18.,
        17 => 22.,
        _ => em * 1.2,
    };
    ["before", "after"].map(|side| {
        if opts.contains_key(side) {
            return String::new();
        }
        let key = format!("{side} skip");
        let skip = opts
            .get(key.as_str())
            .or_else(|| opts.get(format!("{key} balanced").as_str()))
            .or_else(|| opts.get("beforeafter skip"))
            .or_else(|| opts.get("beforeafter skip balanced"));
        if in_column && skip.is_none() {
            return String::new();
        }
        let length = skip.map_or(r"0.5\baselineskip", |v| {
            v.split_whitespace().next().unwrap_or("")
        });
        let value = if let Some(factor) = length.strip_suffix(r"\baselineskip") {
            let n = if factor.is_empty() {
                1.
            } else {
                factor.parse().unwrap_or(0.)
            };
            format!("{}pt", number(n * baseline))
        } else {
            length.to_owned()
        };
        if layout::points(&value).is_some_and(|n| n != 0. && n.abs() <= 64.) {
            value
        } else {
            String::new()
        }
    })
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
    if west.is_none() && !opts.contains_key("sharp corners") {
        if let Some(arc) = opts.get("arc").and_then(|v| dim(v)).filter(|v| *v > 0.) {
            args.push(format!("radius={}", number(arc)));
        }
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
        let preamble = &self.text[..self.preamble_end];
        let Some(opts) = box_options(raw, &self.box_styles) else {
            return Ok(None);
        };
        let measured = self.slides && self.layout.measured_frame();
        let automatic = measured && balanced(&opts);
        let mut spec = appearance(&opts, preamble, &mut self.notes);
        if automatic {
            spec = match spec.strip_suffix(')') {
                Some(args) => format!("{args}, balanced=true)"),
                None => "(balanced=true)".to_owned(),
            };
        }
        let name = raw.trim();
        if self.box_styles.contains_key(name)
            && name.len() < 48
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.box_names
                .entry(spec.clone())
                .or_insert_with(|| format!("{name}_box"));
        }
        let ink = opts
            .get("coltext")
            .and_then(|v| theme::color(preamble, v))
            .filter(|v| *v != [0; 3]);
        let title = opts.get("title").map(|s| (*s).to_owned());
        let [before_box, after_box] = if measured && !automatic {
            slide_gaps(&opts, self.slide_spacing.em(), self.picture_width.is_some())
        } else {
            Default::default()
        };
        if !before_box.is_empty() {
            self.vertical_space(&before_box);
        }
        self.paragraph();
        self.emit(format!(r"\callout{spec}["));
        if let Some(title) = title {
            self.render_title(&title, depth + 1)?;
        }
        if self.slides {
            // A box heading is a separate row. Keep the font selected by
            // the slide outside the opening and closing delimiters.
            self.emit("]{");
            self.paragraph();
        } else {
            self.emit("]{\n\n");
        }
        if let Some([r, g, b]) = ink {
            self.emit(format!("\\textcolor({r},{g},{b}){{\n\n"));
        }
        self.scopes.push(BTreeMap::new());
        let old = self.body_face;
        let spacing = self.slides.then(|| self.slide_spacing.clone());
        self.render(body.trim(), depth + 1)?;
        if self.body_face != old {
            self.set_body_face(old);
        }
        if let Some(spacing) = spacing {
            // The intermediate TeX reader tracks font switches across
            // paragraphs and cannot see the original environment boundary.
            if spacing.font() != self.slide_spacing.font() {
                self.paragraph();
                self.text.push_str(&format!("\\{} ", spacing.font()));
            }
            self.slide_spacing = spacing;
        }
        self.restore_bindings();
        self.paragraph();
        if ink.is_some() {
            self.emit("}\n\n");
        }
        self.emit("}");
        self.paragraph();
        if !after_box.is_empty() && !after.trim_start().starts_with(r"\end{frame}") {
            self.vertical_space(&after_box);
        }
        Ok(Some(after))
    }
}

#[test]
fn box_glue_respects_literal_lengths_and_minipages() {
    let gaps = |s, column| slide_gaps(&options(s).unwrap(), 10.95, column);
    assert!(balanced(&options("enhanced,arc=2mm").unwrap()));
    assert!(!balanced(&options("before skip=2mm").unwrap()));
    assert!(!balanced(&options("nobeforeafter").unwrap()));
    assert_eq!(gaps("before skip=2mm", false), ["2mm", "6.8pt"]);
    assert_eq!(gaps("before skip=2mm", true), ["2mm", ""]);
    assert_eq!(gaps(r"before skip=2mm,after skip=0pt", true), ["2mm", ""]);
    assert_eq!(
        gaps(r"beforeafter skip={.25\baselineskip plus 1pt}", false),
        ["3.4pt", "3.4pt"]
    );
    assert_eq!(gaps("nobeforeafter", false), ["", ""]);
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
