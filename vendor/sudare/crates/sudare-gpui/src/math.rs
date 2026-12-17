// Adapted from fuzukue's crates/fuzukue/src/math/glyphs.rs under MIT.
// Copyright (c) 2026 the fuzukue contributors. See LICENSES/fuzukue-MIT.txt.

use std::{borrow::Cow, collections::HashMap, rc::Rc};

use gpui_kit::{
    App, Bounds, FillOptions, FillRule, Font, FontStyle, FontWeight, Hsla, Path, PathBuilder,
    PathStyle, Pixels, Point, Rgba, ShapedLine, Size, TextAlign, TextRun, Window, fill, font,
    point, px, size,
};
use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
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
        eprintln!("Could not register KaTeX fonts: {error:#}");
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

enum Draw {
    Glyph(GlyphPaint),
    Quad(Bounds<Pixels>, Hsla),
    Rule {
        bounds: Bounds<Pixels>,
        color: Hsla,
        dashed: bool,
    },
    Path(Path<Pixels>, Hsla),
}

enum GlyphPaint {
    Text {
        // ShapedLine has a large inline decoration buffer. Only platform
        // fallback needs it, not every outline in every formula.
        line: Box<ShapedLine>,
        top: Point<Pixels>,
    },
    Outline(Rc<Path<Pixels>>, Point<Pixels>, Hsla),
}

// One editor owns both maps. Reclaim them together so that formulas cannot
// pin evicted outlines. Account for each shared mesh once. Entry limits also
// bound map overhead and negative results, including unsupported formulas.
const MAX_FORMULAS: usize = 2048;
const MAX_GLYPHS: usize = 1024;
const MAX_FORMULA_BYTES: usize = 8 << 20;
const MAX_OUTLINE_BYTES: usize = 8 << 20;

#[derive(PartialEq, Eq, Hash)]
struct FormulaKey {
    expanded: String,
    size: u32,
    display: bool,
    ink: [u32; 4],
}

#[derive(Default)]
pub(super) struct MathCache {
    formulas: HashMap<FormulaKey, Option<Rc<Formula>>>,
    bytes: usize,
    fonts: GlyphFonts,
}

impl MathCache {
    pub fn formula(
        &mut self,
        body: &str,
        size: f32,
        ink: Rgba,
        display: bool,
        window: &Window,
    ) -> Option<Rc<Formula>> {
        // Projection has already expanded scoped macros. Source spans,
        // equation numbers and alignment are properties of the occurrence.
        let key = FormulaKey {
            expanded: body.to_owned(),
            size: size.to_bits(),
            ink: [ink.r, ink.g, ink.b, ink.a].map(f32::to_bits),
            display,
        };
        if let Some(formula) = self.formulas.get(&key) {
            #[cfg(any(test, feature = "math-audit"))]
            crate::profile::record(|s| s.formula_hits += 1);
            return formula.clone();
        }
        #[cfg(any(test, feature = "math-audit"))]
        crate::profile::record(|s| s.formula_misses += 1);
        if self.formulas.len() == MAX_FORMULAS || self.bytes >= MAX_FORMULA_BYTES {
            *self = Self::default();
        }
        let formula = Formula::new(body, size, ink, display, window, &mut self.fonts).map(Rc::new);
        let bytes = body.len() + formula.as_ref().map_or(0, |f| f.storage());
        if self.fonts.full || self.bytes + bytes > MAX_FORMULA_BYTES {
            // A single large formula may exceed either budget. It remains
            // usable by the current layout but never enters the reuse cache.
            *self = Self::default();
        } else {
            self.bytes += bytes;
            self.formulas.insert(key, formula.clone());
        }
        formula
    }

    #[cfg(any(test, feature = "math-audit"))]
    pub fn record_size(&self, stats: &mut crate::profile::Counters) {
        stats.formula_entries = self.formulas.len();
        stats.glyph_entries = self.fonts.entries;
        stats.cache_bytes = self.bytes + self.fonts.bytes;
    }
}

