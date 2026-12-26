//! Pointer gestures preview a copy. Only a valid release mutates the scene.
use super::*;
use gpui_kit::Modifiers;

impl Board {
    pub(super) fn extend(&mut self) {
        let (Some(i), Some(o), Some(k)) = (self.pick.object, self.curve(), self.pick.single())
        else {
            return;
        };
        if let Some(pending) = Placement::extend(i, o, k) {
            self.pending = Some(pending);
            self.tool = Tool::THROUGH;
        } else if o.endpoint(k) {
            self.error = tr!("v3-draw-knot-limit", n = MAX_VERTICES);
        }
    }

    pub(super) fn cancel_placement(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .pending
            .take()
            .is_some_and(|path| path.extending.is_some())
        {
            self.tool = Tool::Select;
            self.sync_style(w, cx);
        }
        self.error.clear();
    }

    fn vertex(&mut self, at: Pt, finish: bool, w: &mut Window, cx: &mut Context<Self>) {
        let tolerance = self.tolerance();
        let Some(path) = &mut self.pending else {
            self.pending = Some(Placement::new(Object::new(
                self.tool,
                at,
                self.style,
                String::new(),
            )));
            return;
        };
        let joined = path.near_start(at, tolerance);
        if !joined {
            path.push(at);
        }
        if joined || finish || path.object.points.len() >= MAX_VERTICES {
            self.finish_vertices(joined, w, cx);
        }
    }

    fn join_at(&mut self, at: Pt, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = &self.pending else { return };
        let Some(index) = path.extending else { return };
        let tol = self.tolerance();
        let target = self
            .drawing
            .objects
            .iter()
            .enumerate()
            .rev()
            .filter(|(i, o)| *i != index && path.can_join(o))
            .flat_map(|(i, o)| [0, o.points.len() - 1].map(|k| (i, k, o.points[k].distance(at))))
            .filter(|(_, _, d)| *d <= tol)
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let Some((other, k, _)) = target else {
            self.error = tr!("v3-draw-join-hint").into();
            return;
        };
        let Some((merged, join)) = path.join(&self.drawing.objects[other], k) else {
            return;
        };
        if merged.points.len() > MAX_VERTICES {
            self.error = tr!("v3-draw-knot-limit", n = MAX_VERTICES);
        } else if !merged.valid(self.drawing.size) {
            self.error = tr!("v3-draw-bounds").into();
        } else {
            let mut scene = self.drawing.clone();
            scene.objects[index] = merged;
            scene.objects.remove(other);
            self.pending = None;
            self.tool = Tool::Select;
            let pick = Selection::knot(index - usize::from(other < index), join);
            self.record(Change::Scene(scene), pick);
            self.sync_style(w, cx);
            self.reveal();
        }
    }

    fn placement_point(&self, pos: Point<Pixels>, alt: bool) -> Option<Pt> {
        let raw = self.point(pos, false)?;
        if let Some(path) = &self.pending {
            if path.near_start(raw, self.tolerance()) {
                return Some(path.object.points[0]);
            }
        }
        self.point(pos, !alt)
    }

    pub(super) fn finish_vertices(&mut self, joined: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = &self.pending else { return };
        let shape = path.result(false, joined, self.style.fill);
        if !shape.valid(self.drawing.size) {
            self.error = if !path.ready() {
                if shape.tool.through() {
                    tr!("v3-draw-through-hint")
                } else {
                    tr!("v3-draw-polygon-hint")
                }
            } else {
                tr!("v3-draw-bounds")
            }
            .into();
            return;
        }
        let index = path.extending.unwrap_or(self.drawing.objects.len());
        let pick = path.selection(index);
        self.pending = None;
        self.replace(index, Some(shape), pick);
        self.tool = Tool::Select;
        self.sync_style(w, cx);
        self.reveal();
    }

    fn press_knot(&mut self, i: usize, k: usize, p: Pt, mods: Modifiers) {
        if mods.control || mods.platform {
            self.pick.toggle(k);
            return;
        }
        if !self.pick.knots.contains(&k) {
            self.pick = Selection::knot(i, k);
        } else {
            self.pick.knots.retain(|&n| n != k);
            self.pick.knots.push(k);
        }
        self.drag = Some(Gesture::Knots {
            index: i,
            knot: k,
            anchor: p,
            shift_click: mods.shift,
            moved: false,
            object: self.drawing.objects[i].clone(),
        });
    }

