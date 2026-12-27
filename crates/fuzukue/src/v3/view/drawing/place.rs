//! Plan a single editor transaction. Only a new slide graphic needs a
//! floating panel. In an article the drawing flows as an ordinary block.
use super::super::insert::{import_prefix, DRAWING};
use super::geometry::*;
use crate::indent;
use std::ops::Range;

pub(super) enum Target {
    Body(Body),
    Slide {
        at: usize,
        sheet: (f32, f32),
        em: f32,
    },
    Replace(Range<usize>),
}

/// One insertion after a paragraph, shared by the board, shapes and images.
pub(in crate::view) struct Body {
    at: usize,
    indent: String,
}

pub(in crate::view) struct Edit {
    pub range: Range<usize>,
    pub value: String,
    pub drawing: Range<usize>,
    import: usize,
}

impl Edit {
    pub fn panel(at: usize, value: String) -> Self {
        Self {
            range: at..at,
            drawing: at..at + value.len(),
            value,
            import: 0,
        }
    }

    // The replacement can span the header and every paragraph up to the
    // insertion point, but only the import shifts a caret in that prefix.
    pub fn cursor(&self, head: usize) -> usize {
        if head < self.range.start {
            head
        } else if self.import > 0 && head <= self.range.end {
            head + self.import
        } else if head == self.range.start {
            head
        } else if head < self.range.end {
            self.drawing.end
        } else {
            head - self.range.len() + self.value.len()
        }
    }
}

impl Body {
    pub fn new(source: &str, cursor: usize) -> Option<Self> {
        if !source.is_char_boundary(cursor) {
            return None;
        }
        // Skip the program header. Never split a paragraph, list item,
        // command argument or CRLF pair at the current byte.
        let mut start = 0;
        let mut body = false;
        let mut depth = 0usize;
        let mut last = 0;
        let mut pad = indent::body_prefix(source, cursor);
        let mut header = false;
        for raw in source.split_inclusive('\n') {
            let line = raw.trim_end_matches(['\r', '\n']);
            if body {
                let blank = indent::prefix(line) == line;
                if depth == 0
                    && last >= cursor
                    && !header
                    && (blank || indent::prefix(line).len() < pad.len() || indent::opens(line))
                {
                    break;
                }
                if !blank {
                    header = indent::opens(line);
                    // Clicking a generated label (e.g. 証明) places the
                    // caret in the header. Insert with its body's indent,
                    // even if the body starts with one or more blank lines.
                    if header && start <= cursor && cursor <= start + line.len() {
                        if let Some(first) = source[start + raw.len()..]
                            .lines()
                            .find(|s| indent::prefix(s) != *s)
                        {
                            let base = indent::prefix(first);
                            if base.len() > indent::prefix(line).len() {
                                pad = base;
                            }
                        }
                    }
                }
                for c in line.chars() {
                    match c {
                        '{' => depth += 1,
                        '}' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                }
            } else if line.trim() == "..." {
                body = true;
            }
            last = start + line.len();
            start += raw.len();
        }
        if !body || super::super::article::inside_code_fence(source, cursor, last) {
            return None;
        }
        Some(Self {
            at: last,
            indent: pad.to_owned(),
        })
    }

    pub fn edit(&self, source: &str, code: &str, library: &str) -> Edit {
        let nl = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let (start, mut value) = import_prefix(source, self.at, nl, library);
        let import = value.len() - (self.at - start);
        let blank = format!("{nl}{nl}");
        value.push_str(&blank);
        value.push_str(&self.indent);
        let from = start + value.len();
        value.push_str(code);
        if !source[self.at..].starts_with(&blank) {
            value.push_str(nl);
        }
        Edit {
            range: start..self.at,
            value,
            drawing: from..from + code.len(),
            import,
        }
    }
}

impl Target {
    pub fn document(source: &str, cursor: usize) -> Option<Self> {
        Body::new(source, cursor).map(Self::Body)
    }

    // The board edits the command itself. The surrounding document owns
    // the line endings and the leading indent inside a proof or a slide.
    pub fn draft(&self, source: &str, drawing: &Drawing, template: Option<&str>) -> String {
        if let Some(raw) = template {
            return drawing.rewrite(raw, "\n");
        }
        if let Self::Replace(range) = self {
            let pad = indent::line_prefix(source, range.start);
            let raw = source[range.clone()].replace("\r\n", "\n");
            let plain = raw.replace(&format!("\n{pad}"), "\n");
            return drawing.rewrite(&plain, "\n");
        }
        drawing.code("\n")
    }

