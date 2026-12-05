use std::{borrow::Cow, collections::HashMap, rc::Rc};

use gpui_kit::{
    canvas, fill, font, point, px, size, App, Bounds, FillOptions, FillRule, Font, FontStyle,
    FontWeight, Hsla, IntoElement, Path, PathBuilder, PathStyle, Pixels, Point, Rgba, ShapedLine,
    SharedString, Size, Styled, TextAlign, TextRun, Window,
};
use ratex_layout::{layout, to_display_list, validate_layout, LayoutOptions};
use ratex_types::{
    color::Color, display_item::DisplayItem, math_style::MathStyle, path_command::PathCommand,
};

pub(super) fn register_fonts(cx: &App) {
    let fonts = [
        "AMS-Regular",
        "Caligraphic-Bold",
        "Caligraphic-Regular",
        "Fraktur-Bold",
        "Fraktur-Regular",
        "Main-Bold",
        "Main-BoldItalic",
        "Main-Italic",
        "Main-Regular",
        "Math-BoldItalic",
        "Math-Italic",
        "SansSerif-Bold",
        "SansSerif-Italic",
        "SansSerif-Regular",
        "Script-Regular",
        "Size1-Regular",
        "Size2-Regular",
        "Size3-Regular",
        "Size4-Regular",
        "Typewriter-Regular",
    ];
    let data = fonts
        .iter()
        .map(|name| {
            ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf")).expect("bundled KaTeX font")
        })
        .collect();
    if let Err(error) = cx.text_system().add_fonts(data) {
        eprintln!("KaTeX フォントを登録できない: {error:#}");
    }
}

fn glyph_font(name: &str) -> Font {
    let (family, variant) = name.split_once('-').unwrap_or(("Main", "Regular"));
    if matches!(family, "CJK" | "Emoji") {
        return font("KaTeX_Main");
    }
    let mut font = font(format!("KaTeX_{family}"));
    if variant.starts_with("Bold") {
        font.weight = FontWeight::BOLD;
    }
    if variant.ends_with("Italic") {
        font.style = FontStyle::Italic;
    }
    font
}

fn hsla(color: Color) -> Hsla {
    Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
    .into()
}

pub(crate) struct HostTextMeasure<'a> {
    window: &'a Window,
    font: Font,
    font_size: f32,
    color: Hsla,
}

impl<'a> HostTextMeasure<'a> {
    pub(crate) fn new(window: &'a Window, font: Font, font_size: f32, color: Hsla) -> Self {
        Self { window, font, font_size, color }
    }

    fn shape(&self, text: &str, style: sudare_math::TextStyle, size: f64) -> (ShapedLine, TextRun) {
        use sudare_math::TextStyle;
        let mut font = self.font.clone();
        if matches!(style, TextStyle::Bold | TextStyle::BoldItalic) {
            font.weight = FontWeight::BOLD;
        }
        if matches!(style, TextStyle::Italic | TextStyle::BoldItalic) {
            font.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: text.len(),
            font,
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let size = px(size as f32 * self.font_size);
        let line = self.window.text_system().shape_line(
            SharedString::from(text.to_owned()),
            size,
            std::slice::from_ref(&run),
            None,
        );
        (line, run)
    }
}

impl sudare_math::MeasureText for HostTextMeasure<'_> {
    fn measure(&self, text: &str, style: sudare_math::TextStyle) -> sudare_math::TextMetrics {
        self.measure_run(text, style, 1., &mut [])
    }

    fn measure_run(
        &self,
        text: &str,
        style: sudare_math::TextStyle,
        size: f64,
        starts: &mut [(usize, f64)],
    ) -> sudare_math::TextMetrics {
        let (line, _) = self.shape(text, style, size);
        let em = |value: Pixels| f64::from(f32::from(value)) / f64::from(self.font_size);
        let mut glyphs = line.runs.iter().flat_map(|run| &run.glyphs).peekable();
        for (byte, x) in starts {
            while glyphs.peek().is_some_and(|glyph| glyph.index < *byte) {
                glyphs.next();
            }
            *x = em(glyphs.peek().map_or(line.width(), |glyph| glyph.position.x));
        }
        sudare_math::TextMetrics {
            width: em(line.width()),
            ascent: em(line.ascent),
            descent: em(line.descent),
        }
    }
}

enum Draw {
    Glyph(GlyphPaint),
    HostText {
        line: ShapedLine,
        run: TextRun,
        baseline: Point<Pixels>,
    },
    Quad(Bounds<Pixels>, Hsla),
    Rule {
        bounds: Bounds<Pixels>,
        color: Hsla,
        dashed: bool,
    },
    Path(Path<Pixels>, Hsla),
}