    fn pick_at(&mut self, p: Pt, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let tol = self.tolerance();
        let mods = event.modifiers;
        let add = mods.control || mods.platform;
        if let (Some(index), Some(frame)) = (self.pick.object, self.frame()) {
            if let Some(grip) = frame.hit(p, tol, self.drawing.size) {
                self.drag = Some(Gesture::Transform {
                    index,
                    frame,
                    grip,
                    anchor: p,
                    angle: None,
                    object: self.drawing.objects[index].clone(),
                });
                return;
            }
            self.transforming = false;
        }
        if let Some(i) = self.pick.object {
            let object = &self.drawing.objects[i];
            if let Some(k) = object.nearest_handle(p, tol) {
                if object.tool.through() {
                    self.press_knot(i, k, p, mods);
                } else {
                    self.drag = Some(Gesture::Resize(i, k, p, object.clone()));
                }
                return;
            }
            if object.tool.through() && add {
                self.drag = Some(Gesture::Box {
                    start: p,
                    end: p,
                    add,
                });
                return;
            }
        }
        let selected = self.drawing.objects.iter().rposition(|o| o.hit(p, tol));
        if selected.is_none() && self.curve().is_some() {
            self.drag = Some(Gesture::Box {
                start: p,
                end: p,
                add,
            });
            return;
        }
        self.select(selected, w, cx);
        let Some(i) = selected else { return };
        let object = &self.drawing.objects[i];
        if object.tool.through() {
            // Picking a visible point of a reopened drawing takes one press.
            if let Some(k) = object.nearest_handle(p, tol) {
                self.press_knot(i, k, p, mods);
                return;
            }
            if event.click_count >= 2 {
                if let Some((k, at)) = object.insertion(p, tol) {
                    let mut next = object.clone();
                    next.insert_knot(k, at);
                    // The second press may continue directly into a drag.
                    // Defer both insertion and movement until release.
                    self.drag = Some(Gesture::Insert {
                        index: i,
                        knot: k,
                        anchor: p,
                        projected: at,
                        object: next,
                    });
                } else if object.points.len() >= MAX_VERTICES {
                    self.error = tr!("v3-draw-knot-limit", n = MAX_VERTICES);
                }
                return;
            }
        }
        if event.click_count >= 2 && object.tool == Tool::Graph {
            self.open_plot(w, cx);
        } else if event.click_count >= 2 && object.tool == Tool::Text {
            self.label.update(cx, |e, cx| {
                e.focus(w, cx);
                e.select_all(w, cx);
            });
        } else {
            self.drag = Some(Gesture::Move(i, p, object.clone()));
        }
    }