    pub fn edit(&self, source: &str, drawing: &Drawing, template: Option<&str>) -> Edit {
        let nl = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let custom = |pad: &str| {
            template.map(|raw| {
                drawing
                    .rewrite(raw, "\n")
                    .replace('\n', &format!("{nl}{pad}"))
            })
        };
        let (at, sheet, em) = match self {
            Self::Body(body) => {
                let code = custom(&body.indent)
                    .unwrap_or_else(|| drawing.code(&format!("{nl}{}", body.indent)));
                return body.edit(source, &code, DRAWING);
            }
            Self::Slide { at, sheet, em } => (*at, *sheet, *em),
            Self::Replace(range) => {
                let pad = indent::line_prefix(source, range.start);
                let code = custom(pad).unwrap_or_else(|| {
                    drawing.rewrite(&source[range.clone()], &format!("{nl}{pad}"))
                });
                return Edit {
                    range: range.clone(),
                    drawing: range.start..range.start + code.len(),
                    value: code,
                    import: 0,
                };
            }
        };
        let spacing = indent::panel(source, at, nl);
        let code = custom(spacing.indent)
            .unwrap_or_else(|| drawing.code(&format!("{nl}{}", spacing.indent)));
        let (start, mut value) = import_prefix(source, at, nl, DRAWING);
        let import = value.len() - (at - start);
        value.push_str(&spacing.before);
        let layout = if fuzukue_v3::layout::uses_frames(source) {
            "overlay"
        } else {
            "place"
        };
        let length = |n: i32| ((n as f32 / 1000. + 1.) * em).ceil() as u32;
        let width = length(drawing.size.0);
        let height = length(drawing.size.1);
        let x = (sheet.0 as u32).saturating_sub(width) / 2;
        let y = (sheet.1 as u32).saturating_sub(height) / 2;
        value.push_str(&format!(
            r"\{layout}(x={x}, y={y}, width={width}, height={height}, wrap=false){{"
        ));
        let from = start + value.len();
        value.push_str(&code);
        value.push('}');
        value.push_str(&spacing.after);
        Edit {
            range: start..at,
            value,
            drawing: from..from + code.len(),
            import,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drawings_stay_in_the_selected_block_across_blank_lines_and_dedents() {
        let src = "\u{feff}use std::mark::drawing::*\r\n...\r\n\r\n\\proof:\r\n   上段\r\n\r\n   \\small:\r\n     中段\r\n   下段\r\n外側";
        let drawing =
            Drawing::parse(r"\drawing(2000,2000,{draw(circle(pt(1000,1000),800))})").unwrap();
        for (cursor, word, pad, next) in [
            ("proof", "上段", "   ", "   \\small:"),
            ("上段", "上段", "   ", "   \\small:"),
            ("small", "中段", "     ", "   下段"),
            ("中段", "中段", "     ", "   下段"),
            ("下段", "下段", "   ", "外側"),
            ("外側", "外側", "", ""),
        ] {
            let target = Target::document(src, src.find(cursor).unwrap()).unwrap();
            let edit = target.edit(src, &drawing, None);
            let mut text = src.to_string();
            text.replace_range(edit.range, &edit.value);
            assert!(text[..edit.drawing.start].ends_with(&format!("{word}\r\n\r\n{pad}")));
            let code = &text[edit.drawing.clone()];
            assert!(code.contains(&format!("\r\n{pad}    draw(")));
            assert!(code.ends_with(&format!("\r\n{pad}}})")));
            assert!(text[edit.drawing.end..]
                .trim_start_matches(['\r', '\n'])
                .starts_with(next));
            assert_eq!(Drawing::parse(code).as_ref(), Some(&drawing));
            let replaced = Target::Replace(edit.drawing.clone()).edit(&text, &drawing, None);
            assert_eq!(replaced.value, code);
        }
    }

    #[test]
    fn preserve_a_hand_formatted_code_draft_and_follow_up_coordinate_changes() {
        let src = "use std::mark::drawing::*\r\n...\r\n\\proof:\r\n   本文\r\n次の段落";
        let raw = "\\drawing(6000, 3000, {\n  draw(through([\n    pt(800,  1800),\n    pt(4900, 1000)]))\n})";
        let mut drawing = Drawing::parse(raw).unwrap();
        let target = Target::document(src, src.find("本").unwrap()).unwrap();
        let edit = target.edit(src, &drawing, Some(raw));
        let mut text = src.to_string();
        text.replace_range(edit.range, &edit.value);
        let pad = "\r\n   ";
        assert_eq!(text[edit.drawing.clone()], raw.replace('\n', pad));
        let target = Target::Replace(edit.drawing);
        assert_eq!(target.draft(&text, &drawing, None), raw);
        drawing.objects[0].points[0].1 = 1350;
        let updated = raw.replace("1800", "1350");
        for template in [None, Some(raw)] {
            assert_eq!(target.draft(&text, &drawing, template), updated);
            assert_eq!(
                target.edit(&text, &drawing, template).value,
                updated.replace('\n', pad)
            );
        }
    }

    #[test]
    fn drawing_cannot_close_a_slide_or_pull_the_pause_out_of_it() {
        let drawing =
            Drawing::parse(r"\drawing(2000,2000,{draw(circle(pt(1000,1000),800))})").unwrap();
        let src = "...\n\n\\slide[図]:\n\t手順\n\t\\pause()\n\t\\small:\n\t\t続き";
        for at in [src.find("\\pause").unwrap(), src.len()] {
            let edit = Target::Slide {
                at,
                sheet: (720., 405.),
                em: 18.,
            }
            .edit(src, &drawing, None);
            let mut text = src.to_string();
            text.replace_range(edit.range, &edit.value);
            assert!(text.contains("\n\t\\place("));
            assert!(text.contains("\n\t    draw("));
            assert!(text.contains("\n\t})}"));
            assert!(text.contains("\n\t\\pause()\n\t\\small:\n\t\t続き"));
            assert_eq!(Drawing::parse(&text[edit.drawing]).as_ref(), Some(&drawing));
        }
    }

    #[test]
    fn never_insert_a_figure_in_a_literal_example() {
        let src = "\u{feff}use std::mark::*\r\n...\r\n```txt\r\n例\r\n\r\n続き\r\n```\r\n\r\n本文";
        assert!(Body::new(src, src.find('例').unwrap()).is_none());
        assert!(Body::new(src, src.find('続').unwrap()).is_none());
        assert_eq!(
            Body::new(src, src.find('本').unwrap()).unwrap().at,
            src.len()
        );
    }

    #[test]
    fn insert_after_the_whole_paragraph_in_one_bom_preserving_edit() {
        let src = "\u{feff}use std::mark::*\r\n...\r\n\r\n見出し\r\n\r\n続きの文\r\n次の行。\r\n\r\n次の段落。";
        let target = Target::document(src, src.find("文").unwrap()).unwrap();
        let doc =
            Drawing::parse(r"\drawing(2000, 2000, { draw(circle(pt(1000,1000),800)) })").unwrap();
        let edit = target.edit(src, &doc, None);
        let mut text = src.to_string();
        text.replace_range(edit.range.clone(), &edit.value);
        for word in ["見出し", "文", "行", "段落"] {
            let position = src.find(word).unwrap();
            assert_eq!(edit.cursor(position), text.find(word).unwrap());
        }
        assert!(text.starts_with("\u{feff}use std::mark::drawing::*\r\nuse std::mark::*"));
        assert!(text.contains("次の行。\r\n\r\n\\drawing"));
        assert!(text.ends_with("})\r\n\r\n次の段落。"));
        assert_eq!(Drawing::parse(&text[edit.drawing]).unwrap(), doc);
        assert!(Target::document("say 123", 3).is_none());
    }
}

#[cfg(test)]
mod integration {
    use super::*;
    use fuzukue_v3::{layout::Composer, Files};

    fn sample() -> Drawing {
        let mut drawing = Drawing {
            size: Pt(20000, 10000),
            objects: vec![],
        };
        for (i, tool) in [Tool::Rect, Tool::Oval, Tool::Arrow, Tool::Line]
            .into_iter()
            .enumerate()
        {
            let x = 1000 + i as i32 * 4100;
            let mut o = Object::new(tool, Pt(x, 1000), Style::default(), String::new());
            o.reshape(1, Pt(x + 3200, 3600), false);
            if o.closed() {
                o.style.fill = Some(wash(o.style.color));
            }
            drawing.objects.push(o);
        }
        let mut pen = Object::new(Tool::Pen, Pt(1200, 4800), Style::default(), String::new());
        pen.stroke_to(Pt(8300, 5200));
        pen.stroke_to(Pt(18500, 4600));
        drawing.objects.push(pen);
        let mut curve = Object::new(Tool::Curve, Pt(1600, 9100), Style::default(), String::new());
        curve.bend(Pt(4700, 9100), drawing.size);
        drawing.objects.push(curve.clone());
        curve.points = vec![
            Pt(5800, 9100),
            Pt(7200, 8200),
            Pt(8800, 9600),
            Pt(10900, 8900),
        ];
        drawing.objects.push(curve);
        let mut polygon = Object::new(
            Tool::Polygon,
            Pt(12000, 9100),
            Style::default(),
            String::new(),
        );
        polygon.points.extend([Pt(14000, 8100), Pt(17000, 9300)]);
        polygon.style.fill = Some(0xa0eeee);
        drawing.objects.push(polygon);
        for (closed, tension) in [(false, 0), (true, 35), (true, 100)] {
            let mut spline = Object::new(
                Tool::Through { closed, tension },
                Pt(2000, 5700),
                Style::default(),
                String::new(),
            );
            spline
                .points
                .extend([Pt(4600, 4000), Pt(6500, 5600), Pt(4400, 7200)]);
            drawing.objects.push(spline);
        }
        drawing.objects.push(Object::new(
            Tool::Text,
            Pt(10000, 7300),
            Style::default(),
            "図 \"A\" \\ $a {b} %".into(),
        ));
        use super::super::graph::{Graph, DEFAULT_LIMITS, DEFAULT_PARAMS};
        let graph = Graph::new(
            "y = a sin(b x) + c\nx = y² - 2\n(cos(t),sin(t))",
            DEFAULT_LIMITS,
            DEFAULT_PARAMS,
            true,
            true,
        )
        .unwrap();
        drawing.objects.push(graph.object(
            Pt(10400, 3800),
            Pt(19400, 8600),
            Graph::default_style(0),
        ));
        drawing
    }

    #[test]
    fn all_tools_keep_their_parameters_after_source_round_trip() {
        let drawing = sample();
        for nl in ["\n", "\r\n"] {
            let command = drawing.code(nl);
            assert_eq!(Drawing::parse(&command), Some(drawing.clone()), "{command}");
        }
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn board_and_yumark_emit_the_same_spline_controls() -> anyhow::Result<()> {
        use super::super::through;
        use kurbo::{BezPath, PathEl};
        let mut drawing = sample();
        drawing.objects.retain(|o| o.tool.through());
        let mut more = drawing.objects[0].clone();
        more.points = vec![
            Pt(5000, 5500),
            Pt(5300, 4500),
            Pt(5800, 4500),
            Pt(5300, 4500),
            Pt(7100, 2800),
            Pt(15100, 4200),
            Pt(15300, 4201),
            Pt(15700, 4201),
        ];
        drawing.objects.push(more.clone());
        let mut corners = more.clone();
        corners.sharp = vec![1, 4, 5];
        drawing.objects.push(corners.clone());
        corners.tool = Tool::Through {
            closed: true,
            tension: 17,
        };
        corners.sharp = vec![0, 2, 4, 5];
        drawing.objects.push(corners);
        more.points.truncate(3);
        drawing.objects.push(more.clone());
        more.points.pop();
        drawing.objects.push(more);
        let source = format!("use std::mark::format::*\nuse std::mark::jlreq::*\nuse std::mark::drawing::*\n\nwrite_japanese(manuscript::get())\n\n...\n\n{}\n",drawing.code("\n"));
        let view = Composer::default().view("through.yu", &source, &Files::new(), 0, None)?;
        let page: serde_json::Value = serde_json::from_str(view.frame["view"].as_str().unwrap())?;
        let vectors: Vec<_> = page["pages"][0]
            .as_array()
            .unwrap()
            .iter()
            .filter(|mark| mark[0] == -3)
            .collect();
        assert_eq!(vectors.len(), drawing.objects.len());
        for (object, mark) in drawing.objects.iter().zip(vectors) {
            let Tool::Through { closed, tension } = object.tool else {
                unreachable!()
            };
            let expected = through::path(&object.points, closed, tension, &object.sharp);
            let actual = BezPath::from_svg(mark[4].as_str().unwrap())?;
            assert_eq!(expected.elements().len(), actual.elements().len());
            for (&a, &b) in expected.elements().iter().zip(actual.elements()) {
                let same = match (a, b) {
                    (PathEl::MoveTo(p), PathEl::MoveTo(q))
                    | (PathEl::LineTo(p), PathEl::LineTo(q)) => p == q,
                    (PathEl::CurveTo(p, q, r), PathEl::CurveTo(x, y, z)) => {
                        p.distance(x).max(q.distance(y)).max(r.distance(z)) < 1e-7
                    }
                    (PathEl::ClosePath, PathEl::ClosePath) => true,
                    _ => false,
                };
                assert!(same, "{a:?} vs {b:?}");
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn graph_segments_and_breaks_match_the_typesetter() -> anyhow::Result<()> {
        use super::super::graph::{Graph, Limits, DEFAULT_PARAMS};
        use kurbo::{BezPath, PathEl};
        let mut composer = Composer::default();
        for (text, limits, axes, grid) in [
            (
                "a sin(b x) + c\nx=y²-2\n(2cos(t), sin(2t))\n1/(x - 0.013)\ntan(x)\n√x",
                Limits([-6., 6., -3., 3.]),
                true,
                true,
            ),
            (
                "ln(x)\nlog(x)\nexp(-x²) + 1e-8\nabs(x)^0.75\n(t, t^3) [-1.25,1.25]\n--x + x * -0.5",
                Limits([-1.972, 2.1, -1.13, 2.43]),
                false,
                false,
            ),
        ] {
            let g = Graph::new(text, limits, DEFAULT_PARAMS, axes, grid).unwrap();
            let first = Graph::default_style(0);
            let origin = Pt(750, 340);
            let size = Pt(18000, 9000);
            let expected = g.geometry(size, first);
            let drawing = Drawing {
                size: Pt(20000, 10000),
                objects: vec![g.object(origin, origin + size, first)],
            };
            let source=format!("use std::mark::format::*\nuse std::mark::jlreq::*\nuse std::mark::drawing::*\n\nwrite_japanese(manuscript::get())\n\n...\n\n{}\n",drawing.code("\n"));
            let view = composer.view("plot.yu", &source, &Files::new(), 0, None)?;
            let data: serde_json::Value =
                serde_json::from_str(view.frame["view"].as_str().unwrap())?;
            let vectors: Vec<_> = data["pages"][0]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m[0] == -3)
                .collect();
            assert_eq!(vectors.len(), expected.strokes.len());
            for (i, (mark, path)) in vectors.iter().zip(&expected.strokes).enumerate() {
                let actual = BezPath::from_svg(mark[4].as_str().unwrap())?;
                assert_eq!(
                    actual.elements().len(),
                    path.points.len(),
                    "stroke {i}: {text}"
                );
                for (&item, &(lift, [x, y])) in actual.elements().iter().zip(&path.points) {
                    let (move_to, pt) = match item {
                        PathEl::MoveTo(p) => (true, p),
                        PathEl::LineTo(p) => (false, p),
                        _ => panic!("unexpected plot path {item:?}"),
                    };
                    assert_eq!(move_to, lift, "stroke {i} at {pt:?}");
                    assert!(
                        (pt.x - x - origin.0 as f64).hypot(pt.y - y - origin.1 as f64) < 1.0e-6,
                        "stroke {i} at {pt:?} vs ({x},{y})"
                    );
                }
            }
            let pdf = composer.export("plot.yu", &source, &Files::new(), "pdf")?;
            assert!(pdf.starts_with(b"%PDF-"));
        }
        Ok(())
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn drawing_is_a_locatable_and_exportable_native_block() -> anyhow::Result<()> {
        for (name, base, marker, slide) in [
            (
                "article.yu",
                include_str!("../../document.yu"),
                "書き",
                false,
            ),
            ("slide.yu", include_str!("../../slides.yu"), "}", true),
            (
                "proof.yu",
                include_str!("../../../../tests/yumark/article.yu"),
                "proof:",
                false,
            ),
            (
                "steps.yu",
                include_str!("../../../../tests/yumark/slides.yu"),
                "\\pause",
                true,
            ),
        ] {
            let mut source = base.to_string();
            let at = source.find(marker).unwrap();
            let target = if slide {
                Target::Slide {
                    at,
                    sheet: (720., 405.),
                    em: 18.,
                }
            } else {
                Target::document(&source, at).unwrap()
            };
            let drawing = sample();
            let edit = target.edit(&source, &drawing, None);
            source.replace_range(edit.range, &edit.value);
            let mut composer = Composer::default();
            let files = Files::new();
            let frame = composer.view(name, &source, &files, 0, None)?;
            if name == "steps.yu" {
                assert_eq!(frame.count, 3);
            }
            let site = composer
                .locate_current(frame.revision, edit.drawing.start + 1)?
                .unwrap();
            assert_eq!(site.page, 0);
            assert!(site.right > site.left && site.bottom > site.top);
            let pdf = composer.export(name, &source, &files, "pdf")?;
            assert!(pdf.starts_with(b"%PDF-"));
        }
        Ok(())
    }
}
