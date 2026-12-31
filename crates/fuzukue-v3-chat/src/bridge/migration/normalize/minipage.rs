//! Recognize full-width and centered boxes, adjacent minipages and equal-column environments, including
//! literal shorthand around their widths. Retain the two bodies as paragraphs.
use super::*;

struct Pane<'a> {
    align: char,
    fixed: bool,
    width: u32,
    body: &'a str,
}

fn fraction(s: &str) -> Option<u32> {
    let s = s.trim();
    let factor = s
        .strip_suffix(r"\linewidth")
        .or_else(|| s.strip_suffix(r"\textwidth"))?
        .trim();
    let f = if factor.is_empty() {
        1.
    } else {
        factor.parse::<f64>().ok()?
    };
    (0.02..=1.0)
        .contains(&f)
        .then(|| (f * 10_000.).round() as u32)
}

fn pane<'s>(doc: &Document, env: &str, tail: &'s str) -> Option<(Pane<'s>, &'s str)> {
    let (inside, after) = environments::parts(tail, env)?;
    let (width, align, fixed, body) = if env == "minipage" {
        descriptor(inside)?
    } else {
        let (width, align, fixed, rest) = descriptor(doc.extensions.minipage(env)?)?;
        if !rest.trim().is_empty() {
            return None;
        }
        (width, align, fixed, inside)
    };
    Some((
        Pane {
            width,
            align,
            fixed,
            body,
        },
        after,
    ))
}
fn descriptor(input: &str) -> Option<(u32, char, bool, &str)> {
    let (pos, t) = option(input).unwrap_or(("c", input));
    let align = match pos.trim() {
        "c" => 'c',
        "t" => 't',
        "b" => 'b',
        _ => return None,
    };
    let (height, t) = option(t).unwrap_or(("", t));
    let (width, t) = group(skip_option(t))?;
    let width = fraction(width)?;
    Some((width, align, height.trim() == r"\textheight", t))
}

fn next_token(mut t: &str) -> &str {
    loop {
        t = t.trim_start();
        let Some(after) = t.strip_prefix('%').and_then(|s| s.split_once('\n')) else {
            return t;
        };
        t = after.1;
    }
}

// Only consume the center when the box fills the entire environment.
// Adjacent panes, captions and inline \fbox material have other handlers.
fn centered_pane<'s>(doc: &Document, tail: &'s str) -> Option<(Pane<'s>, bool, &'s str)> {
    let (body, after) = environments::parts(tail, "center")?;
    let body = next_token(body);
    let (inner, frame) = if let Some(("fbox", t)) = command(body) {
        let (boxed, rest) = group(t)?;
        if !next_token(rest).is_empty() {
            return None;
        }
        (next_token(boxed), true)
    } else {
        (body, false)
    };
    let ("begin", t) = command(inner)? else {
        return None;
    };
    let ("minipage", t) = group(t)? else {
        return None;
    };
    let (p, rest) = pane(doc, "minipage", t)?;
    (!p.fixed && next_token(rest).is_empty()).then_some((p, frame, after))
}

impl Document {
    fn pane_body(&mut self, body: &str, depth: usize) -> Result<()> {
        let body = next_token(body);
        let prior = self.centered;
        if let Some(("centering", inner)) = command(body) {
            self.centered = true;
            self.emit("\\center{");
            self.paragraph();
            self.render(inner.trim(), depth + 1)?;
            self.paragraph();
            self.emit("}");
        } else {
            self.render(body.trim(), depth + 1)?;
        }
        self.centered = prior;
        self.paragraph();
        Ok(())
    }