    pub(super) fn press(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) || self.drag.is_some() {
            return;
        }
        let Some(p) = self.point(event.position, false) else {
            return;
        };
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
        self.error.clear();
        if !self.finish_number(w, cx) {
            return;
        }
        self.focus.focus(w, cx);
        self.hover = None;
        if self.tool == Tool::Select {
            self.pick_at(p, event, w, cx);
        } else if self.pending.is_none() && self.drawing.objects.len() >= LIMIT {
            self.error = tr!("v3-draw-limit", n = LIMIT);
        } else if (event.modifiers.control || event.modifiers.platform)
            && self.pending.as_ref().is_some_and(|p| p.extending.is_some())
        {
            self.join_at(p, w, cx);
        } else if self.tool == Tool::Polygon || self.tool.through() {
            let at = self
                .placement_point(event.position, event.modifiers.alt)
                .unwrap();
            self.vertex(at, event.click_count >= 2, w, cx);
        } else {
            let snap = self.tool != Tool::Pen && !event.modifiers.alt;
            let at = self.point(event.position, snap).unwrap();
            let label = if self.tool == Tool::Text {
                let value = self.label.read(cx).value().to_string();
                if value.trim().is_empty() {
                    self.label.update(cx, |e, cx| e.focus(w, cx));
                    self.error = tr!("v3-draw-label-hint").into();
                    return;
                }
                value
            } else {
                String::new()
            };
            self.drag = Some(Gesture::New(Object::new(self.tool, at, self.style, label)));
        }
    }

    fn hover_at(&mut self, pos: Point<Pixels>, alt: bool, cx: &mut Context<Self>) {
        let inside = self.bounds.get().is_some_and(|b| b.contains(&pos));
        let tail = if inside && self.pending.is_some() {
            self.placement_point(pos, alt)
        } else {
            None
        };
        if let Some(path) = &mut self.pending {
            if path.tail != tail {
                path.tail = tail;
                cx.notify();
            }
            return;
        }
        let hover = self
            .curve()
            .filter(|_| inside && !self.transforming)
            .and_then(|o| {
                let p = self.point(pos, false)?;
                let tol = self.tolerance();
                o.nearest_handle(p, tol)
                    .map(Hover::Knot)
                    .or_else(|| o.insertion(p, tol).map(|(_, at)| Hover::Insert(at)))
            });
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    pub(super) fn cancel_drag(&mut self) {
        if let Some(Gesture::Pan(_, view)) = self.drag.take() {
            self.view = view;
        }
    }

    pub(super) fn track(
        &mut self,
        pos: Point<Pixels>,
        mods: Modifiers,
        up: bool,
        button: Option<MouseButton>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut drag) = self.drag.take() else {
            if !up {
                self.hover_at(pos, mods.alt, cx);
            }
            return;
        };
        let expected = if matches!(drag, Gesture::Pan(..)) {
            MouseButton::Middle
        } else {
            MouseButton::Left
        };
        if up && button != Some(expected) {
            self.drag = Some(drag);
            return;
        }
        cx.stop_propagation();
        cx.notify();
        if button != Some(expected) || w.has_marked_text(cx) {
            return;
        }
        let Some(raw) = self.point(pos, false) else {
            return;
        };
        let snap = self.point(pos, !mods.alt).unwrap_or(raw);
        let dim = self.drawing.size;
        let shift = mods.shift;
        let grid = self.grid && !mods.alt;
        let threshold = self.tolerance() * 0.375;
        let (i, o) = match &mut drag {
            Gesture::Pan(start, original) => {
                if let Some(bounds) = self.bounds.get() {
                    self.view = original.pan(bounds, pos - *start);
                }
                if !up {
                    self.drag = Some(drag);
                }
                return;
            }
            Gesture::Box { start, end, add } => {
                *end = raw;
                if !up {
                    self.drag = Some(drag);
                } else if start.distance(*end) <= threshold {
                    if !*add {
                        self.select(None, w, cx);
                    }
                } else if let Some(o) = self.curve() {
                    self.pick = self.pick.box_select(&o.points, *start, *end, *add);
                }
                return;
            }
            Gesture::Tension {
                index,
                x,
                moved,
                object,
            } => {
                let delta = f32::from(pos.x - *x);
                *moved |= delta.abs() >= 3.;
                if *moved {
                    if let Tool::Through { tension, .. } = self.drawing.objects[*index].tool {
                        if let Tool::Through {
                            tension: preview, ..
                        } = &mut object.tool
                        {
                            *preview = (tension as f32 + delta * 0.5).round().clamp(0., 100.) as u8;
                        }
                    }
                } else if up {
                    self.start_number(Number::Tension, w, cx);
                    return;
                }
                (*index, object)
            }
            Gesture::Transform {
                index,
                frame,
                grip,
                anchor,
                angle,
                object,
            } => {
                let original = &self.drawing.objects[*index];
                if raw.distance(*anchor) > threshold {
                    let op = frame.gesture(*grip, *anchor, raw, grid, shift);
                    *angle = if let Transform::Rotate(a) = op {
                        Some(a)
                    } else {
                        None
                    };
                    *object = frame.apply(original, &self.pick.knots, op);
                } else {
                    *object = original.clone();
                    *angle = None;
                }
                (*index, object)
            }
            Gesture::Insert {
                index,
                knot,
                anchor,
                projected,
                object,
            } => {
                object.points[*knot] = if anchor.distance(raw) > threshold {
                    *projected + editing::knot_delta(*projected, raw - *anchor, grid, shift)
                } else {
                    // Keep a plain double click exactly on the old stroke.
                    *projected
                };
                if up {
                    self.edit_curve(*index, object.clone(), Selection::knot(*index, *knot));
                } else {
                    self.drag = Some(drag);
                }
                return;
            }
            Gesture::Knots {
                index,
                knot,
                anchor,
                shift_click,
                moved,
                object,
            } => {
                *moved |= anchor.distance(raw) > threshold;
                if *moved {
                    let original = &self.drawing.objects[*index];
                    let by =
                        editing::knot_delta(original.points[*knot], raw - *anchor, grid, shift);
                    *object = original.moved_knots(&self.pick.knots, by);
                } else if up {
                    if *shift_click {
                        self.remove_knots(&[*knot]);
                    } else {
                        self.pick = Selection::knot(*index, *knot);
                    }
                    return;
                }
                (*index, object)
            }
            Gesture::New(o) => {
                match o.tool {
                    Tool::Pen => o.stroke_to(raw),
                    Tool::Curve => o.bend(snap, dim),
                    Tool::Text => {
                        o.points[0] = snap;
                        o.translate(Pt(0, 0), dim);
                    }
                    _ => o.reshape(1, snap, shift),
                }
                (self.drawing.objects.len(), o)
            }
            Gesture::Resize(i, corner, anchor, o) => {
                if raw == *anchor || o.tool == Tool::Graph {
                    *o = self.drawing.objects[*i].clone();
                }
                if raw != *anchor {
                    o.reshape(*corner, snap, shift);
                }
                (*i, o)
            }
            Gesture::Move(i, anchor, o) => {
                *o = self.drawing.objects[*i].clone();
                let delta = editing::knot_delta(Pt(0, 0), raw - *anchor, grid, shift);
                o.translate(delta, dim);
                (*i, o)
            }
        };
        if !up {
            self.drag = Some(drag);
        } else if o.tool.through() {
            self.edit_curve(i, o.clone(), self.pick.clone());
        } else if o.valid(dim) {
            self.change(i, Some(o.clone()));
            self.tool = Tool::Select;
            self.select(Some(i), w, cx);
        } else {
            self.error = tr!("v3-draw-bounds").into();
        }
    }
}