fn paint_host_text(line: &ShapedLine, baseline: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let _ = line.paint(
        baseline - point(px(0.), line.ascent),
        line.ascent + line.descent,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

enum GlyphPaint {
    Text {
        line: ShapedLine,
        top: Point<Pixels>,
    },
    Outline(Path<Pixels>, Hsla),
}

#[derive(Default)]
pub(crate) struct GlyphFonts(HashMap<String, GlyphFont>);

struct GlyphFont {
    font: Font,
    id: gpui_kit::FontId,
    primary_loaded: bool,
    outline_face: Option<ttf_parser::Face<'static>>,
}

impl GlyphFont {
    fn new(name: &str, window: &Window) -> Self {
        let font = glyph_font(name);
        let text = window.text_system();
        let id = text.resolve_font(&font);
        // Some GPUI backends reject sparse fonts as primary text faces.
        // Their outlines still give us the exact delimiter or symbol.
        let primary_loaded = text
            .get_font_for_id(id)
            .is_some_and(|resolved| resolved.family == font.family);
        let outline_face = match ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf")) {
            Some(Cow::Borrowed(bytes)) => ttf_parser::Face::parse(bytes, 0).ok(),
            _ => None,
        };
        Self {
            font,
            id,
            primary_loaded,
            outline_face,
        }
    }

    fn paint_at(
        &self,
        character: char,
        baseline: Point<Pixels>,
        size: Pixels,
        color: Hsla,
        window: &Window,
    ) -> GlyphPaint {
        if !self.primary_loaded {
            if let Some(path) = self.outline(character, baseline, size) {
                return GlyphPaint::Outline(path, color);
            }
        }
        let text = character.to_string();
        let line = window.text_system().shape_line(
            text.clone().into(),
            size,
            &[TextRun {
                len: text.len(),
                font: self.font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        if self.primary_loaded && line.runs.iter().any(|run| run.font_id != self.id) {
            // Keep the text system's pixel hinting for very thin outlines,
            // such as a minus sign in a superscript.
            if let Some(path) =
                self.outline(character, baseline, size).filter(|path| {
                    path.bounds.size.height >= px(1.) && path.bounds.size.width >= px(1.)
                })
            {
                return GlyphPaint::Outline(path, color);
            }
        }
        let top = baseline - point(px(0.), line.ascent);
        GlyphPaint::Text { line, top }
    }

    fn outline(
        &self,
        character: char,
        baseline: Point<Pixels>,
        size: Pixels,
    ) -> Option<Path<Pixels>> {
        self.scaled_outline(character, baseline, size, 1.)
    }

    fn scaled_outline(
        &self,
        character: char,
        baseline: Point<Pixels>,
        size: Pixels,
        x_scale: f32,
    ) -> Option<Path<Pixels>> {
        let face = self.outline_face.as_ref()?;
        let glyph = face.glyph_index(character)?;
        let unit = size / f32::from(face.units_per_em());
        let mut outline = GlyphOutline {
            path: PathBuilder::fill().with_style(PathStyle::Fill(
                FillOptions::default().with_fill_rule(FillRule::NonZero),
            )),
            baseline,
            unit,
            x_scale,
        };
        face.outline_glyph(glyph, &mut outline)?;
        outline.path.build().ok()
    }
}

/// Adapts an embedded TrueType outline (y up) to a GPUI path (y down).
struct GlyphOutline {
    path: PathBuilder,
    baseline: Point<Pixels>,
    unit: Pixels,
    x_scale: f32,
}

impl GlyphOutline {
    fn point(&self, x: f32, y: f32) -> Point<Pixels> {
        self.baseline + point(self.unit * x * self.x_scale, -self.unit * y)
    }
}

impl ttf_parser::OutlineBuilder for GlyphOutline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.point(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.point(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.path.curve_to(self.point(x, y), self.point(x1, y1));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.path
            .cubic_bezier_to(self.point(x, y), self.point(x1, y1), self.point(x2, y2));
    }
    fn close(&mut self) {
        self.path.close();
    }
}

pub(crate) struct Formula {
    pub size: Size<Pixels>,
    pub baseline: Pixels,
    draw: Vec<Draw>,
}

impl Formula {
    pub(crate) fn from_sudare(
        root: &sudare_math::BoxNode,
        text_measure: &HostTextMeasure<'_>,
        fonts: &mut GlyphFonts,
    ) -> Option<Self> {
        use sudare_math::Primitive;

        let HostTextMeasure { window, font_size, color, .. } = *text_measure;
        let em = |value: f64| px(value as f32 * font_size);
        let padding = px((font_size / 16.).max(1.));
        let baseline = padding + em(root.ascent);
        let position = |x, y| point(padding + em(x), baseline + em(y));
        let mut formula = Self {
            size: size(em(root.width) + 2. * padding, baseline + em(root.descent) + padding),
            baseline,
            draw: Vec::new(),
        };
        let mut boxes = vec![root];
        while let Some(node) = boxes.pop() {
            boxes.extend(node.children.iter().rev());
            for primitive in &node.primitives {
                let draw = match *primitive {
                    Primitive::Glyph { character, font, size, x_scale, x, baseline } => {
                        let face = fonts.0.entry(font.to_owned())
                            .or_insert_with(|| GlyphFont::new(font, window));
                        let origin = position(x, baseline);
                        let path = face.scaled_outline(character, origin, em(size), x_scale as f32)?;
                        Draw::Path(path, color)
                    }
                    Primitive::Rule(rect) => Draw::Rule {
                        bounds: Bounds::new(
                            position(rect.x, rect.y),
                            size(em(rect.width), em(rect.height)),
                        ),
                        color,
                        dashed: false,
                    },
                    Primitive::HostText { ref text, style, size, x, baseline, .. } => {
                        let (line, run) = text_measure.shape(text, style, size);
                        Draw::HostText { line, run, baseline: position(x, baseline) }
                    }
                };
                formula.draw.push(draw);
            }
        }
        (!formula.draw.is_empty()).then_some(formula)
    }

    /// Paint a Sudare formula into its reserved source footprint.
    pub(crate) fn paint_sudare(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        if bounds.size == self.size {
            self.paint(bounds.origin, window, cx);
            return;
        }
        let scale = f32::from(bounds.size.width) / f32::from(self.size.width);
        for command in &self.draw {
            match command {
                Draw::Path(path, color) => {
                    let mut path = path.clone();
                    path.bounds = Bounds::new(path.bounds.origin.map(|coordinate| coordinate * scale), path.bounds.size.map(|dimension| dimension * scale));
                    for vertex in &mut path.vertices {
                        vertex.xy_position = vertex.xy_position.map(|coordinate| coordinate * scale) + bounds.origin;
                    }
                    path.bounds.origin += bounds.origin;
                    window.paint_path(path, *color);
                }
                Draw::HostText { line, run, baseline } => {
                    let scaled = window.text_system().shape_line(
                        line.text.clone(),
                        line.font_size * scale,
                        std::slice::from_ref(run),
                        None,
                    );
                    paint_host_text(&scaled, bounds.origin + baseline.map(|value| value * scale), window, cx);
                }
                Draw::Rule { bounds: rule, color, .. } => {
                    let mut rule = Bounds::new(bounds.origin + rule.origin.map(|coordinate| coordinate * scale), rule.size.map(|dimension| dimension * scale));
                    rule.size.height = rule.size.height.max(px(1. / window.scale_factor()));
                    window.paint_quad(fill(rule, *color));
                }
                _ => {}
            }
        }
    }

    pub fn element(self: Rc<Self>) -> impl IntoElement {
        let size = self.size;
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| self.paint(bounds.origin, window, cx),
        )
        .w(size.width)
        .h(size.height)
        .flex_shrink_0()
    }


    pub fn new(
        nodes: &[ratex_parser::ParseNode],
        font_size: f32,
        rgba: Rgba,
        display: bool,
        window: &Window,
        fonts: &mut GlyphFonts,
    ) -> Option<Self> {
        let options = LayoutOptions {
            style: if display {
                MathStyle::Display
            } else {
                MathStyle::Text
            },
            color: Color::new(rgba.r, rgba.g, rgba.b, rgba.a),
            ..Default::default()
        };
        let laid_out = layout(nodes, &options);
        validate_layout(&laid_out).ok()?;
        let list = to_display_list(&laid_out);
        let em = |value: f64| px(value as f32 * font_size);
        // Leave room for italic overhang and subpixel antialiasing.
        let padding = px((font_size / 16.0).max(1.0));
        let position = |x, y| point(padding + em(x), padding + em(y));
        let mut formula = Self {
            size: size(
                em(list.width).max(px(0.)) + 2. * padding,
                em(list.total_height()) + 2. * padding,
            ),
            baseline: padding + em(list.height),
            draw: Vec::with_capacity(list.items.len()),
        };
        for item in list.items {
            match item {
                DisplayItem::GlyphPath {
                    x,
                    y,
                    scale,
                    font,
                    char_code,
                    color,
                } => {
                    let character = char::from_u32(char_code)?;
                    let glyph_size = em(scale);
                    let baseline = position(x, y);
                    let glyph_font = fonts
                        .0
                        .entry(font.clone())
                        .or_insert_with(|| GlyphFont::new(&font, window));
                    let paint = glyph_font.paint_at(character, baseline, glyph_size, hsla(color), window);
                    formula.draw.push(Draw::Glyph(paint));
                }
                DisplayItem::Line {
                    x,
                    y,
                    width,
                    thickness,
                    color,
                    dashed,
                } => {
                    let height = em(thickness);
                    let bounds = Bounds::new(
                        position(x, y) - point(px(0.), height / 2.),
                        size(em(width), height),
                    );
                    formula.draw.push(Draw::Rule {
                        bounds,
                        color: hsla(color),
                        dashed,
                    });
                }
                DisplayItem::Rect {
                    x,
                    y,
                    width,
                    height,
                    color,
                } => {
                    formula.draw.push(Draw::Quad(
                        Bounds::new(position(x, y), size(em(width), em(height))),
                        hsla(color),
                    ));
                }
                DisplayItem::Path {
                    x,
                    y,
                    commands,
                    fill,
                    color,
                } => {
                    let origin = position(x, y);
                    // As in RaTeX's renderer, filled subpaths are composited independently.
                    let mut starts = vec![0];
                    if fill {
                        starts.extend(commands.iter().enumerate().skip(1).filter_map(
                            |(index, cmd)| {
                                matches!(cmd, PathCommand::MoveTo { .. }).then_some(index)
                            },
                        ));
                    }
                    starts.push(commands.len());
                    for range in starts.windows(2) {
                        let path = build_path(&commands[range[0]..range[1]], fill, origin, em)?;
                        formula.draw.push(Draw::Path(path, hsla(color)));
                    }
                }
            }
        }
        Some(formula)
    }

    pub(super) fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        for draw in &self.draw {
            match draw {
                Draw::Glyph(paint) => {
                    match paint {
                        GlyphPaint::Text { line, top } => {
                            let _ = line.paint(
                                origin + *top,
                                line.ascent + line.descent,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                        GlyphPaint::Outline(path, color) => {
                            paint_path(path, origin, *color, window)
                        }
                    }
                }
                Draw::HostText { line, baseline, .. } => {
                    paint_host_text(line, origin + *baseline, window, cx);
                }
                Draw::Quad(bounds, color) => {
                    window.paint_quad(fill(
                        Bounds::new(origin + bounds.origin, bounds.size),
                        *color,
                    ));
                }
                Draw::Rule {
                    bounds,
                    color,
                    dashed,
                } => {
                    let mut bounds = *bounds;
                    // Keep thin rules visible on the active display without
                    // baking device pixel ratio into the cached layout.
                    let height = bounds.size.height.max(px(1. / window.scale_factor()));
                    bounds.origin += origin;
                    bounds.origin.y -= (height - bounds.size.height) / 2.;
                    bounds.size.height = height;
                    if *dashed {
                        paint_dashes(bounds, *color, window);
                    } else {
                        window.paint_quad(fill(bounds, *color));
                    }
                }
                Draw::Path(path, color) => {
                    let mut bounds = path.bounds;
                    let pixel = px(1. / window.scale_factor());
                    // A stretched vertical delimiter can be narrower than a
                    // device pixel and disappear at some horizontal positions.
                    if bounds.size.width > px(0.) && bounds.size.width < pixel
                        && bounds.size.height >= pixel * 4.
                    {
                        bounds.origin += origin;
                        bounds.origin.x -= (pixel - bounds.size.width) / 2.;
                        bounds.size.width = pixel;
                        window.paint_quad(fill(bounds, *color));
                    } else {
                        paint_path(path, origin, *color, window);
                    }
                }
            }
        }
    }
}

fn paint_path(path: &Path<Pixels>, origin: Point<Pixels>, color: Hsla, window: &mut Window) {
    let mut path = path.clone();
    path.bounds.origin += origin;
    for vertex in &mut path.vertices {
        vertex.xy_position += origin;
    }
    window.paint_path(path, color);
}

fn build_path(
    commands: &[PathCommand],
    fill: bool,
    origin: Point<Pixels>,
    em: impl Fn(f64) -> Pixels,
) -> Option<Path<Pixels>> {
    let mut path = if fill {
        PathBuilder::fill()
    } else {
        PathBuilder::stroke(px(1.5))
    };
    let p = |x, y| origin + point(em(x), em(y));
    for command in commands {
        match *command {
            PathCommand::MoveTo { x, y } => path.move_to(p(x, y)),
            PathCommand::LineTo { x, y } => path.line_to(p(x, y)),
            PathCommand::QuadTo { x1, y1, x, y } => path.curve_to(p(x, y), p(x1, y1)),
            PathCommand::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                path.cubic_bezier_to(p(x, y), p(x1, y1), p(x2, y2));
            }
            PathCommand::Close => path.close(),
        }
    }
    path.build().ok()
}

fn paint_dashes(bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let left = bounds.left();
    let right = bounds.right();
    let y = bounds.top();
    let dash = bounds.size.height * 4.;
    let period = 2. * dash;
    let clip = window.content_mask().bounds;
    // Begin at the first dash that can intersect the visible area.
    let first = (f32::from((clip.left() - left) / period)).floor().max(0.);
    let count = (f32::from((clip.right().min(right) - left) / period)).ceil() - first;
    for index in 0..count as usize {
        let x = left + period * (first + index as f32);
        window.paint_quad(fill(
            Bounds::new(point(x, y), size(dash.min(right - x), bounds.size.height)),
            color,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext, Context, Render};
    use sudare_math::{Kind, Primitive};

    struct TestView;

    impl Render for TestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui_kit::div()
        }
    }

    #[test]
    fn host_text_width_matches_the_paint_line_at_math_and_script_sizes() {
        crate::test_app::headless().run(|cx| {
            let window = cx
                .open_window(
                    gpui_kit::WindowOptions { show: false, ..Default::default() },
                    |_, cx| cx.new(|_| TestView),
                )
                .unwrap();
            window
                .update(cx, |_, window, cx| {
                    register_fonts(cx);
                    let font_size = 17.;
                    let measure = HostTextMeasure::new(
                        window,
                        font("sans-serif"),
                        font_size,
                        window.text_style().color,
                    );
                    for (source, size) in [
                        (r"\text{AV日本語}", 1.),
                        (r"x^{\mbox{AV日本語}}", 0.7),
                        (r"\frac{\textrm{AV日本語}}{2}", 1.),
                    ] {
                        let root = sudare_math::layout_with(
                            &sudare_math::parse(source).unwrap(),
                            true,
                            &measure,
                        )
                        .unwrap();
                        let formula =
                            Formula::from_sudare(&root, &measure, &mut GlyphFonts::default())
                                .unwrap();
                        let mut boxes = vec![&root];
                        let mut measured = None;
                        let mut japanese = None;
                        while let Some(node) = boxes.pop() {
                            boxes.extend(&node.children);
                            if node.kind == Kind::TextChar('日') {
                                japanese = Some(node.rect);
                            }
                            for primitive in &node.primitives {
                                if let Primitive::HostText { width, baseline, .. } = primitive {
                                    assert!(measured.replace((*width, *baseline, node.rect.x)).is_none());
                                }
                            }
                        }
                        let (width, baseline, left) = measured.unwrap();
                        let mut paint_lines = formula.draw.iter().filter_map(|command| match command {
                            Draw::HostText { line, run, baseline } => Some((line, run, baseline)),
                            _ => None,
                        });
                        let (line, run, at) = paint_lines.next().unwrap();
                        assert!(paint_lines.next().is_none());
                        assert_eq!(line.text.as_ref(), "AV日本語");
                        assert_eq!(line.font_size, px(font_size * size));
                        assert!(width > 0.);
                        assert!((f64::from(f32::from(line.width())) - width * f64::from(font_size)).abs() < 1e-5);
                        assert_eq!(at.y, formula.baseline + px(baseline as f32 * font_size));

                        // Selection edges use the same shaped positions as the paint line.
                        let rect = japanese.unwrap();
                        let em = |pixels: Pixels| f64::from(f32::from(pixels)) / f64::from(font_size);
                        assert!((rect.x - left - em(line.x_for_index(2))).abs() < 1e-6);
                        assert!((rect.x + rect.width - left - em(line.x_for_index(5))).abs() < 1e-6);
                        assert_eq!(run.font.family.as_ref(), "sans-serif");
                    }
                })
                .unwrap();
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}
