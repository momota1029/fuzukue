//! The editing grid, handles and in-progress gesture are local to this
//! canvas. Only the committed geometry is sent to the typesetter.
use super::*;
use gpui_kit::base::ElementExt as _;
use gpui_kit::rgb as ink;
use gpui_kit::{
    canvas, fill, outline, point, App, BorderStyle, ContentMask, CursorStyle, PathBuilder,
    TextAlign, TextRun,
};

struct Surface {
    tone: Tone,
    origin: Point<Pixels>,
    scale: f32,
}

impl Surface {
    fn at(&self, p: Pt) -> Point<Pixels> {
        self.origin + point(px(p.0 as f32 * self.scale), px(p.1 as f32 * self.scale))
    }

    fn path(&self, object: &Object, mut path: PathBuilder, color: u32, w: &mut Window) {
        let pts = &object.points;
        match object.tool {
            Tool::Rect => {
                let (a, b) = (self.at(pts[0]), self.at(pts[1]));
                path.add_polygon(&[a, point(b.x, a.y), b, point(a.x, b.y)], true);
            }
            Tool::Oval => {
                let (lo, hi) = object.corners();
                if lo.0 == hi.0 || lo.1 == hi.1 {
                    return;
                }
                let (a, b) = (self.at(lo), self.at(hi));
                let radii = (b - a) * 0.5;
                let mid = a.y + radii.y;
                path.move_to(point(a.x, mid));
                path.arc_to(radii, px(0.), false, true, point(b.x, mid));
                path.arc_to(radii, px(0.), false, true, point(a.x, mid));
                path.close();
            }
            Tool::Curve => {
                path.move_to(self.at(pts[0]));
                if pts.len() == 3 {
                    path.curve_to(self.at(pts[2]), self.at(pts[1]));
                } else {
                    path.cubic_bezier_to(self.at(pts[3]), self.at(pts[1]), self.at(pts[2]));
                }
            }
            Tool::Through { closed, tension } => {
                use kurbo::PathEl;
                let at = |p: kurbo::Point| {
                    self.origin + point(px(p.x as f32 * self.scale), px(p.y as f32 * self.scale))
                };
                let curve = through::path(pts, closed, tension, &object.sharp);
                if curve.is_empty() {
                    return;
                }
                for &el in curve.elements() {
                    match el {
                        PathEl::MoveTo(p) => path.move_to(at(p)),
                        PathEl::LineTo(p) => path.line_to(at(p)),
                        PathEl::QuadTo(a, p) => path.curve_to(at(p), at(a)),
                        PathEl::CurveTo(a, b, p) => path.cubic_bezier_to(at(p), at(a), at(b)),
                        PathEl::ClosePath => path.close(),
                    }
                }
            }
            Tool::Polygon => {
                if pts.len() < 2 {
                    return;
                }
                let points = pts.iter().map(|&p| self.at(p)).collect::<Vec<_>>();
                path.add_polygon(&points, pts.len() >= 3);
            }
            Tool::Arrow => {
                let [a, b, first, _, last] = object.arrow();
                path.move_to(self.at(a));
                path.line_to(self.at(b));
                path.move_to(self.at(first));
                path.line_to(self.at(b));
                path.line_to(self.at(last));
            }
            Tool::Pen | Tool::Line => {
                path.move_to(self.at(pts[0]));
                for p in &pts[1..] {
                    path.line_to(self.at(*p));
                }
            }
            _ => return,
        }
        if let Ok(path) = path.build() {
            w.paint_path(path, ink(color));
        }
    }