#[derive(Default)]
pub(super) struct GlyphFonts {
    faces: HashMap<String, GlyphFont>,
    entries: usize,
    bytes: usize,
    full: bool,
}

#[derive(PartialEq, Eq, Hash)]
struct GlyphKey {
    character: char,
    size: u32,
    x_scale: u32,
}

fn mesh_bytes(path: &Path<Pixels>) -> usize {
    size_of::<Path<Pixels>>() + path.vertices.capacity() * size_of::<gpui_kit::PathVertex<Pixels>>()
}

struct GlyphFont {
    font: Font,
    outline_face: Option<ttf_parser::Face<'static>>,
    outlines: HashMap<GlyphKey, Option<Rc<Path<Pixels>>>>,
}

impl GlyphFont {
    fn new(name: &str) -> Self {
        let font = glyph_font(name);
        let outline_face = match ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf")) {
            Some(Cow::Borrowed(bytes)) => ttf_parser::Face::parse(bytes, 0).ok(),
            _ => None,
        };
        Self {
            font,
            outline_face,
            outlines: HashMap::new(),
        }
    }

    fn outline_scaled(&self, character: char, size: Pixels, x_scale: f32) -> Option<Path<Pixels>> {
        let face = self.outline_face.as_ref()?;
        let glyph = face.glyph_index(character)?;
        let unit = size / f32::from(face.units_per_em());
        let mut outline = GlyphOutline {
            path: PathBuilder::fill().with_style(PathStyle::Fill(
                FillOptions::default().with_fill_rule(FillRule::NonZero),
            )),
            unit,
            x_scale,
        };
        face.outline_glyph(glyph, &mut outline)?;
        outline.path.build().ok()
    }
}

