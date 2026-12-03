use crate::parser::{always_limits, big_operator, limits_default};
use crate::{Accent, Class, Error, Kind, MatrixKind, Node, SourceRange, StyleMode, Variant};
use ratex_font::{FontId, get_char_metrics, get_global_metrics};
mod accents;
mod matrix;
mod stretch;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl Rect {
    pub fn contains(self, x: f64, y: f64) -> bool {
        self.width > 0.
            && self.height > 0.
            && x >= self.x
            && x <= self.x + self.width
            && y >= self.y
            && y <= self.y + self.height
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Primitive {
    Glyph {
        character: char,
        font: &'static str,
        size: f64,
        x_scale: f64,
        x: f64,
        baseline: f64,
    },
    Rule(Rect),
    /// A run containing text the bundled KaTeX fonts cannot draw. The host draws it
    /// at `size` em, left edge `x`, on `baseline`, with measured advance `width`.
    HostText {
        text: String,
        style: TextStyle,
        size: f64,
        x: f64,
        baseline: f64,
        width: f64,
    },
}
/// Face requested for host-drawn text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextStyle {
    #[default]
    Roman,
    Bold,
    Italic,
    BoldItalic,
}
/// Size of host-drawn text at a font size of 1 em.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
}
/// Supplied by the host to measure text the bundled metrics do not cover.
pub trait MeasureText {
    fn measure(&self, text: &str, style: TextStyle) -> TextMetrics;

    /// Measure a run at `size` em. Return metrics and fill the supplied UTF-8
    /// character starts with their horizontal positions, all in root em units.
    /// The default distributes the run's advance using individual character widths.
    fn measure_run(
        &self,
        text: &str,
        style: TextStyle,
        size: f64,
        starts: &mut [(usize, f64)],
    ) -> TextMetrics {
        let m = self.measure(text, style);
        let mut advance = 0.;
        if starts.len() > 1 {
            for ((_, x), c) in starts.iter_mut().zip(text.chars()) {
                *x = advance;
                let mut buf = [0; 4];
                advance += self.measure(c.encode_utf8(&mut buf), style).width.max(0.);
            }
        }
        let width = m.width * size;
        if advance > 0. {
            for (_, x) in starts {
                *x *= width / advance;
            }
        }
        TextMetrics {
            width,
            ascent: m.ascent * size,
            descent: m.descent * size,
        }
    }
}
/// Deterministic measure used without a host: 1 em per wide character, 0.5 em otherwise.
#[derive(Clone, Copy, Debug, Default)]
pub struct FallbackMeasure;
impl MeasureText for FallbackMeasure {
    fn measure(&self, text: &str, _: TextStyle) -> TextMetrics {
        TextMetrics {
            width: text
                .chars()
                .map(|c| if is_wide(c) { 1. } else { 0.5 })
                .sum(),
            ascent: 0.88,
            descent: 0.12,
        }
    }
}
fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}
fn needs_host_text(n: &Node) -> bool {
    matches!(n.kind, Kind::TextChar(c) if c != '\0' && get_char_metrics(FontId::MainRegular, c as u32).is_none())
}

fn plain_text(n: &Node) -> bool {
    matches!(n.kind, Kind::TextChar(c) if c != '\0')
}

fn append_host_text(b: &mut BoxNode, chars: &[Node], style: Style<'_>) {
    let face = match style.variant {
        Variant::Bold => TextStyle::Bold,
        Variant::Italic => TextStyle::Italic,
        Variant::BoldItalic => TextStyle::BoldItalic,
        _ => TextStyle::Roman,
    };
    let mut text = String::new();
    let mut starts = Vec::with_capacity(chars.len() + 1);
    for n in chars {
        let Kind::TextChar(c) = n.kind else {
            unreachable!()
        };
        starts.push((text.len(), 0.));
        text.push(c);
    }

    let size = style.scale();
    let m = style.measure.measure_run(&text, face, size, &mut starts);
    let width = m.width.max(0.);
    let ascent = m.ascent.max(0.);
    let descent = m.descent.max(0.);
    if b.kind == Kind::Text {
        // Each source character owns the interval between two shaped caret positions.
        let mut previous = 0.;
        for (_, x) in starts.iter_mut().skip(1) {
            *x = x.max(previous).min(width);
            previous = *x;
        }
        starts[0].1 = 0.;
        starts.push((text.len(), width));
        for (node, edges) in chars.iter().zip(starts.windows(2)) {
            let x = edges[0].1;
            let mut child = BoxNode::empty(node);
            child.width = edges[1].1 - x;
            child.ascent = ascent;
            child.descent = descent;
            child.bounds();
            child.translate(b.width + x, 0.);
            b.children.push(child);
        }
    }

    b.primitives.push(Primitive::HostText {
        text,
        style: face,
        size,
        x: b.width,
        baseline: 0.,
        width,
    });
    b.width += width;
    b.ascent = b.ascent.max(ascent);
    b.descent = b.descent.max(descent);
}