    pub(super) fn minipages<'a>(
        &mut self,
        name: &str,
        tail: &'a str,
        depth: usize,
    ) -> Result<Option<&'a str>> {
        let centered = name == "center";
        let (left, frame, t) = if centered {
            let Some(found) = centered_pane(self, tail) else {
                return Ok(None);
            };
            found
        } else {
            if name != "minipage" && self.extensions.minipage(name).is_none() {
                return Ok(None);
            }
            let Some((p, rest)) = pane(self, name, tail) else {
                return Ok(None);
            };
            (p, false, rest)
        };
        if centered || left.width == 10_000 && !left.fixed && name == "minipage" {
            let style = self.body_face;
            let saved = self.pane;
            let mut options = Vec::new();
            if centered {
                let Some(js) = self.layout.js.as_ref() else {
                    return Ok(None);
                };
                let scale = f64::from(left.width) / 10_000.;
                self.pane = Some(saved.unwrap_or(js.measure) * scale);
                options.push(format!("width={}", jsclasses::decimal(scale)));
                if frame {
                    options.push("frame=true".into());
                }
            }
            match left.align {
                't' => options.push(r#"align="top""#.into()),
                'b' => options.push(r#"align="bottom""#.into()),
                _ => {}
            }
            let suffix = if options.is_empty() {
                String::new()
            } else {
                format!("({})", options.join(", "))
            };
            self.paragraph();
            self.emit(format!("\\minipage{suffix}{{"));
            self.paragraph();
            self.pane_body(left.body, depth)?;
            self.pane = saved;
            self.emit("}");
            self.paragraph();
            if style != self.body_face {
                self.set_body_face(style);
            }
            return Ok(Some(t));
        }
        let mut rest = next_token(t);
        let mut rule = false;
        let mut fill = false;
        for _ in 0..6 {
            let Some((name, t)) = command(rest) else {
                return Ok(None);
            };
            match name {
                "begin" => break,
                "hfill" => fill = true,
                "vrule" => rule = true,
                _ => {
                    let Some((0, body)) = self.macros.get(name) else {
                        return Ok(None);
                    };
                    match body.split_whitespace().collect::<String>().as_str() {
                        r"\hfill\vrule\hfill" => {
                            rule = true;
                            fill = true;
                        }
                        r"\hfill" => fill = true,
                        _ => return Ok(None),
                    }
                }
            }
            rest = next_token(t);
        }
        let Some(("begin", t)) = command(rest) else {
            return Ok(None);
        };
        let Some((other, t)) = group(t) else {
            return Ok(None);
        };
        let Some((right, after)) = pane(self, other, t) else {
            return Ok(None);
        };
        if !fill || left.align != right.align || left.width + right.width > 10000 {
            return Ok(None);
        }
        let fixed = left.fixed && right.fixed;
        let Some(js) = self.layout.js.as_ref() else {
            return Ok(None);
        };
        let saved = self.pane;
        let width = saved.unwrap_or(js.measure);
        let mut options = Vec::new();
        if left.width != 5000 || right.width != 5000 {
            options.push(format!(
                "widths=({}, {})",
                jsclasses::decimal(f64::from(left.width) / 10000.),
                jsclasses::decimal(f64::from(right.width) / 10000.)
            ));
        }
        match left.align {
            'c' => options.push(r#"align = "center""#.into()),
            'b' => options.push(r#"align = "bottom""#.into()),
            _ => {}
        }
        if rule {
            options.push("divider=true".into());
        }
        if fixed {
            options.push("full_height=true".into());
        }
        let suffix = if options.is_empty() {
            String::new()
        } else {
            format!("({})", options.join(", "))
        };
        self.paragraph();
        self.emit(format!("\\minipages{suffix}{{\n\n"));
        for (i, p) in [left, right].into_iter().enumerate() {
            let style = self.body_face;
            self.pane = Some(width * f64::from(p.width) / 10_000.);
            if i == 1 {
                self.emit("}{\n\n");
            }
            self.pane_body(p.body, depth)?;
            if style != self.body_face {
                self.set_body_face(style);
            }
        }
        self.pane = saved;
        self.emit("}");
        self.paragraph();
        Ok(Some(after))
    }
}