    fn caption(
        &self,
        value: String,
        at: Point<Pixels>,
        size: Pixels,
        color: u32,
        w: &mut Window,
        cx: &mut App,
    ) {
        let run = TextRun {
            len: value.len(),
            font: w.text_style().font(),
            color: ink(self.tone.display_rgb(color)).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = w.text_system().shape_line(value.into(), size, &[run], None);
        let at = at - point(text.width * 0.5, size * 0.5);
        let _ = text.paint(at, size, TextAlign::Left, None, w, cx);
    }

    fn render(&self, object: &Object, w: &mut Window, cx: &mut App) {
        if let Some(graph) = &object.graph {
            let (lo, hi) = object.corners();
            if hi.0 == lo.0 || hi.1 == lo.1 {
                return;
            }
            let origin = self.at(lo);
            let at = |[x, y]: [f64; 2]| {
                origin + point(px(x as f32 * self.scale), px(y as f32 * self.scale))
            };
            let diagram = graph.geometry(hi - lo, object.style);
            for stroke in diagram.strokes {
                let mut path =
                    PathBuilder::stroke(px((stroke.width as f32 * self.scale).max(0.65)));
                for (start, p) in stroke.points {
                    if start {
                        path.move_to(at(p));
                    } else {
                        path.line_to(at(p));
                    }
                }
                if let Ok(path) = path.build() {
                    w.paint_path(path, ink(self.tone.display_rgb(stroke.color)));
                }
            }
            let size = px(diagram.font as f32 * self.scale);
            if size >= px(3.) {
                for (p, name) in diagram.labels {
                    self.caption(name, at(p), size, graph::LABEL_COLOR, w, cx);
                }
            }
            return;
        }
        let mut style = object.style;
        let width = px(style.width as f32 * self.scale);
        if object.tool == Tool::Text {
            self.caption(
                object.text.clone(),
                self.at(object.points[0]),
                width,
                style.color,
                w,
                cx,
            );
            return;
        }
        style.color = self.tone.display_rgb(style.color);
        style.fill = style.fill.map(|c| self.tone.display_rgb(c));
        if let Some(color) = style.fill {
            self.path(object, PathBuilder::fill(), color, w);
        }
        self.path(object, PathBuilder::stroke(width), style.color, w);
    }

    /// Short normal segments show signed curvature. The display gain is
    /// fixed in drawing units, with a visual cap near cusps.
    fn comb(&self, object: &Object, w: &mut Window) {
        use kurbo::{ParamCurve, ParamCurveDeriv, PathSeg};
        let Tool::Through { closed, tension } = object.tool else {
            return;
        };
        let mut teeth = PathBuilder::stroke(px(1.));
        let mut edge = PathBuilder::stroke(px(1.25));
        let mut last = None;
        let path = through::path(&object.points, closed, tension, &object.sharp);
        for (j, segment) in path.segments().enumerate() {
            if j % 3 == 0 && object.sharp.contains(&(j / 3)) {
                last = None;
            }
            let PathSeg::Cubic(cubic) = segment else {
                continue;
            };
            let d = cubic.deriv();
            let dd = d.deriv();
            let chord = cubic.p0.distance(cubic.p3);
            let samples = ((chord as f32 * self.scale / 8.).ceil() as i32).clamp(2, 64);
            for i in 0..=samples {
                let t = i as f64 / samples as f64;
                let p = cubic.eval(t);
                let v = d.eval(t).to_vec2();
                let speed = v.length();
                if speed < 1e-6 {
                    last = None;
                    continue;
                }
                let curvature = v.cross(dd.eval(t).to_vec2()) / speed.powi(3);
                let h = (curvature * 50_000.).clamp(-54., 54.) / speed;
                let base =
                    self.origin + point(px(p.x as f32 * self.scale), px(p.y as f32 * self.scale));
                let tip = base + point(px((v.y * h) as f32), px((-v.x * h) as f32));
                if let Some(prev) = last {
                    edge.move_to(prev);
                    edge.line_to(tip);
                }
                if i > 0 || last.is_none() {
                    teeth.move_to(base);
                    teeth.line_to(tip);
                }
                last = Some(tip);
            }
        }
        if let Ok(path) = teeth.build() {
            w.paint_path(path, gpui_kit::rgba(0xc4762699));
        }
        if let Ok(path) = edge.build() {
            w.paint_path(path, self.tone.color(0xc16c19, 0xffb467));
        }
    }

    fn knots(
        &self,
        object: &Object,
        selected: &[usize],
        hover: Option<Hover>,
        valid: bool,
        w: &mut Window,
    ) {
        let color = if valid {
            self.tone.color(0x176bc3, 0x8acaff)
        } else {
            self.tone.color(0xb42318, 0xffac99)
        };
        let rect = |at: Point<Pixels>, radius| {
            let pad = point(px(radius), px(radius));
            Bounds::from_corners(at - pad, at + pad)
        };
        let draw = |w: &mut Window, k: usize, active: bool| {
            let at = self.at(object.points[k]);
            let picked = selected.contains(&k);
            let over = hover == Some(Hover::Knot(k));
            if active || over {
                w.paint_quad(fill(rect(at, 10.), gpui_kit::rgba(0x2d8cff33)).corner_radii(px(10.)));
            }
            let r = if active {
                6.5
            } else if picked || over {
                6.
            } else {
                5.
            };
            let radius = px(if k == 0 { 2. } else { r });
            let b = rect(at, r);
            let (paper, stroke) = if picked {
                (color, self.tone.background())
            } else {
                (self.tone.background(), color)
            };
            if object.sharp.contains(&k) {
                let size = px(r + 1.5);
                let corners = [
                    at - point(px(0.), size),
                    at + point(size, px(0.)),
                    at + point(px(0.), size),
                    at - point(size, px(0.)),
                ];
                for (mut builder, ink) in [
                    (PathBuilder::fill(), paper),
                    (PathBuilder::stroke(px(1.5)), stroke),
                ] {
                    builder.add_polygon(&corners, true);
                    if let Ok(path) = builder.build() {
                        w.paint_path(path, ink);
                    }
                }
            } else {
                w.paint_quad(fill(b, paper).corner_radii(radius));
                w.paint_quad(
                    outline(b, stroke, BorderStyle::Solid)
                        .border_widths(px(1.5))
                        .corner_radii(radius),
                );
            }
            if active {
                w.paint_quad(fill(rect(at, 1.5), self.tone.background()).corner_radii(px(1.5)));
            }
        };
        let active = selected.last().copied();
        for k in 0..object.points.len() {
            if Some(k) != active {
                draw(w, k, false);
            }
        }
        if let Some(k) = active.filter(|&k| k < object.points.len()) {
            draw(w, k, true);
        }
        if let Some(Hover::Insert(p)) = hover {
            let at = self.at(p);
            w.paint_quad(
                fill(rect(at, 6.5), self.tone.color(0x126759, 0x79d7bc)).corner_radii(px(6.5)),
            );
            for pad in [point(px(4.), px(0.75)), point(px(0.75), px(4.))] {
                w.paint_quad(fill(
                    Bounds::from_corners(at - pad, at + pad),
                    self.tone.background(),
                ));
            }
        }
    }

    fn frame(&self, frame: Frame, dim: Pt, rotation: f64, valid: bool, w: &mut Window) {
        let color = if valid {
            self.tone.color(0x126759, 0x79d7bc)
        } else {
            self.tone.color(0xb42318, 0xffac99)
        };
        let paper = self.tone.background();
        let rect = Bounds::from_corners(self.at(frame.lo), self.at(frame.hi));
        let center = rect.center();
        let (sin, cos) = (rotation as f32).to_radians().sin_cos();
        let rotated = |p| {
            let d = self.at(p) - center;
            center + point(d.x * cos - d.y * sin, d.x * sin + d.y * cos)
        };
        let corners = frame.corners().map(rotated);
        if rotation == 0. && !rect.is_empty() {
            w.paint_quad(outline(rect, color, BorderStyle::Dashed));
        } else {
            let mut outline = PathBuilder::stroke(px(1.));
            outline.add_polygon(&corners, true);
            if let Ok(path) = outline.build() {
                w.paint_path(path, color);
            }
        }
        for pad in [point(px(4.), px(0.65)), point(px(0.65), px(4.))] {
            w.paint_quad(fill(
                Bounds::from_corners(center - pad, center + pad),
                color,
            ));
        }
        let (base, handle) = frame.lever(8. / self.scale, dim);
        let mut stem = PathBuilder::stroke(px(1.5));
        stem.move_to(rotated(base));
        stem.line_to(rotated(handle));
        if let Ok(p) = stem.build() {
            w.paint_path(p, color);
        }
        let pad = point(px(6.), px(6.));
        let at = rotated(handle);
        let button = Bounds::from_corners(at - pad, at + pad);
        w.paint_quad(fill(button, paper).corner_radii(px(6.)));
        w.paint_quad(
            outline(button, color, BorderStyle::Solid)
                .border_widths(px(2.))
                .corner_radii(px(6.)),
        );
        let pad = point(px(4.75), px(4.75));
        for at in corners {
            let b = Bounds::from_corners(at - pad, at + pad);
            w.paint_quad(fill(b, paper));
            w.paint_quad(outline(b, color, BorderStyle::Solid).border_widths(px(1.5)));
        }
    }

    fn select(&self, object: &Object, valid: bool, w: &mut Window) {
        let color = if valid {
            self.tone.color(0x2271cd, 0x8acaff)
        } else {
            self.tone.color(0xb42318, 0xffac99)
        };
        let (a, b) = object.bounds();
        let pad = point(px(4.), px(4.));
        let rect = Bounds::from_corners(self.at(a) - pad, self.at(b) + pad);
        w.paint_quad(outline(rect, color, BorderStyle::Dashed));
        if object.tool == Tool::Curve {
            let points = &object.points;
            let n = points.len();
            let mut guides = PathBuilder::stroke(px(1.));
            guides.move_to(self.at(points[0]));
            guides.line_to(self.at(points[1]));
            guides.move_to(self.at(points[n - 1]));
            guides.line_to(self.at(points[n - 2]));
            if let Ok(guides) = guides.build() {
                w.paint_path(guides, color);
            }
        }
        for p in object.handles() {
            let rect = Bounds::from_corners(self.at(*p) - pad, self.at(*p) + pad);
            w.paint_quad(fill(rect, self.tone.background()));
            w.paint_quad(outline(rect, color, BorderStyle::Solid));
        }
    }
}

impl Drawing {
    pub(super) fn preview(
        &self,
        tone: Tone,
        highlight: Option<Selection>,
        frame: Rc<Cell<Option<Bounds<Pixels>>>>,
    ) -> impl IntoElement {
        let scene = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), w, cx| {
                let Pt(width, height) = scene.size;
                let scale = (f32::from(bounds.size.width) / width as f32)
                    .min(f32::from(bounds.size.height) / height as f32);
                let space = point(px(width as f32 * scale), px(height as f32 * scale));
                let origin = bounds.center() - space * 0.5;
                let bounds = Bounds::from_corners(origin, origin + space);
                frame.set(Some(bounds));
                let surface = Surface {
                    origin,
                    scale,
                    tone,
                };
                w.with_content_mask(Some(ContentMask { bounds }), |w| {
                    w.paint_quad(fill(bounds, tone.background()));
                    for object in &scene.objects {
                        surface.render(object, w, cx);
                    }
                    for (i, o) in scene.objects.iter().enumerate() {
                        if o.tool.through() && highlight.as_ref().and_then(|p| p.object) != Some(i)
                        {
                            let pad = point(px(2.7), px(2.7));
                            for &pt in &o.points {
                                let at = surface.at(pt);
                                let rect = Bounds::from_corners(at - pad, at + pad);
                                w.paint_quad(fill(rect, tone.background()).corner_radii(px(3.)));
                                w.paint_quad(
                                    outline(
                                        rect,
                                        tone.color(0x397bba, 0x8acaff),
                                        BorderStyle::Solid,
                                    )
                                    .corner_radii(px(3.)),
                                );
                            }
                        }
                    }
                    if let Some(pick) = &highlight {
                        if let Some(o) = pick.object.and_then(|i| scene.objects.get(i)) {
                            if o.tool.through() {
                                surface.knots(o, &pick.knots, None, true, w);
                            } else {
                                surface.select(o, true, w);
                            }
                        }
                    }
                    w.paint_quad(outline(
                        bounds,
                        tone.color(0xc9d9d4, 0x37454d),
                        BorderStyle::Solid,
                    ));
                });
            },
        )
        .size_full()
    }
}

