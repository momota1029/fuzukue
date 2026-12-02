//! TeX variable delimiters: discrete font variants, then extensible recipes.
//! Recipes are KaTeX/Computer Modern top, middle, bottom and repeat glyphs.
//! See docs/math-prototype.md for the metric and algorithm sources.
use super::*;

pub(super) fn required(ascent: f64, descent: f64, style: Style<'_>) -> f64 {
    let m = get_global_metrics(style.level);
    let distance =
        (ascent - m.axis_height * style.scale()).max(descent + m.axis_height * style.scale());
    (distance * 1.802).max(2. * distance - 5. / m.pt_per_em)
}

fn center(mut b: BoxNode, axis: f64) -> BoxNode {
    let shift = (b.ascent - b.descent) / 2. - axis;
    b.translate(0., shift);
    b.ascent -= shift;
    b.descent += shift;
    b.bounds();
    b
}

pub(super) fn delimiter(
    n: &Node,
    c: char,
    height: f64,
    style: Style<'_>,
) -> Result<BoxNode, Error> {
    if c == '\0' {
        return Ok(BoxNode::empty(n));
    }
    let axis = get_global_metrics(style.level).axis_height * style.scale();
    // TeX tries the current small style through text style, then unscaled
    // extension fonts. Extension pieces must not shrink with script style.
    for level in (0..=style.level).rev() {
        let st = Style { level, ..style };
        if let Some(m) = get_char_metrics(FontId::MainRegular, c as u32) {
            if (m.height + m.depth) * st.scale() >= height {
                return Ok(center(glyph(n, c, st, Some(FontId::MainRegular))?, axis));
            }
        }
    }
    let st = Style { level: 0, ..style };
    for font in [
        FontId::Size1Regular,
        FontId::Size2Regular,
        FontId::Size3Regular,
        FontId::Size4Regular,
    ] {
        if let Some(m) = get_char_metrics(font, c as u32) {
            if m.height + m.depth >= height {
                return Ok(center(glyph(n, c, st, Some(font))?, axis));
            }
        }
    }
    let (top, middle, bottom, repeat, font) = match c {
        '(' => ('⎛', None, '⎝', '⎜', FontId::Size4Regular),
        ')' => ('⎞', None, '⎠', '⎟', FontId::Size4Regular),
        '[' => ('⎡', None, '⎣', '⎢', FontId::Size4Regular),
        ']' => ('⎤', None, '⎦', '⎥', FontId::Size4Regular),
        '{' => ('⎧', Some('⎨'), '⎩', '⎪', FontId::Size4Regular),
        '}' => ('⎫', Some('⎬'), '⎭', '⎪', FontId::Size4Regular),
        '|' => ('∣', None, '∣', '∣', FontId::Size1Regular),
        '‖' | '∥' => ('∥', None, '∥', '∥', FontId::Size1Regular),
        '√' => ('\u{e001}', None, '⎷', '\u{e000}', FontId::Size4Regular),
        _ => {
            return Err(Error {
                span: n.span,
                reason: "unsupported extensible delimiter",
            });
        }
    };
    let metric = |c: char| {
        get_char_metrics(font, c as u32).ok_or(Error {
            span: n.span,
            reason: "missing extension piece metric",
        })
    };
    let extent = |c| metric(c).map(|m| m.height + m.depth);
    // A tiny overlap closes antialiased seams; use signed metric depth,
    // since some repeat pieces have a negative depth.
    let lap = 0.008;
    let middle_height = middle.map(extent).transpose()?.unwrap_or(0.);
    let count_per = if middle.is_some() { 2. } else { 1. };
    let fixed = extent(top)? + extent(bottom)? + middle_height
        - lap * if middle.is_some() { 2. } else { 1. };
    let count = ((height - fixed) / (count_per * (extent(repeat)? - lap)))
        .ceil()
        .max(0.) as usize;
    if count > 4096 {
        return Err(Error {
            span: n.span,
            reason: "delimiter size limit",
        });
    }
    let mut pieces = vec![top];
    pieces.extend(std::iter::repeat_n(repeat, count));
    if let Some(c) = middle {
        pieces.push(c);
        pieces.extend(std::iter::repeat_n(repeat, count));
    }
    pieces.push(bottom);
    let total = fixed + count as f64 * count_per * (extent(repeat)? - lap);
    let mut b = BoxNode::empty(n);
    let mut y = -total / 2. - axis;
    for c in pieces {
        let m = metric(c)?;
        b.width = b.width.max(m.width);
        b.primitives.push(Primitive::Glyph {
            character: c,
            font: font.as_str(),
            size: 1.,
            x_scale: 1.,
            x: 0.,
            baseline: y + m.height,
        });
        y += m.height + m.depth - lap;
    }
    b.ascent = total / 2. + axis;
    b.descent = total / 2. - axis;
    b.bounds();
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recipes_cover_requested_height_in_every_style() {
        for level in 0..=2 {
            let style = Style {
                level,
                display: false,
                variant: Variant::Normal,
                middle: 0.,
                measure: &crate::layout::FallbackMeasure,
            };
            for c in ['(', ')', '[', ']', '{', '}', '|', '√'] {
                let n = Node {
                    kind: Kind::Symbol(c, Class::Ord),
                    span: SourceRange::new(0, 1),
                    children: vec![],
                };
                for height in [0.4, 1., 1.21, 1.81, 2.41, 3.01, 4., 8.] {
                    let b = delimiter(&n, c, height, style).unwrap();
                    assert!(b.rect.height + 1e-8 >= height, "{c} {height} level={level}");
                    assert!((b.ascent - b.descent - 0.5 * style.scale()).abs() < 1e-8);
                    if height > 4. {
                        assert!(b.primitives.len() > 2);
                    }
                }
            }
        }
    }
}