fn build_text(n: &Node, style: Style<'_>) -> Result<BoxNode, Error> {
    let mut b = BoxNode::empty(n);
    for group in n.children.chunk_by(|a, b| plain_text(a) == plain_text(b)) {
        if group.iter().any(needs_host_text) {
            append_host_text(&mut b, group, style);
            b.italic = 0.;
            continue;
        }
        for node in group {
            let mut child = build(node, style)?;
            if node.kind != Kind::Syntax {
                child.translate(b.width, 0.);
                b.width += child.width;
                b.include(&child);
                b.italic = child.italic;
            }
            b.children.push(child);
        }
    }
    b.bounds();
    Ok(b)
}
/// A positioned box, including syntax-only zero boxes and source-owned rules.
/// Children and primitives use absolute coordinates relative to the root baseline.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxNode {
    pub span: SourceRange,
    pub kind: Kind,
    pub rect: Rect,
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
    pub italic: f64,
    pub children: Vec<BoxNode>,
    pub primitives: Vec<Primitive>,
}
impl BoxNode {
    fn empty(n: &Node) -> Self {
        Self {
            span: n.span,
            kind: n.kind.clone(),
            rect: Rect::default(),
            width: 0.,
            ascent: 0.,
            descent: 0.,
            italic: 0.,
            children: vec![],
            primitives: vec![],
        }
    }
    fn bounds(&mut self) {
        self.rect = Rect {
            x: 0.,
            y: -self.ascent,
            width: self.width,
            height: self.ascent + self.descent,
        };
    }
    fn translate(&mut self, x: f64, y: f64) {
        self.rect.x += x;
        self.rect.y += y;
        for p in &mut self.primitives {
            match p {
                Primitive::Glyph {
                    x: gx, baseline, ..
                } => {
                    *gx += x;
                    *baseline += y;
                }
                Primitive::Rule(r) => {
                    r.x += x;
                    r.y += y;
                }
                Primitive::HostText {
                    x: tx, baseline, ..
                } => {
                    *tx += x;
                    *baseline += y;
                }
            }
        }
        for c in &mut self.children {
            c.translate(x, y);
        }
    }
    fn include(&mut self, c: &BoxNode) {
        self.ascent = self.ascent.max(-c.rect.y);
        self.descent = self.descent.max(c.rect.y + c.rect.height);
    }
    pub fn at_path(&self, path: &[usize]) -> Option<&Self> {
        let mut node = self;
        for &i in path {
            node = node.children.get(i)?;
        }
        Some(node)
    }
    /// Deepest painted box under a point, with stable reverse-paint-order tie breaking.
    pub fn hit_test(&self, x: f64, y: f64) -> Option<Vec<usize>> {
        if self.kind == Kind::Syntax {
            return None;
        }
        for (i, c) in self.children.iter().enumerate().rev() {
            if let Some(mut path) = c.hit_test(x, y) {
                path.insert(0, i);
                return Some(path);
            }
        }
        self.rect.contains(x, y).then(Vec::new)
    }
}
#[derive(Clone, Copy)]
struct Style<'a> {
    level: usize,
    display: bool,
    variant: Variant,
    /// Height of a `\middle` delimiter in the enclosing `\left`/`\right`; 0 when unknown.
    middle: f64,
    measure: &'a dyn MeasureText,
}
impl Style<'_> {
    fn scale(self) -> f64 {
        [1., 0.7, 0.5][self.level.min(2)]
    }
    fn script(self) -> Self {
        Self {
            level: (self.level + 1).min(2),
            display: false,
            ..self
        }
    }
    fn fraction(self) -> Self {
        if self.display {
            Self {
                display: false,
                ..self
            }
        } else {
            self.script()
        }
    }
}
/// Independent Appendix-G-inspired rules, using KaTeX's bundled metric tables.
/// Missing exact glyph metrics are an error: the caller should retain RaTeX/source.
pub fn layout(node: &Node, display: bool) -> Result<BoxNode, Error> {
    layout_with(node, display, &FallbackMeasure)
}
/// Like [`layout`], but characters without bundled metrics (CJK and the like in
/// `\text`) are measured by the host and emitted as [`Primitive::HostText`].
pub fn layout_with(
    node: &Node,
    display: bool,
    measure: &dyn MeasureText,
) -> Result<BoxNode, Error> {
    build(
        node,
        Style {
            level: 0,
            display,
            variant: Variant::Normal,
            middle: 0.,
            measure,
        },
    )
}
fn glyph(n: &Node, c: char, style: Style<'_>, forced: Option<FontId>) -> Result<BoxNode, Error> {
    let mut b = BoxNode::empty(n);
    if c == '\0' {
        return Ok(b);
    }
    if matches!(c, '≠' | '∉') {
        let mut equal = glyph(
            n,
            if c == '≠' { '=' } else { '∈' },
            style,
            Some(FontId::MainRegular),
        )?;
        let mut slash = glyph(n, '/', style, Some(FontId::MainRegular))?;
        slash.translate((equal.width - slash.width) / 2., 0.);
        equal.include(&slash);
        equal.primitives.extend(slash.primitives);
        equal.bounds();
        return Ok(equal);
    }
    if let Some(parts) = composite(c) {
        return composite_glyph(n, parts, style);
    }
    let greek = ('α'..='ω').contains(&c) || matches!(c, 'ϵ' | 'ϕ' | 'ϑ' | 'ϰ' | 'ϱ' | 'ϖ');
    let bold = matches!(style.variant, Variant::Bold | Variant::BoldItalic);
    let forced = forced.or_else(|| {
        greek.then_some(if bold {
            FontId::MathBoldItalic
        } else {
            FontId::MathItalic
        })
    });
    let font = match forced {
        Some(font) => font,
        None => variant_fonts(style.variant, c)
            .iter()
            .copied()
            .find(|&f| get_char_metrics(f, c as u32).is_some())
            .unwrap_or(FontId::MainRegular),
    };
    let m = get_char_metrics(font, c as u32).ok_or(Error {
        span: n.span,
        reason: "missing bundled glyph metric",
    })?;
    let s = style.scale();
    b.width = m.width * s;
    b.ascent = m.height.max(0.) * s;
    b.descent = m.depth.max(0.) * s;
    b.italic = m.italic * s;
    b.primitives.push(Primitive::Glyph {
        character: c,
        font: font.as_str(),
        size: s,
        x_scale: 1.,
        x: 0.,
        baseline: 0.,
    });
    b.bounds();
    Ok(b)
}
/// Fonts to try, in order, for a character under a font command.
/// The last candidates are the plain symbol fonts, so symbols stay upright.
fn variant_fonts(variant: Variant, c: char) -> [FontId; 3] {
    // Characters only the AMS font draws (and a few in both) keep their own font.
    let symbol = match ratex_font::symbols::get_symbol_by_codepoint(c, ratex_font::Mode::Math) {
        Some(info) if info.font == ratex_font::SymbolFont::Ams => FontId::AmsRegular,
        _ => FontId::MainRegular,
    };
    let other = if symbol == FontId::AmsRegular {
        FontId::MainRegular
    } else {
        FontId::AmsRegular
    };
    let letter = c.is_ascii_alphabetic();
    let upper = c.is_ascii_uppercase();
    let alnum = c.is_ascii_alphanumeric();
    let first = match variant {
        Variant::Normal if letter => FontId::MathItalic,
        Variant::Normal => symbol,
        Variant::Roman => FontId::MainRegular,
        Variant::Bold => FontId::MainBold,
        Variant::Italic if letter => FontId::MainItalic,
        Variant::BoldItalic if letter => FontId::MathBoldItalic,
        Variant::BoldItalic => FontId::MainBold,
        Variant::Calligraphic if upper => FontId::CaligraphicRegular,
        Variant::Blackboard if upper => FontId::AmsRegular,
        Variant::Fraktur if letter => FontId::FrakturRegular,
        Variant::SansSerif if alnum => FontId::SansSerifRegular,
        Variant::Script if upper => FontId::ScriptRegular,
        Variant::Typewriter if alnum => FontId::TypewriterRegular,
        // Lowercase blackboard, calligraphic and script letters have no glyph.
        Variant::Calligraphic | Variant::Blackboard | Variant::Script if letter => {
            FontId::MathItalic
        }
        _ => symbol,
    };
    [first, symbol, other]
}