impl Board {
    pub(super) fn surface(&self, cx: &Context<Self>) -> impl IntoElement {
        let board = self.bounds.clone();
        let tone = self.tone(cx);
        // The graph supplies its own coordinate system. Keep snapping
        // available for placing annotations without drawing a second grid.
        let grid = self.grid && !self.has_graph();
        let mut scene = self.drawing.clone();
        let mut pick = self.pick.clone();
        let mut marquee = None;
        let mut targets = Vec::new();
        if let Some(path) = &self.pending {
            let joined = path
                .tail
                .is_some_and(|p| path.near_start(p, self.tolerance()));
            let shape = path.result(true, joined, self.style.fill);
            if let Some(index) = path.extending {
                for (i, other) in scene.objects.iter().enumerate() {
                    if i != index && path.can_join(other) {
                        targets.extend([other.points[0], *other.points.last().unwrap()]);
                    }
                }
            }
            let i = path.extending.unwrap_or(scene.objects.len());
            if i == scene.objects.len() {
                scene.objects.push(shape);
            } else {
                scene.objects[i] = shape;
            }
            pick = Selection::whole(i);
        }
        match &self.drag {
            Some(Gesture::New(o)) => {
                pick = Selection::whole(scene.objects.len());
                scene.objects.push(o.clone());
            }
            Some(
                Gesture::Move(i, _, o)
                | Gesture::Resize(i, _, _, o)
                | Gesture::Knots {
                    index: i,
                    object: o,
                    ..
                }
                | Gesture::Transform {
                    index: i,
                    object: o,
                    ..
                }
                | Gesture::Tension {
                    index: i,
                    object: o,
                    ..
                },
            ) => {
                scene.objects[*i] = o.clone();
            }
            Some(Gesture::Insert {
                index,
                knot,
                object,
                ..
            }) => {
                scene.objects[*index] = object.clone();
                pick = Selection::knot(*index, *knot);
            }
            Some(Gesture::Box { start, end, add }) => {
                if let Some(o) = self.curve() {
                    pick = pick.box_select(&o.points, *start, *end, *add);
                    marquee = Some((*start, *end));
                }
            }
            _ => {}
        }
        let view = self.view;
        let hover = self.hover;
        let comb = self.comb;
        let transforming = self.frame().is_some();
        let rotation = match self.drag.as_ref() {
            Some(Gesture::Transform {
                frame,
                angle: Some(deg),
                ..
            }) => Some((*frame, *deg)),
            _ => None,
        };
        let placing = self.pending.is_some();
        let owner = cx.weak_entity();
        div()
            .id("drawing-surface")
            .size_full()
            .relative()
            .bg(tone.background())
            .cursor(match &self.drag {
                Some(
                    Gesture::Pan(..)
                    | Gesture::Knots { .. }
                    | Gesture::Move(..)
                    | Gesture::Insert { .. }
                    | Gesture::Transform { .. },
                ) => CursorStyle::ClosedHand,
                Some(Gesture::Box { .. }) => CursorStyle::Crosshair,
                _ if transforming => CursorStyle::OpenHand,
                _ if self.tool != Tool::Select => CursorStyle::Crosshair,
                _ if matches!(hover, Some(Hover::Knot(_))) => CursorStyle::OpenHand,
                _ if matches!(hover, Some(Hover::Insert(_))) => CursorStyle::Crosshair,
                _ => CursorStyle::Arrow,
            })
            .on_scroll(cx.listener(Board::scroll))
            .on_pinch(cx.listener(Board::pinch))
            .on_mouse_down(MouseButton::Middle, cx.listener(Board::pan))
            .on_prepaint(move |bounds, _, _| board.set(Some(bounds)))
            .on_mouse_down(MouseButton::Left, cx.listener(Board::press))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), w, cx| {
                        let scale = view.zoom * f32::from(bounds.size.width) / scene.size.0 as f32;
                        let paper = Surface {
                            tone,
                            origin: view.origin(bounds),
                            scale,
                        };
                        w.with_content_mask(Some(ContentMask { bounds }), |w| {
                            if grid {
                                let mut path = PathBuilder::stroke(px(1.));
                                let Pt(width, height) = scene.size;
                                for x in (GRID..width).step_by(GRID as usize) {
                                    path.move_to(paper.at(Pt(x, 0)));
                                    path.line_to(paper.at(Pt(x, height)));
                                }
                                for y in (GRID..height).step_by(GRID as usize) {
                                    path.move_to(paper.at(Pt(0, y)));
                                    path.line_to(paper.at(Pt(width, y)));
                                }
                                if let Ok(p) = path.build() {
                                    w.paint_path(p, tone.color(0xeaf0ee, 0x162523));
                                }
                            }
                            for o in &scene.objects {
                                paper.render(o, w, cx);
                            }
                            if let Some(i) = pick.object {
                                let object = &scene.objects[i];
                                let initial = placing
                                    && object.points.len() < if object.closed() { 3 } else { 2 };
                                let valid = initial || object.valid(scene.size);
                                if object.tool.through() {
                                    if comb {
                                        paper.comb(object, w);
                                    }
                                    if transforming {
                                        let pad = point(px(2.5), px(2.5));
                                        for (k, &p) in object.points.iter().enumerate() {
                                            if pick.knots.is_empty() || pick.knots.contains(&k) {
                                                let at = paper.at(p);
                                                let dot = Bounds::from_corners(at - pad, at + pad);
                                                w.paint_quad(
                                                    fill(dot, tone.color(0x126759, 0x79d7bc))
                                                        .corner_radii(px(3.)),
                                                );
                                                w.paint_quad(
                                                    outline(
                                                        dot,
                                                        tone.background(),
                                                        BorderStyle::Solid,
                                                    )
                                                    .corner_radii(px(3.)),
                                                );
                                            }
                                        }
                                        if let Some((frame, deg)) = rotation {
                                            paper.frame(frame, scene.size, deg, valid, w);
                                        } else if let Some(frame) = Frame::new(object, &pick.knots)
                                        {
                                            paper.frame(frame, scene.size, 0., valid, w);
                                        }
                                    } else {
                                        paper.knots(object, &pick.knots, hover, valid, w);
                                    }
                                } else {
                                    paper.select(object, valid, w);
                                }
                            }
                            for &p in &targets {
                                let pad = point(px(9.), px(9.));
                                let at = paper.at(p);
                                let b = Bounds::from_corners(at - pad, at + pad);
                                w.paint_quad(
                                    outline(b, tone.color(0x128270, 0x79d7bc), BorderStyle::Solid)
                                        .corner_radii(px(9.))
                                        .border_widths(px(2.)),
                                );
                            }
                            if let Some((a, b)) = marquee {
                                let lo = Pt(a.0.min(b.0), a.1.min(b.1));
                                let hi = Pt(a.0.max(b.0), a.1.max(b.1));
                                let rect = Bounds::from_corners(paper.at(lo), paper.at(hi));
                                w.paint_quad(fill(rect, gpui_kit::rgba(0x2380cf1a)));
                                w.paint_quad(outline(
                                    rect,
                                    tone.color(0x176bc3, 0x8acaff),
                                    BorderStyle::Dashed,
                                ));
                            }
                            w.paint_quad(outline(
                                bounds,
                                tone.color(0xc9d9d4, 0x37454d),
                                BorderStyle::Solid,
                            ));
                        });
                        // Finish a gesture even when the pointer leaves the board.
                        let moving = owner.clone();
                        w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                            if phase.capture() {
                                let _ = moving.update(cx, |board, cx| {
                                    board.track(
                                        e.position,
                                        e.modifiers,
                                        false,
                                        e.pressed_button,
                                        w,
                                        cx,
                                    )
                                });
                            }
                        });
                        w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                            if phase.capture() {
                                let _ = owner.update(cx, |board, cx| {
                                    board.track(
                                        e.position,
                                        e.modifiers,
                                        true,
                                        Some(e.button),
                                        w,
                                        cx,
                                    )
                                });
                            }
                        });
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
    }
}
