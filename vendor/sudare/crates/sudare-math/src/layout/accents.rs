use super::*;

// TeX skews an accent only over a single character nucleus. Braces and styles
// are transparent here; a row containing several atoms has no single skew.
fn skew(b: &BoxNode) -> f64 {
    if let Kind::Symbol(_, _) = b.kind {
        if let Some(Primitive::Glyph {
            character,
            font,
            size,
            ..
        }) = b.primitives.first()
        {
            return FontId::parse(font)
                .and_then(|f| get_char_metrics(f, *character as u32))
                .map_or(0., |m| m.skew * size);
        }
    }
    let mut semantic = b.children.iter().filter(|c| c.kind != Kind::Syntax);
    match (semantic.next(), semantic.next()) {
        (Some(c), None) if matches!(b.kind, Kind::Group | Kind::Row | Kind::Style(_)) => skew(c),
        _ => 0.,
    }
}

/// A horizontal arrow of the given length, centered on the math axis.
pub(super) fn arrow(
    n: &Node,
    length: f64,
    right: bool,
    style: Style<'_>,
) -> Result<BoxNode, Error> {
    let s = style.scale();
    let m = get_global_metrics(style.level);
    let mut b = BoxNode::empty(n);
    let mut head = glyph(
        n,
        if right { '→' } else { '←' },
        style,
        Some(FontId::MainRegular),
    )?;
    let rule = m.default_rule_thickness * s;
    if length < head.width {
        // Short bases squash the head horizontally instead of overhanging.
        let scale = length / head.width;
        for p in &mut head.primitives {
            if let Primitive::Glyph { x_scale, .. } = p {
                *x_scale = scale;
            }
        }
        head.width = length;
    }
    let shaft = length - head.width / 2.;
    let x = if right { length - head.width } else { 0. };
    head.translate(x, 0.);
    let shaft_x = if right { 0. } else { length - shaft };
    b.primitives.push(Primitive::Rule(Rect {
        x: shaft_x,
        y: -m.axis_height * s - rule / 2.,
        width: shaft,
        height: rule,
    }));
    b.width = length;
    b.include(&head);
    b.primitives.extend(head.primitives);
    b.bounds();
    Ok(b)
}

pub(super) fn place(
    n: &Node,
    b: &mut BoxNode,
    body: usize,
    accent: Accent,
    style: Style<'_>,
) -> Result<(), Error> {
    let s = style.scale();
    let m = get_global_metrics(style.level);
    let base = &b.children[body];
    b.width = base.width;
    b.italic = base.italic;
    let rule = m.default_rule_thickness * s;
    if matches!(accent, Accent::Overline | Accent::Underline) {
        let y = if accent == Accent::Underline {
            base.descent + 3. * rule
        } else {
            -base.ascent - 4. * rule
        };
        b.primitives.push(Primitive::Rule(Rect {
            x: 0.,
            y,
            width: b.width,
            height: rule,
        }));
        b.ascent = (-y + rule).max(0.);
        b.descent = (y + 2. * rule).max(0.);
        return Ok(());
    }
    if matches!(accent, Accent::OverRightArrow | Accent::OverLeftArrow) {
        let mut mark = arrow(
            n,
            base.width.max(0.5 * s),
            accent == Accent::OverRightArrow,
            style,
        )?;
        mark.translate(0., -(base.ascent + 0.08 * s + mark.descent));
        b.width = b.width.max(mark.width);
        b.include(&mark);
        b.primitives.extend(mark.primitives);
        return Ok(());
    }
    if matches!(accent, Accent::OverBrace | Accent::UnderBrace) {
        // Drawn from rules: a bar with a notch toward the label and two end ticks.
        let over = accent == Accent::OverBrace;
        let (w, h) = (base.width, 0.12 * s);
        let y = if over {
            -(base.ascent + 0.2 * s)
        } else {
            base.descent + 0.2 * s - rule
        };
        let (tick, notch) = if over {
            (y, y - h)
        } else {
            (y + rule - h, y + rule)
        };
        for (x, y, width, height) in [
            (0., y, w, rule),
            (0., tick, rule, h),
            (w - rule, tick, rule, h),
            ((w - rule) / 2., notch, rule, h),
        ] {
            b.primitives.push(Primitive::Rule(Rect {
                x,
                y,
                width,
                height,
            }));
        }
        if over {
            b.ascent = -notch;
        } else {
            b.descent = notch + h;
        }
        return Ok(());
    }
    let c = match accent {
        Accent::Hat | Accent::WideHat => 'ˆ',
        Accent::Tilde | Accent::WideTilde => '˜',
        Accent::Bar => 'ˉ',
        Accent::Vec => '⃗',
        Accent::Dot => '˙',
        Accent::Ddot => '¨',
        _ => unreachable!(),
    };
    let wide = matches!(accent, Accent::WideHat | Accent::WideTilde);
    let mut mark = glyph(n, c, style, Some(FontId::MainRegular))?;
    if wide && mark.width < base.width {
        for font in [
            FontId::Size1Regular,
            FontId::Size2Regular,
            FontId::Size3Regular,
            FontId::Size4Regular,
        ] {
            mark = glyph(n, c, style, Some(font))?;
            if mark.width >= base.width {
                break;
            }
        }
        // Wide accents beyond the discrete variants extend horizontally only.
        // The vertical outline and rule thickness stay at the current style.
        let scale = (base.width / mark.width).max(1.);
        for p in &mut mark.primitives {
            if let Primitive::Glyph { x_scale, .. } = p {
                *x_scale = scale;
            }
        }
        mark.width *= scale;
        mark.bounds();
    }
    let correction = skew(base);
    let x = (base.width - mark.width) / 2. + correction;
    let y = -base.ascent + base.ascent.min(m.x_height * s);
    mark.translate(x, y);
    b.include(&mark);
    b.primitives.extend(mark.primitives);
    Ok(())
}