/// Glyph strings for symbols TeX builds from several characters, as
/// (character, kern before in mu, advances). `\0` is only a kern.
type Parts = &'static [(char, f64, bool)];
fn composite(c: char) -> Option<Parts> {
    const JOIN: f64 = -3.;
    const COLON: f64 = -1.2;
    Some(match c {
        '≔' => &[(':', 0., true), ('=', COLON, true)],
        '≕' => &[('=', 0., true), (':', COLON, true)],
        '⩴' => &[(':', 0., true), (':', COLON, true), ('=', COLON, true)],
        '⟶' => &[('−', 0., true), ('→', JOIN, true)],
        '⟵' => &[('←', 0., true), ('−', JOIN, true)],
        '⟷' => &[('←', 0., true), ('→', JOIN, true)],
        '⟹' => &[('=', 0., true), ('⇒', JOIN, true)],
        '⟸' => &[('⇐', 0., true), ('=', JOIN, true)],
        '⟺' => &[('⇐', 0., true), ('⇒', JOIN, true)],
        '⟼' => &[('∣', 0., false), ('−', 0., true), ('→', JOIN, true)],
        '\u{e100}' => &[
            ('\0', 5., true),
            ('=', 0., true),
            ('⇒', JOIN, true),
            ('\0', 5., true),
        ],
        '\u{e101}' => &[
            ('\0', 5., true),
            ('⇐', 0., true),
            ('=', JOIN, true),
            ('\0', 5., true),
        ],
        '\u{e102}' => &[
            ('\0', 5., true),
            ('⇐', 0., true),
            ('⇒', JOIN, true),
            ('\0', 5., true),
        ],
        _ => return None,
    })
}
fn composite_glyph(n: &Node, parts: Parts, style: Style<'_>) -> Result<BoxNode, Error> {
    let s = style.scale();
    let mut b = BoxNode::empty(n);
    for &(c, kern, advance) in parts {
        let mut g = glyph(n, c, style, None)?;
        // Plain `=` and arrows come from the main font, never an italic variant.
        let x = b.width + kern * s / 18.;
        g.translate(x, 0.);
        if advance {
            b.width = x + g.width;
        }
        b.include(&g);
        b.primitives.extend(g.primitives);
    }
    b.bounds();
    Ok(b)
}
/// The class of an argument as amsmath's `\binrel@` sees it: braces around a lone atom do not hide it.
fn unbraced_class(n: &Node) -> Class {
    let mut atoms = n.semantic_children();
    match (&n.kind, atoms.next(), atoms.next()) {
        (Kind::Group | Kind::Row, Some(only), None) => unbraced_class(only),
        _ => class(n),
    }
}
fn class(n: &Node) -> Class {
    match n.kind {
        Kind::Symbol(_, c) => c,
        Kind::BigDelimiter(c, _) => c,
        Kind::Paren => Class::Inner,
        Kind::Expansion(ref inner) => {
            let mut atoms = inner.children.iter().filter(|c| c.kind != Kind::Syntax);
            match (atoms.next(), atoms.next()) {
                (Some(atom), None) => class(atom),
                _ => Class::Ord,
            }
        }
        Kind::Operator(..) | Kind::OperatorName { .. } => Class::Op,
        Kind::Fraction | Kind::GeneralFraction { .. } | Kind::Delimited | Kind::Matrix(_) => {
            Class::Inner
        }
        Kind::MathClass(c) => c,
        Kind::Arrow { .. } => Class::Rel,
        Kind::Stack { relation: true, .. } => Class::Rel,
        Kind::Stack { .. } => n
            .semantic_children()
            .nth(1)
            .map_or(Class::Ord, unbraced_class),
        Kind::Scripts { .. } | Kind::Style(_) | Kind::StyleSwitch(_) | Kind::Not => {
            n.semantic_children().next().map_or(Class::Ord, class)
        }
        _ => Class::Ord,
    }
}
fn build(n: &Node, style: Style<'_>) -> Result<BoxNode, Error> {
    if let Kind::Matrix(kind) = n.kind {
        return matrix::build_matrix(n, kind, style);
    }
    if n.kind != Kind::MatrixCell && n.children.iter().any(|c| c.kind == Kind::Tag) {
        return Err(Error {
            span: n.span,
            reason: "tag requires an environment cell",
        });
    }
    if n.children.iter().filter(|c| c.kind == Kind::Tag).count() > 1 {
        return Err(Error {
            span: n.span,
            reason: "duplicate tag",
        });
    }
    let s = style.scale();
    let m = get_global_metrics(style.level);
    if let Kind::Expansion(inner) = &n.kind {
        // The expansion's boxes have no source order: keep only its painted shapes.
        let laid = build(inner, style)?;
        let mut b = BoxNode::empty(n);
        fn paint(b: &BoxNode, out: &mut Vec<Primitive>) {
            out.extend(b.primitives.iter().cloned());
            for c in &b.children {
                paint(c, out);
            }
        }
        paint(&laid, &mut b.primitives);
        b.width = laid.width;
        b.ascent = laid.ascent;
        b.descent = laid.descent;
        b.italic = laid.italic;
        b.bounds();
        return Ok(b);
    }
    if let Kind::Space(mu) = n.kind {
        let mut b = BoxNode::empty(n);
        b.width = mu as f64 * s / 18.;
        return Ok(b);
    }
    if n.kind == Kind::Text && n.children.iter().any(needs_host_text) {
        return build_text(n, style);
    }
    if let Kind::TextChar(c) = n.kind {
        if needs_host_text(n) {
            let mut b = BoxNode::empty(n);
            append_host_text(&mut b, std::slice::from_ref(n), style);
            b.bounds();
            return Ok(b);
        }
        return glyph(n, c, style, Some(FontId::MainRegular));
    }
    if let Kind::Operator(name, _) = n.kind {
        let mut b = BoxNode::empty(n);
        for c in name.chars() {
            if c == '\u{2009}' {
                b.width += 3. * s / 18.;
                continue;
            }
            let mut letter = glyph(n, c, style, Some(FontId::MainRegular))?;
            letter.translate(b.width, 0.);
            b.width += letter.width;
            b.include(&letter);
            b.primitives.extend(letter.primitives);
        }
        b.bounds();
        return Ok(b);
    }
    if let Kind::Symbol(c, _) = n.kind {
        let font = if big_operator(c) {
            Some(if style.display {
                FontId::Size2Regular
            } else {
                FontId::Size1Regular
            })
        } else {
            None
        };
        let mut b = glyph(n, c, style, font)?;
        if font.is_some() {
            let shift = (b.ascent - b.descent) / 2. - m.axis_height * s;
            b.translate(0., shift);
            b.ascent -= shift;
            b.descent += shift;
            b.bounds();
        }
        return Ok(b);
    }
    let mut b = BoxNode::empty(n);
    if n.kind == Kind::Syntax {
        return Ok(b);
    }
    let child_style = match n.kind {
        Kind::Fraction => style.fraction(),
        Kind::GeneralFraction { display, .. } => Style {
            display: display.unwrap_or(style.display),
            ..style
        }
        .fraction(),
        Kind::Style(v) => Style {
            variant: v,
            ..style
        },
        Kind::OperatorName { .. } => Style {
            variant: Variant::Roman,
            ..style
        },
        Kind::StyleSwitch(mode) => match mode {
            StyleMode::Display => Style {
                level: 0,
                display: true,
                ..style
            },
            StyleMode::Text => Style {
                level: 0,
                display: false,
                ..style
            },
            StyleMode::Script => Style {
                level: 1,
                display: false,
                ..style
            },
            StyleMode::ScriptScript => Style {
                level: 2,
                display: false,
                ..style
            },
        },
        _ => style,
    };
    let semantic: Vec<_> = n
        .children
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind != Kind::Syntax)
        .map(|(i, _)| i)
        .collect();
    for (i, c) in n.children.iter().enumerate() {
        let cs = if (matches!(n.kind, Kind::Scripts { .. })
            && semantic.len() > 1
            && Some(&i) != semantic.first())
            || (matches!(n.kind, Kind::Stack { .. }) && Some(&i) == semantic.first())
            || (matches!(n.kind, Kind::Arrow { .. }) && semantic.contains(&i))
        {
            style.script()
        } else {
            child_style
        };
        b.children.push(build(c, cs)?);
    }
    match n.kind {
        Kind::Tag => {
            let left = glyph(n, '(', style, Some(FontId::MainRegular))?;
            let mut right = glyph(n, ')', style, Some(FontId::MainRegular))?;
            b.width = left.width;
            for &i in &semantic {
                b.children[i].translate(b.width, 0.);
                b.width += b.children[i].width;
            }
            right.translate(b.width, 0.);
            b.width += right.width;
            b.include(&left);
            b.include(&right);
            b.primitives.extend(left.primitives);
            b.primitives.extend(right.primitives);
        }
        Kind::Accent(accent) => accents::place(n, &mut b, semantic[0], accent, style)?,
        Kind::Delimited => {
            let body = semantic[1];
            let height =
                stretch::required(b.children[body].ascent, b.children[body].descent, style);
            if has_middle(&n.children[body]) {
                // `\middle` delimiters grow to the height of the whole group.
                b.children[body] = build(
                    &n.children[body],
                    Style {
                        middle: height,
                        ..child_style
                    },
                )?;
            }
            for i in [semantic[0], semantic[2]] {
                if let Kind::Symbol(c, _) = n.children[i].kind {
                    b.children[i] = stretch::delimiter(&n.children[i], c, height, style)?;
                }
            }
            for &i in &semantic {
                b.children[i].translate(b.width, 0.);
                b.width += b.children[i].width;
            }
        }
        Kind::BigDelimiter(_, size) => {
            let height = if size == 4 {
                if style.middle > 0. { style.middle } else { 1.2 }
            } else {
                [1.2, 1.8, 2.4, 3.0][usize::from(size)]
            };
            for &i in &semantic {
                if let Kind::Symbol(c, _) = n.children[i].kind {
                    b.children[i] = stretch::delimiter(&n.children[i], c, height, style)?;
                }
                b.children[i].translate(b.width, 0.);
                b.width += b.children[i].width;
            }
        }
        Kind::Fraction | Kind::GeneralFraction { .. } => {
            let (fs, binom) = match n.kind {
                Kind::GeneralFraction { display, binom } => (
                    Style {
                        display: display.unwrap_or(style.display),
                        ..style
                    },
                    binom,
                ),
                _ => (style, false),
            };
            let a = semantic[0];
            let d = semantic[1];
            let rule = m.default_rule_thickness * s;
            let axis = m.axis_height * s;
            let inner = b.children[a].width.max(b.children[d].width);
            let (up, down) = if binom {
                // No rule: TeX's \atop shifts, spread apart to a minimum clearance.
                let mut up = (if fs.display { m.num1 } else { m.num2 }) * s;
                let mut down = (if fs.display { m.denom1 } else { m.denom2 }) * s;
                let clearance = if fs.display { 7. } else { 3. } * rule;
                let gap = (up - b.children[a].descent) - (b.children[d].ascent - down);
                if gap < clearance {
                    up += (clearance - gap) / 2.;
                    down += (clearance - gap) / 2.;
                }
                (up, down)
            } else {
                let gap = if fs.display { 3. } else { 1. } * rule;
                let up = (if fs.display { m.num1 } else { m.num2 }) * s;
                let up = up.max(b.children[a].descent + axis + rule / 2. + gap);
                let down = (if fs.display { m.denom1 } else { m.denom2 }) * s;
                let down = down.max(b.children[d].ascent - axis + rule / 2. + gap);
                (up, down)
            };
            let (left, right) = if binom {
                let height = (if fs.display { m.delim1 } else { m.delim2 }) * s;
                (
                    Some(stretch::delimiter(n, '(', height, fs)?),
                    Some(stretch::delimiter(n, ')', height, fs)?),
                )
            } else {
                (None, None)
            };
            let lead = left.as_ref().map_or(0., |l| l.width);
            let body_width = inner + if binom { 0. } else { 0.24 * s };
            b.width = lead + body_width;
            let x = lead + (body_width - b.children[a].width) / 2.;
            b.children[a].translate(x, -up);
            let x = lead + (body_width - b.children[d].width) / 2.;
            b.children[d].translate(x, down);
            if !binom {
                b.primitives.push(Primitive::Rule(Rect {
                    x: 0.,
                    y: -axis - rule / 2.,
                    width: b.width,
                    height: rule,
                }));
            }
            if let Some(l) = left {
                b.include(&l);
                b.primitives.extend(l.primitives);
            }
            if let Some(mut r) = right {
                r.translate(b.width, 0.);
                b.width += r.width;
                b.include(&r);
                b.primitives.extend(r.primitives);
            }
        }
        Kind::Stack { over, .. } => {
            let (ann, base) = (semantic[0], semantic[1]);
            b.width = b.children[ann].width.max(b.children[base].width);
            let (base_ascent, base_descent) = (b.children[base].ascent, b.children[base].descent);
            let x = (b.width - b.children[base].width) / 2.;
            b.children[base].translate(x, 0.);
            let y = if over {
                -(base_ascent + b.children[ann].descent + m.big_op_spacing1 * s + 0.12 * s)
            } else {
                base_descent + b.children[ann].ascent + m.big_op_spacing2 * s + 0.12 * s
            };
            let x = (b.width - b.children[ann].width) / 2.;
            b.children[ann].translate(x, y);
        }
        Kind::Arrow { right, under } => {
            let (low, high) = if under {
                (Some(semantic[0]), semantic[1])
            } else {
                (None, semantic[0])
            };
            let label = low
                .map_or(0., |i| b.children[i].width)
                .max(b.children[high].width);
            let arrow = accents::arrow(n, (label + 0.8 * s).max(1.5 * s), right, style)?;
            b.width = arrow.width;
            let x = (b.width - b.children[high].width) / 2.;
            let y = -(arrow.ascent + 0.08 * s + b.children[high].descent);
            b.children[high].translate(x, y);
            if let Some(i) = low {
                let x = (b.width - b.children[i].width) / 2.;
                let y = arrow.descent + 0.08 * s + b.children[i].ascent;
                b.children[i].translate(x, y);
            }
            b.include(&arrow);
            b.primitives.extend(arrow.primitives);
        }
        Kind::Not => {
            let a = semantic[0];
            b.width = b.children[a].width;
            b.italic = b.children[a].italic;
            let mut slash = glyph(n, '/', style, Some(FontId::MainRegular))?;
            slash.translate((b.width - slash.width) / 2., 0.);
            b.include(&slash);
            b.primitives.extend(slash.primitives);
        }
        Kind::Boxed => {
            let a = semantic[0];
            let pad = 0.3 * s;
            let t = 0.04 * s;
            let inset = pad + t;
            b.children[a].translate(inset, 0.);
            let width = b.children[a].width + 2. * inset;
            let ascent = b.children[a].ascent + inset;
            let descent = b.children[a].descent + inset;
            for (x, y, w, h) in [
                (0., -ascent, width, t),
                (0., descent - t, width, t),
                (0., -ascent, t, ascent + descent),
                (width - t, -ascent, t, ascent + descent),
            ] {
                b.primitives.push(Primitive::Rule(Rect {
                    x,
                    y,
                    width: w,
                    height: h,
                }));
            }
            b.width = width;
            b.ascent = ascent;
            b.descent = descent;
        }
        Kind::Root => {
            let i = semantic[0];
            let h = b.children[i].ascent + b.children[i].descent;
            let rule = m.sqrt_rule_thickness * s;
            let phi = if style.display { m.x_height * s } else { rule };
            let mut clearance = rule + phi / 4.;
            let mut radical = stretch::delimiter(n, '√', h + clearance + rule, style)?;
            // TeX distributes excess glyph height into the gap above the body.
            clearance += (radical.rect.height - h - clearance - rule).max(0.) / 2.;
            let top = -b.children[i].ascent - clearance - rule;
            let dy = top + radical.ascent;
            radical.translate(0., dy);
            let x = radical.width;
            b.children[i].translate(x, 0.);
            b.width = x + b.children[i].width + 0.08 * s;
            b.primitives.extend(radical.primitives);
            b.primitives.push(Primitive::Rule(Rect {
                x: x - 0.03 * s,
                y: top,
                width: b.width - x + 0.03 * s,
                height: rule,
            }));
            b.ascent = (-top).max(-radical.rect.y);
            b.descent = (radical.rect.y + radical.rect.height).max(0.);
        }
        Kind::Scripts { limits, .. } if semantic.len() > 1 => {
            let base = semantic[0];
            let upper = semantic
                .iter()
                .copied()
                .skip(1)
                .find(|&i| matches!(b.children[i].kind, Kind::Scripts { sup: true, .. }));
            let lower = semantic
                .iter()
                .copied()
                .skip(1)
                .find(|&i| matches!(b.children[i].kind, Kind::Scripts { sub: true, .. }));
            let bw = b.children[base].width;
            if limits.unwrap_or(
                always_limits(&n.children[base])
                    || (style.display && limits_default(&n.children[base])),
            ) {
                b.width = semantic
                    .iter()
                    .map(|&i| b.children[i].width)
                    .fold(0., f64::max);
                let base_ascent = b.children[base].ascent;
                let base_descent = b.children[base].descent;
                b.children[base].translate((b.width - bw) / 2., 0.);
                if let Some(i) = upper {
                    let y =
                        -(base_ascent + b.children[i].descent + m.big_op_spacing1 * s + 0.12 * s);
                    let x = (b.width - b.children[i].width) / 2.;
                    b.children[i].translate(x, y);
                }
                if let Some(i) = lower {
                    let y = base_descent + b.children[i].ascent + m.big_op_spacing2 * s + 0.12 * s;
                    let x = (b.width - b.children[i].width) / 2.;
                    b.children[i].translate(x, y);
                }
            } else {
                let mut up = (if style.display { m.sup1 } else { m.sup2 }) * s;
                let mut down = (if upper.is_some() { m.sub2 } else { m.sub1 }) * s;
                up = up.max(b.children[base].ascent - m.sup_drop * s);
                down = down.max(b.children[base].descent + m.sub_drop * s);
                if let Some(i) = upper {
                    up = up.max(b.children[i].descent + 0.25 * m.x_height * s);
                }
                if let Some(i) = lower {
                    down = down.max(b.children[i].ascent - 0.8 * m.x_height * s);
                }
                if let (Some(u), Some(l)) = (upper, lower) {
                    let gap = up + down - b.children[u].descent - b.children[l].ascent;
                    down += (4. * m.default_rule_thickness * s - gap).max(0.);
                }
                b.width = bw;
                for (which, y, italic) in [(upper, -up, b.children[base].italic), (lower, down, 0.)]
                {
                    if let Some(i) = which {
                        b.children[i].translate(bw + italic, y);
                        b.width = b.width.max(bw + italic + b.children[i].width + 0.05 * s);
                    }
                }
            }
        }
        _ => {
            // Each atom has a left and a right class; a paren unit is open on the
            // left and closed on the right, like the flat symbols it replaces.
            let mut classes: Vec<(Class, Class)> = semantic
                .iter()
                .filter(|&&i| !matches!(n.children[i].kind, Kind::Space(_) | Kind::Tag))
                .map(|&i| match n.children[i].kind {
                    Kind::Paren => (Class::Open, Class::Close),
                    _ => (class(&n.children[i]), class(&n.children[i])),
                })
                .collect();
            // TeX reclassifies unary/trailing binary operators as ordinary atoms.
            for j in 0..classes.len() {
                if classes[j].0 == Class::Bin
                    && (j == 0
                        || matches!(
                            classes[j - 1].1,
                            Class::Bin | Class::Op | Class::Rel | Class::Open | Class::Punct
                        )
                        || j + 1 == classes.len()
                        || matches!(classes[j + 1].0, Class::Rel | Class::Close | Class::Punct))
                {
                    classes[j] = (Class::Ord, Class::Ord);
                }
            }
            let mut j = 0;
            for &i in &semantic {
                if n.children[i].kind == Kind::Tag {
                    continue;
                }
                if matches!(n.children[i].kind, Kind::Space(_)) {
                    b.children[i].translate(b.width, 0.);
                    b.width += b.children[i].width;
                    continue;
                }
                if j > 0 && child_style.level == 0 {
                    b.width += spacing(classes[j - 1].1, classes[j].0) * child_style.scale() / 18.;
                }
                b.children[i].translate(b.width, 0.);
                b.width += b.children[i].width;
                j += 1;
            }
            if let Some(&i) = semantic.last() {
                b.italic = b.children[i].italic;
            }
        }
    }
    // Every source-owned box includes its positioned children's geometry.
    for c in &b.children {
        b.ascent = b.ascent.max(-c.rect.y);
        b.descent = b.descent.max(c.rect.y + c.rect.height);
    }
    b.bounds();
    Ok(b)
}
/// Whether a `\middle` delimiter sits anywhere below this node.
fn has_middle(n: &Node) -> bool {
    match &n.kind {
        Kind::BigDelimiter(_, 4) => true,
        Kind::Expansion(inner) => has_middle(inner),
        Kind::Delimited => false,
        _ => n.children.iter().any(has_middle),
    }
}
fn spacing(a: Class, b: Class) -> f64 {
    use Class::*;
    // mu table for ordinary, operator, binary, relation, open, close, punctuation, inner.
    const T: [[u8; 8]; 8] = [
        [0, 3, 4, 5, 0, 0, 0, 3],
        [3, 3, 0, 5, 0, 0, 0, 3],
        [4, 4, 0, 0, 4, 0, 0, 4],
        [5, 5, 0, 0, 5, 0, 0, 5],
        [0, 0, 0, 0, 0, 0, 0, 0],
        [0, 3, 4, 5, 0, 0, 0, 3],
        [3, 3, 0, 3, 3, 3, 3, 3],
        [3, 3, 4, 5, 3, 0, 3, 3],
    ];
    let idx = |c| match c {
        Ord => 0,
        Op => 1,
        Bin => 2,
        Rel => 3,
        Open => 4,
        Close => 5,
        Punct => 6,
        Inner => 7,
    };
    T[idx(a)][idx(b)] as f64
}