impl GlyphFonts {
    fn paint_at(
        &mut self,
        name: &str,
        character: char,
        baseline: Point<Pixels>,
        size: Pixels,
        x_scale: f32,
        color: Hsla,
        window: &Window,
    ) -> GlyphPaint {
        // KaTeX Main-Regular and Main-Italic both report normal style in
        // OS/2 and zero italic angle in post. GPUI can match either even
        // when the cached request and run ID agree. Use RaTeX's exact
        // outlines to avoid both variant substitution and synthetic slant.
        let face = self
            .faces
            .entry(name.to_owned())
            .or_insert_with(|| GlyphFont::new(name));
        let key = GlyphKey {
            character,
            size: f32::from(size).to_bits(),
            x_scale: x_scale.to_bits(),
        };
        let path = if let Some(path) = face.outlines.get(&key) {
            #[cfg(any(test, feature = "math-audit"))]
            crate::profile::record(|s| s.glyph_hits += 1);
            path.clone()
        } else {
            #[cfg(any(test, feature = "math-audit"))]
            crate::profile::record(|s| s.glyph_misses += 1);
            let path = face.outline_scaled(character, size, x_scale).map(Rc::new);
            let bytes = path.as_deref().map_or(0, mesh_bytes);
            if self.entries < MAX_GLYPHS && self.bytes + bytes <= MAX_OUTLINE_BYTES {
                self.entries += 1;
                self.bytes += bytes;
                face.outlines.insert(key, path.clone());
            } else {
                self.full = true;
            }
            path
        };
        if let Some(path) = path {
            return GlyphPaint::Outline(path, baseline, color);
        }
        // Unbundled fonts and missing glyphs still need platform fallback.
        let text = character.to_string();
        let line = window.text_system().shape_line(
            text.clone().into(),
            size,
            &[TextRun {
                len: text.len(),
                font: face.font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let top = baseline - point(px(0.), line.ascent);
        GlyphPaint::Text {
            line: Box::new(line),
            top,
        }
    }
}

/// Adapts an embedded TrueType outline (y up) to a GPUI path (y down).
struct GlyphOutline {
    path: PathBuilder,
    unit: Pixels,
    x_scale: f32,
}

impl GlyphOutline {
    fn point(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.unit * x * self.x_scale, -self.unit * y)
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

pub(super) struct Formula {
    pub size: Size<Pixels>,
    pub baseline: Pixels,
    draw: Vec<Draw>,
}

impl Formula {
    fn storage(&self) -> usize {
        size_of::<Self>()
            + self.draw.capacity() * size_of::<Draw>()
            + self
                .draw
                .iter()
                .map(|draw| match draw {
                    Draw::Path(path, _) => mesh_bytes(path),
                    Draw::Glyph(GlyphPaint::Text { .. }) => size_of::<ShapedLine>(),
                    _ => 0,
                })
                .sum::<usize>()
    }

    pub(super) fn from_boxes(
        root: &sudare_math::BoxNode,
        font_size: f32,
        color: Hsla,
        window: &Window,
        fonts: &mut GlyphFonts,
    ) -> Self {
        let padding = px(2.);
        let baseline = padding + px((root.ascent * font_size as f64) as f32);
        let mut formula = Self {
            size: size(
                px((root.width * font_size as f64) as f32) + padding * 2.,
                px(((root.ascent + root.descent) * font_size as f64) as f32) + padding * 2.,
            ),
            baseline,
            draw: Vec::new(),
        };
        fn visit(
            node: &sudare_math::BoxNode,
            formula: &mut Formula,
            font_size: f32,
            color: Hsla,
            window: &Window,
            fonts: &mut GlyphFonts,
        ) {
            let em = |v: f64| px((v * font_size as f64) as f32);
            for p in &node.primitives {
                match p {
                    sudare_math::Primitive::Glyph {
                        character,
                        font,
                        size,
                        x_scale,
                        x,
                        baseline,
                    } => {
                        let at = point(px(2.) + em(*x), formula.baseline + em(*baseline));
                        let paint = fonts.paint_at(
                            font,
                            *character,
                            at,
                            em(*size),
                            *x_scale as f32,
                            color,
                            window,
                        );
                        formula.draw.push(Draw::Glyph(paint));
                    }
                    sudare_math::Primitive::HostText {
                        text,
                        style,
                        size,
                        x,
                        baseline,
                        ..
                    } => {
                        // Characters the bundled KaTeX fonts lack (CJK and the like)
                        // are drawn with the window's own text font.
                        let mut face = window.text_style().font();
                        if matches!(
                            style,
                            sudare_math::TextStyle::Bold | sudare_math::TextStyle::BoldItalic
                        ) {
                            face.weight = FontWeight::BOLD;
                        }
                        if matches!(
                            style,
                            sudare_math::TextStyle::Italic | sudare_math::TextStyle::BoldItalic
                        ) {
                            face.style = FontStyle::Italic;
                        }
                        let line = window.text_system().shape_line(
                            text.clone().into(),
                            em(*size),
                            &[TextRun {
                                len: text.len(),
                                font: face,
                                color,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        let top = point(px(2.) + em(*x), formula.baseline + em(*baseline))
                            - point(px(0.), line.ascent);
                        formula.draw.push(Draw::Glyph(GlyphPaint::Text {
                            line: Box::new(line),
                            top,
                        }));
                    }
                    sudare_math::Primitive::Rule(r) => formula.draw.push(Draw::Rule {
                        bounds: Bounds::new(
                            point(px(2.) + em(r.x), formula.baseline + em(r.y)),
                            size(em(r.width), em(r.height)),
                        ),
                        color,
                        dashed: false,
                    }),
                }
            }
            for child in &node.children {
                visit(child, formula, font_size, color, window, fonts);
            }
        }
        visit(root, &mut formula, font_size, color, window, fonts);
        formula
    }

    pub fn new(
        body: &str,
        font_size: f32,
        rgba: Rgba,
        display: bool,
        window: &Window,
        fonts: &mut GlyphFonts,
    ) -> Option<Self> {
        let nodes = ratex_parser::parse(body).ok()?;
        let options = LayoutOptions {
            style: if display {
                MathStyle::Display
            } else {
                MathStyle::Text
            },
            color: Color::new(rgba.r, rgba.g, rgba.b, rgba.a),
            ..Default::default()
        };
        let laid_out = layout(&nodes, &options);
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
                    let paint = fonts.paint_at(
                        &font,
                        character,
                        baseline,
                        glyph_size,
                        1.,
                        hsla(color),
                        window,
                    );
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
                Draw::Glyph(GlyphPaint::Text { line, top }) => {
                    let _ = line.paint(
                        origin + *top,
                        line.ascent + line.descent,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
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
                Draw::Path(path, color) => paint_outline(path, origin, *color, window),
                Draw::Glyph(GlyphPaint::Outline(path, baseline, color)) => {
                    paint_outline(path, origin + *baseline, *color, window);
                }
            }
        }
    }
}

fn paint_outline(path: &Path<Pixels>, origin: Point<Pixels>, color: Hsla, window: &mut Window) {
    let mut bounds = path.bounds;
    let pixel = px(1. / window.scale_factor());
    // Subpixel strokes can disappear between samples. Keep
    // thin minus signs and vertical delimiters centered.
    if bounds.size.height > px(0.) && bounds.size.height < pixel && bounds.size.width >= pixel * 4.
    {
        bounds.origin += origin;
        bounds.origin.y -= (pixel - bounds.size.height) / 2.;
        bounds.size.height = pixel;
        window.paint_quad(fill(bounds, color));
    } else if bounds.size.width > px(0.)
        && bounds.size.width < pixel
        && bounds.size.height >= pixel * 4.
    {
        bounds.origin += origin;
        bounds.origin.x -= (pixel - bounds.size.width) / 2.;
        bounds.size.width = pixel;
        window.paint_quad(fill(bounds, color));
    } else {
        paint_path(path, origin, color, window);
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
    use gpui_kit::TestAppContext;

    #[gpui::test]
    fn manuscript_uses_exact_faces_before_and_after_retypesetting(cx: &mut TestAppContext) {
        cx.add_empty_window().update(|window, cx| {
            register_fonts(cx);
            let mut fonts = GlyphFonts::default();
            for display in [false, true] {
                for (body, count) in [
                    ("x+y=2", 5),
                    (r"(x-1)\times 3=6", 9),
                    (r"\mathrm{x}+\mathbf{y}=\mathit{z}", 5),
                    ("x+y=2", 5),
                ] {
                    let formula =
                        Formula::new(body, 17., gpui_kit::rgb(0), display, window, &mut fonts)
                            .unwrap();
                    let outlines = formula
                        .draw
                        .iter()
                        .filter(|draw| matches!(draw, Draw::Glyph(GlyphPaint::Outline(..))))
                        .count();
                    assert_eq!(outlines, count, "{body}, display={display}");
                }
            }
            // Check the face used for each group independently. The TTF
            // style flags alone cannot distinguish the bundled variants.
            for (body, expected) in [
                (r"(1+2-3)\times 4=0", "Main-Regular"),
                ("xy", "Math-Italic"),
                (r"\mathrm{x}", "Main-Regular"),
                (r"\mathbf{y}", "Main-Bold"),
                (r"\mathit{z}", "Math-Italic"),
            ] {
                let mut fonts = GlyphFonts::default();
                Formula::new(body, 17., gpui_kit::rgb(0), false, window, &mut fonts).unwrap();
                assert_eq!(fonts.faces.len(), 1, "{body}");
                assert!(
                    fonts.faces.contains_key(expected),
                    "{body} should use {expected}"
                );
            }
        });
    }

    #[gpui::test]
    fn cached_mesh_is_relative_to_the_baseline_and_variant(cx: &mut TestAppContext) {
        cx.add_empty_window().update(|window, _| {
            let mut fonts = GlyphFonts::default();
            let mut mesh = |name, x, size, scale| {
                let at = point(px(x), px(17.25));
                let GlyphPaint::Outline(path, baseline, _) = fonts.paint_at(
                    name,
                    'x',
                    at,
                    px(size),
                    scale,
                    gpui_kit::rgb(0).into(),
                    window,
                ) else {
                    panic!("expected bundled outline")
                };
                assert_eq!(baseline, at);
                path
            };
            let regular = mesh("Main-Regular", 0., 18., 1.);
            assert!(Rc::ptr_eq(
                &regular,
                &mesh("Main-Regular", 761.125, 18., 1.)
            ));
            for different in [
                mesh("Main-Italic", 0., 18., 1.),
                mesh("Main-Regular", 0., 18.25, 1.),
                mesh("Main-Regular", 0., 18., 1.01),
            ] {
                assert!(!Rc::ptr_eq(&regular, &different));
            }
            for _ in 0..2 {
                let fallback = fonts.paint_at(
                    "Main-Regular",
                    '漢',
                    Point::default(),
                    px(18.),
                    1.,
                    gpui_kit::rgb(0).into(),
                    window,
                );
                assert!(matches!(fallback, GlyphPaint::Text { .. }));
            }
            assert_eq!(fonts.entries, 5);
        });
    }

    #[gpui::test]
    fn formula_keys_and_eviction_keep_only_bounded_geometry(cx: &mut TestAppContext) {
        cx.add_empty_window().update(|window, _| {
            let mut cache = MathCache::default();
            let black = gpui_kit::rgb(0);
            let body = r"\frac{x_{i^2}}{\sqrt{y}}";
            let f = cache.formula(body, 18., black, true, window).unwrap();
            assert!(Rc::ptr_eq(
                &f,
                &cache.formula(body, 18., black, true, window).unwrap()
            ));
            for (size, ink, display) in [
                (18.25, black, true),
                (18., gpui_kit::rgb(0x113355), true),
                (18., black, false),
            ] {
                assert!(!Rc::ptr_eq(
                    &f,
                    &cache.formula(body, size, ink, display, window).unwrap()
                ));
            }
            let weak = Rc::downgrade(&f);
            drop(f);
            for i in 0..MAX_FORMULAS {
                cache
                    .formula(&i.to_string(), 18., black, true, window)
                    .unwrap();
            }
            assert!(weak.upgrade().is_none());
            assert!(cache.formulas.len() <= MAX_FORMULAS && cache.bytes <= MAX_FORMULA_BYTES);
            for i in 1..=MAX_GLYPHS + 1 {
                cache
                    .formula("x", 10. + i as f32 / 100., black, true, window)
                    .unwrap();
                assert!(
                    cache.fonts.entries <= MAX_GLYPHS && cache.fonts.bytes <= MAX_OUTLINE_BYTES
                );
            }
        });
    }

    #[test]
    fn formula_digits_use_the_exact_face_selected_by_ratex() {
        let nodes = ratex_parser::parse(r"\frac{0123456789}{x^2}").unwrap();
        let list = to_display_list(&layout(&nodes, &LayoutOptions::default()));
        let digits: Vec<_> = list
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::GlyphPath {
                    font, char_code, ..
                } => {
                    let character = char::from_u32(*char_code)?;
                    character
                        .is_ascii_digit()
                        .then_some((character, font.as_str()))
                }
                _ => None,
            })
            .collect();

        assert_eq!(
            digits
                .iter()
                .map(|(character, _)| *character)
                .collect::<String>(),
            "01234567892"
        );
        for (character, name) in digits {
            assert_eq!(name, "Main-Regular");
            let glyph = GlyphFont::new(name);
            assert!(!glyph.outline_face.as_ref().unwrap().is_italic());
            assert!(glyph.outline_scaled(character, px(18.), 1.).is_some());
        }
    }
}
