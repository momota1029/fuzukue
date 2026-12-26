//! Point selection belongs to one object. The most recently selected knot
//! anchors numeric edits, grid snapping and alignment for the whole group.
use super::geometry::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Selection {
    pub object: Option<usize>,
    pub knots: Vec<usize>,
}

impl Selection {
    pub fn whole(object: usize) -> Self {
        Self {
            object: Some(object),
            knots: vec![],
        }
    }

    pub fn knot(object: usize, knot: usize) -> Self {
        Self {
            object: Some(object),
            knots: vec![knot],
        }
    }

    pub fn active(&self) -> Option<usize> {
        self.knots.last().copied()
    }

    pub fn single(&self) -> Option<usize> {
        self.active().filter(|_| self.knots.len() == 1)
    }

    // The end of the list is on top. Selection wraps, stacking does not.
    pub fn adjacent(&self, count: usize, up: bool) -> Option<usize> {
        let last = count.checked_sub(1)?;
        Some(match (self.object, up) {
            (Some(i), true) if i < last => i + 1,
            (Some(i), false) if i > 0 => i - 1,
            (_, true) => 0,
            (_, false) => last,
        })
    }

    pub fn restack(&self, count: usize, up: bool) -> Option<(Change, Self)> {
        let from = self.object?;
        let to = self.adjacent(count, up)?;
        if from == to || (from < to) != up {
            return None;
        }
        let mut after = self.clone();
        after.object = Some(to);
        Some((Change::Swap(from, to), after))
    }

    pub fn toggle(&mut self, k: usize) {
        if let Some(index) = self.knots.iter().position(|&i| i == k) {
            self.knots.remove(index);
        } else {
            self.knots.push(k);
        }
    }

    pub fn box_select(&self, points: &[Pt], a: Pt, b: Pt, add: bool) -> Self {
        let mut pick = self.clone();
        if !add {
            pick.knots.clear();
        }
        for (i, p) in points.iter().enumerate() {
            if (a.0.min(b.0)..=a.0.max(b.0)).contains(&p.0)
                && (a.1.min(b.1)..=a.1.max(b.1)).contains(&p.1)
                && !pick.knots.contains(&i)
            {
                pick.knots.push(i);
            }
        }
        pick
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PasteError {
    Unsupported,
    Limit,
    Bounds,
}

impl Drawing {
    // Accept a whole, literal drawing command only. An empty board can
    // take its dimensions and source layout. Otherwise keep coordinates
    // and validate the entire batch before appending anything.
    pub fn paste(&self, text: &str) -> Result<(Change, Selection), PasteError> {
        let text = text.trim();
        let other = Self::parse(text).ok_or(PasteError::Unsupported)?;
        let index = self.objects.len();
        let end = index + other.objects.len();
        let pick = Selection::whole(end - 1);
        let change = if index == 0 {
            Change::Code(other, Some(text.replace("\r\n", "\n")))
        } else {
            if end > LIMIT {
                return Err(PasteError::Limit);
            }
            if other.objects.iter().any(|o| !o.valid(self.size)) {
                return Err(PasteError::Bounds);
            }
            Change::Objects {
                index,
                count: 0,
                other: other.objects,
            }
        };
        Ok((change, pick))
    }

    // The code preview can contain several overlapping curves. Prefer the
    // closest point, resolving exact ties in paint order.
    pub fn knob_at(&self, at: Pt, radius: f32) -> Option<Selection> {
        self.objects
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, o)| o.tool.through())
            .filter_map(|(i, o)| {
                let k = o.nearest_handle(at, radius)?;
                Some((o.points[k].distance(at), Selection::knot(i, k)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, pick)| pick)
    }
}

impl Object {
    pub fn nearest_handle(&self, p: Pt, tolerance: f32) -> Option<usize> {
        self.handles()
            .iter()
            .enumerate()
            .map(|(i, &handle)| (i, handle.distance(p)))
            .filter(|(_, distance)| *distance <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    pub fn endpoint(&self, k: usize) -> bool {
        self.tool.through() && !self.closed() && (k == 0 || k + 1 == self.points.len())
    }

    pub fn moved_knots(&self, knots: &[usize], delta: Pt) -> Self {
        let mut moved = self.clone();
        for &k in knots {
            moved.points[k] = self.points[k] + delta;
        }
        moved
    }

    pub fn without_knots(&self, knots: &[usize]) -> Self {
        let mut next = self.clone();
        next.points.clear();
        next.sharp.clear();
        for (i, &pt) in self.points.iter().enumerate() {
            if knots.contains(&i) {
                continue;
            }
            if self.sharp.contains(&i) {
                next.sharp.push(next.points.len());
            }
            next.points.push(pt);
        }
        next
    }

    pub fn insert_knot(&mut self, k: usize, at: Pt) {
        self.points.insert(k, at);
        for index in &mut self.sharp {
            if *index >= k {
                *index += 1;
            }
        }
    }

    pub fn reverse(&mut self) {
        self.points.reverse();
        self.sharp.reverse();
        for k in &mut self.sharp {
            *k = self.points.len() - 1 - *k;
        }
    }

    pub fn toggle_corners(&mut self, knots: &[usize]) {
        let clear = knots
            .iter()
            .filter(|&&k| !self.endpoint(k))
            .all(|k| self.sharp.contains(k));
        let n = self.points.len();
        let open = !self.closed();
        self.sharp
            .retain(|&k| (open && (k == 0 || k + 1 == n)) || !knots.contains(&k));
        if !clear {
            for &k in knots {
                if !self.endpoint(k) {
                    self.sharp.push(k);
                }
            }
            self.sharp.sort_unstable();
        }
    }

    pub fn split(&self, k: usize) -> Option<[Self; 2]> {
        if !self.tool.through() || self.closed() || k == 0 || k >= self.points.len() - 1 {
            return None;
        }
        let mut first = self.clone();
        let mut second = self.clone();
        first.points.truncate(k + 1);
        second.points.drain(..k);
        first.sharp.retain(|&i| i <= k);
        second.sharp = self.sharp.iter().filter_map(|i| i.checked_sub(k)).collect();
        Some([first, second])
    }

    pub fn toggle_closed(&mut self, start: Option<usize>, fill: Option<u32>) {
        if let Tool::Through { closed, .. } = &mut self.tool {
            *closed = !*closed;
            if !*closed {
                // Cut the closed path immediately before the chosen knot.
                let offset = start.unwrap_or(0);
                self.points.rotate_left(offset);
                let n = self.points.len();
                for k in &mut self.sharp {
                    *k = (*k + n - offset) % n;
                }
                self.sharp.sort_unstable();
            }
            self.style.fill = if *closed { fill } else { None };
        }
    }
}

/// Snap one anchor rather than rounding every point in a group. Constrain
/// the displacement after snapping so the untouched coordinate stays exact.
pub(super) fn knot_delta(anchor: Pt, delta: Pt, grid: bool, axis: bool) -> Pt {
    let mut by = if grid {
        (anchor + delta).snap(GRID) - anchor
    } else {
        delta
    };
    if axis {
        if delta.0.abs() >= delta.1.abs() {
            by.1 = 0;
        } else {
            by.0 = 0;
        }
    }
    by
}

/// The floating cursor is deliberately separate from the committed points.
/// Extending from the first point reverses the working copy only.
#[derive(Clone, Debug)]
pub(super) struct Placement {
    pub object: Object,
    pub tail: Option<Pt>,
    pub extending: Option<usize>,
    reverse: bool,
    original_len: usize,
    removed: Vec<Pt>,
}

impl Placement {
    pub fn new(object: Object) -> Self {
        Self {
            object,
            tail: None,
            extending: None,
            reverse: false,
            original_len: 0,
            removed: vec![],
        }
    }

    pub fn extend(index: usize, original: &Object, k: usize) -> Option<Self> {
        if !original.endpoint(k) || original.points.len() >= MAX_VERTICES {
            return None;
        }
        let mut next = Self::new(original.clone());
        next.extending = Some(index);
        next.reverse = k == 0;
        next.original_len = original.points.len();
        if next.reverse {
            next.object.reverse();
        }
        Some(next)
    }

    pub fn can_join(&self, candidate: &Object) -> bool {
        self.extending.is_some()
            && candidate.endpoint(0)
            && candidate.tool == self.object.tool
            && candidate.style.color == self.object.style.color
            && candidate.style.width == self.object.style.width
    }

    /// Append in the direction of the gesture. Reversing the working copy
    /// afterwards preserves the original path direction even at its start.
    pub fn join(&self, candidate: &Object, end: usize) -> Option<(Object, usize)> {
        if !self.can_join(candidate) || !candidate.endpoint(end) {
            return None;
        }
        let mut other = candidate.clone();
        if end != 0 {
            other.reverse();
        }
        let mut out = self.object.clone();
        out.style.fill = None;
        let skip = usize::from(out.points.last() == other.points.first());
        let mut at = out.points.len() - skip;
        out.points.extend_from_slice(&other.points[skip..]);
        out.sharp.extend(other.sharp.iter().map(|k| k + at));
        out.sharp.dedup();
        if self.reverse {
            out.reverse();
            at = out.points.len() - 1 - at;
        }
        Some((out, at))
    }

    pub fn ready(&self) -> bool {
        self.object.points.len() >= if self.object.tool.through() { 2 } else { 3 }
    }

    pub fn near_start(&self, at: Pt, tolerance: f32) -> bool {
        self.object.points.len() >= 3 && self.object.points[0].distance(at) <= tolerance
    }

    pub fn push(&mut self, at: Pt) {
        self.tail = None;
        if self.object.points.len() < MAX_VERTICES && self.object.points.last() != Some(&at) {
            self.object.points.push(at);
            self.removed.clear();
        }
    }

    // Going back past the first new point leaves the old drawing intact.
    pub fn back(&mut self) -> bool {
        if self.object.points.len() == self.original_len {
            return false;
        }
        self.removed.push(self.object.points.pop().unwrap());
        !self.object.points.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.removed.is_empty()
    }

    pub fn redo(&mut self) {
        if let Some(p) = self.removed.pop() {
            self.object.points.push(p);
        }
    }

    pub fn result(&self, preview: bool, joined: bool, fill: Option<u32>) -> Object {
        let mut object = self.object.clone();
        if let Tool::Through { closed, .. } = &mut object.tool {
            *closed = joined;
            object.style.fill = if joined { fill } else { None };
        }
        if preview && !joined && object.points.len() < MAX_VERTICES {
            if let Some(at) = self.tail.filter(|p| object.points.last() != Some(p)) {
                object.points.push(at);
            }
        }
        if self.reverse {
            object.reverse();
        }
        object
    }

    pub fn selection(&self, index: usize) -> Selection {
        match self.extending {
            Some(_) => Selection::knot(
                index,
                if self.reverse {
                    0
                } else {
                    self.object.points.len() - 1
                },
            ),
            None => Selection::whole(index),
        }
    }
}

/// Swapping a contiguous slice makes insert, delete, split and replacement
/// reversible without copying unrelated objects on each pointer gesture.
pub(super) enum Change {
    Swap(usize, usize),
    Objects {
        index: usize,
        count: usize,
        other: Vec<Object>,
    },
    Scene(Drawing),
    Code(Drawing, Option<String>),
}

pub(super) struct Step {
    pub change: Change,
    pub before: Selection,
    pub after: Selection,
}

impl Step {
    pub fn swap(
        &mut self,
        drawing: &mut Drawing,
        selection: &mut Selection,
        template: &mut Option<String>,
        undo: bool,
    ) {
        match &mut self.change {
            Change::Swap(a, b) => drawing.objects.swap(*a, *b),
            Change::Scene(other) => std::mem::swap(drawing, other),
            Change::Code(other, text) => {
                std::mem::swap(drawing, other);
                std::mem::swap(template, text);
            }
            Change::Objects {
                index,
                count,
                other,
            } => {
                let n = other.len();
                *other = drawing
                    .objects
                    .splice(*index..*index + *count, other.drain(..))
                    .collect();
                *count = n;
            }
        }
        *selection = if undo {
            self.before.clone()
        } else {
            self.after.clone()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_adopts_size_and_format_then_appends_as_one_undoable_batch() {
        let mut board = Drawing {
            size: Pt(20_000, 10_000),
            objects: vec![],
        };
        let mut template = None;
        let mut pick = Selection::default();
        let input =
            "\\drawing(12000, 9000, {\r\n  draw(through([pt(1200, 5000),pt(4400,2400)]))\r\n})";
        let (change, after) = board.paste(input).unwrap();
        let mut first = Step {
            change,
            before: pick.clone(),
            after,
        };
        first.swap(&mut board, &mut pick, &mut template, false);
        assert_eq!(board.size, Pt(12000, 9000));
        assert_eq!(template, Some(input.replace('\r', "")));
        assert_eq!(pick, Selection::whole(0));
        let batch = r"\drawing(11000, 7000, {
            draw(circle(pt(1500, 5500), 500))
            draw(through([pt(6000, 3500), pt(8400, 4500)]))
        })";
        let (change, after) = board.paste(batch).unwrap();
        let mut second = Step {
            change,
            before: pick.clone(),
            after,
        };
        second.swap(&mut board, &mut pick, &mut template, false);
        assert_eq!(board.size, Pt(12000, 9000));
        assert_eq!(board.objects.len(), 3);
        assert_eq!(pick, Selection::whole(2));
        second.swap(&mut board, &mut pick, &mut template, true);
        assert_eq!(board, Drawing::parse(input).unwrap());
        assert_eq!(pick, Selection::whole(0));
        first.swap(&mut board, &mut pick, &mut template, true);
        assert_eq!(board.size, Pt(20_000, 10_000));
        assert!(board.objects.is_empty() && template.is_none());
    }

    #[test]
    fn paste_rejects_unknown_code_and_overflow_without_partial_import() {
        let valid = r"\drawing(20000, 9000, {
            draw(circle(pt(1400, 2000), 300))
            draw(line(pt(6000, 3500), pt(16000, 4500)))
        })";
        let mut board = Drawing {
            size: Pt(10000, 7000),
            objects: vec![spline()],
        };
        assert_eq!(board.paste(valid).err(), Some(PasteError::Bounds));
        for text in [
            "",
            r"\drawing(20000, 9000, {})",
            &format!("{valid}\nunknown()"),
        ] {
            assert_eq!(board.paste(text).err(), Some(PasteError::Unsupported));
        }
        board.objects.resize(LIMIT - 1, spline());
        assert_eq!(board.paste(valid).err(), Some(PasteError::Limit));
    }

    fn spline() -> Object {
        let mut o = Object::new(
            Tool::Through {
                tension: 28,
                closed: false,
            },
            Pt(1050, 3000),
            Style::default(),
            String::new(),
        );
        o.points
            .extend([Pt(3157, 2019), Pt(6000, 3100), Pt(8000, 2200)]);
        o
    }

    #[test]
    fn selecting_hidden_objects_wraps_but_stacking_keeps_the_selected_knots() {
        let mut pick = Selection::default();
        assert_eq!(pick.adjacent(0, false), None);
        assert_eq!(pick.adjacent(3, true), Some(0));
        assert_eq!(pick.adjacent(3, false), Some(2));
        pick = Selection::knot(0, 3);
        pick.toggle(1);
        assert_eq!(pick.adjacent(3, false), Some(2));
        assert!(pick.restack(3, false).is_none());
        let mut top = spline();
        top.style.color = 0x123456;
        let mut board = Drawing {
            size: Pt(12000, 9000),
            objects: vec![spline(), top],
        };
        let original = board.clone();
        let (change, after) = pick.restack(2, true).unwrap();
        let mut step = Step {
            change,
            before: pick.clone(),
            after,
        };
        let mut template = None;
        step.swap(&mut board, &mut pick, &mut template, false);
        assert_eq!(pick.object, Some(1));
        assert_eq!(pick.knots, [3, 1]);
        assert!(pick.restack(2, true).is_none());
        assert_eq!(pick.adjacent(2, true), Some(0));
        assert_eq!(board.objects[1], original.objects[0]);
        assert_eq!(
            Drawing::parse(&board.rewrite(&original.code("\n"), "\n")),
            Some(board.clone())
        );
        step.swap(&mut board, &mut pick, &mut template, true);
        assert_eq!(board, original);
        assert_eq!(pick, step.before);
    }

    #[test]
    fn pick_nearest_in_a_cluster_and_anchor_group_transforms() {
        let mut o = spline();
        o.points.insert(1, Pt(1100, 3025));
        assert_eq!(o.nearest_handle(Pt(1090, 3010), 120.), Some(1));
        let mut selection = Selection::whole(0);
        selection.toggle(2);
        selection.toggle(4);
        selection.toggle(2);
        selection.toggle(2);
        assert_eq!(selection.active(), Some(2));
        let delta = knot_delta(o.points[2], Pt(240, -50), true, true);
        assert_eq!(delta, Pt(343, 0));
        assert_eq!(knot_delta(o.points[2], Pt(3, -12), false, true), Pt(0, -12));
        let moved = o.moved_knots(&selection.knots, delta);
        assert_eq!(moved.points[2], Pt(3500, 2019));
        assert_eq!(moved.points[4] - moved.points[2], o.points[4] - o.points[2]);
        assert_eq!(&moved.points[..2], &o.points[..2]);
        assert_eq!(moved.points[3], o.points[3]);
        let extra = selection.box_select(&o.points, Pt(1200, 3100), Pt(500, 2800), true);
        assert_eq!(extra.knots, [4, 2, 0, 1]);
        let replacement = extra.box_select(&o.points, Pt(500, 2800), Pt(1200, 3100), false);
        assert_eq!(replacement.knots, [0, 1]);
        assert_eq!(o.without_knots(&replacement.knots).points, o.points[2..]);
    }

    #[test]
    fn corners_follow_point_identity_across_structural_edits() {
        let mut o = spline();
        o.toggle_corners(&[2, 0, 1, 3]);
        assert_eq!(o.sharp, [1, 2]);
        o.toggle_corners(&[1]);
        let corner = o.points[2];
        assert_eq!(o.sharp, [2]);
        o.insert_knot(1, Pt(1500, 2100));
        assert_eq!(o.sharp, [3]);
        let mut path = Placement::extend(2, &o, 0).unwrap();
        path.push(Pt(500, 2000));
        let mut o = path.result(false, false, None);
        assert_eq!(o.sharp, [4]);
        o.reverse();
        assert_eq!(o.sharp, [1]);
        assert_eq!(o.points[o.sharp[0]], corner);
        o.toggle_closed(None, None);
        o.toggle_closed(Some(4), None);
        assert_eq!(o.sharp, [3]);
        let [first, second] = o.split(2).unwrap();
        assert!(first.sharp.is_empty());
        assert_eq!(second.sharp, [1]);
        let o = o.without_knots(&[1, 2]);
        assert_eq!(o.sharp, [1]);
        assert_eq!(o.points[1], corner);
        assert!(o.without_knots(&[1]).sharp.is_empty());
    }

    #[test]
    fn join_split_runs_at_either_end_and_never_drop_style() {
        let mut original = spline();
        original.sharp = vec![1, 2];
        let [left, right] = original.split(1).unwrap();
        for reverse in [true, false] {
            let mut a = left.clone();
            let mut b = right.clone();
            if reverse {
                a.reverse();
                b.reverse();
            }
            let k = if reverse { 0 } else { 1 };
            let j = if reverse { b.points.len() - 1 } else { 0 };
            let p = Placement::extend(0, &left, 1).unwrap();
            let q = Placement::extend(1, &right, 0).unwrap();
            assert_eq!(p.join(&b, j), Some((original.clone(), 1)));
            assert_eq!(q.join(&a, k), Some((original.clone(), 1)));
            a.style.color = 0xff4455;
            assert!(q.join(&a, k).is_none());
        }
        let mut extra = right.clone();
        extra.points[0] = Pt(4400, 2050);
        let mut path = Placement::extend(0, &left, 1).unwrap();
        path.push(Pt(4030, 2000));
        let (merged, k) = path.join(&extra, 0).unwrap();
        assert_eq!(k, 3);
        assert_eq!(merged.points.len(), 6);
        assert_eq!(merged.sharp, [1, 3, 4]);
        assert_eq!(merged.points[k], extra.points[0]);
    }

    #[test]
    fn extending_either_end_keeps_direction_style_and_the_original_until_commit() {
        let o = spline();
        let size = Pt(10000, 6000);
        assert!(Placement::extend(1, &o, 1).is_none());
        for (k, extra) in [(0, Pt(500, 2300)), (3, Pt(8500, 2800))] {
            let mut path = Placement::extend(1, &o, k).unwrap();
            path.tail = Some(extra);
            assert_eq!(path.result(false, false, None), o);
            let preview = path.result(true, false, None);
            assert_eq!(preview.points.len(), 5);
            assert!(preview.valid(size));
            path.push(extra);
            let result = path.result(false, false, None);
            assert_eq!(result, preview);
            assert_eq!(result.tool, o.tool);
            let selected = path.selection(1);
            assert_eq!(result.points[selected.single().unwrap()], extra);
            assert_eq!(result.without_knots(&selected.knots), o);
            assert!(path.back());
            assert_eq!(path.result(false, false, None), o);
            assert!(path.can_redo());
            path.redo();
            assert_eq!(path.result(false, false, None), result);
            assert!(path.back());
            path.push(Pt(500, 2200));
            assert!(!path.can_redo());
            assert!(path.back());
            assert!(!path.back());
            assert_eq!(path.result(false, false, None), o);
        }
    }

    #[test]
    fn open_from_chosen_point_and_split_are_reversible_edits() {
        let mut o = spline();
        o.toggle_closed(None, Some(0xaabbcc));
        let original = o.points.clone();
        assert!(o.split(2).is_none());
        assert!(Placement::extend(0, &o, 0).is_none());
        o.toggle_closed(Some(2), None);
        assert_eq!(
            o.points,
            [original[2], original[3], original[0], original[1]]
        );
        assert_eq!(o.style.fill, None);
        assert!(o.split(0).is_none() && o.split(3).is_none());
        let parts = o.split(2).unwrap();
        assert_eq!(parts[0].points, o.points[..3]);
        assert_eq!(parts[1].points, o.points[2..]);
        let mut scene = Drawing {
            size: Pt(12000, 6000),
            objects: vec![spline(), o.clone(), spline()],
        };
        let original = scene.clone();
        let mut pick = Selection::knot(1, 2);
        let mut template = None;
        let mut step = Step {
            change: Change::Objects {
                index: 1,
                count: 1,
                other: parts.to_vec(),
            },
            before: pick.clone(),
            after: Selection::knot(2, 0),
        };
        step.swap(&mut scene, &mut pick, &mut template, false);
        assert_eq!(scene.objects.len(), 4);
        assert_eq!(&scene.objects[1..=2], &parts);
        assert_eq!(pick, Selection::knot(2, 0));
        pick = Selection::whole(3);
        step.swap(&mut scene, &mut pick, &mut template, true);
        assert_eq!(scene, original);
        assert_eq!(pick, Selection::knot(1, 2));
        step.swap(&mut scene, &mut pick, &mut template, false);
        assert_eq!(scene.objects[3], original.objects[2]);
        assert_eq!(pick, Selection::knot(2, 0));
    }

    #[test]
    fn code_preview_picks_the_closest_knot_and_resolves_ties_in_paint_order() {
        let mut scene = Drawing {
            size: Pt(10000, 5000),
            objects: vec![spline(), spline()],
        };
        let at = scene.objects[0].points[0];
        assert_eq!(scene.knob_at(at, 100.), Some(Selection::knot(1, 0)));
        scene.objects[1].points[0].0 += 50;
        assert_eq!(scene.knob_at(at, 100.), Some(Selection::knot(0, 0)));
        assert_eq!(scene.knob_at(Pt(200, 200), 100.), None);
    }

    #[test]
    fn changing_only_the_code_layout_is_a_reversible_edit() {
        let mut scene = Drawing {
            size: Pt(10000, 5000),
            objects: vec![spline()],
        };
        let mut pick = Selection::knot(0, 1);
        let mut template = None;
        let raw = scene.code("\n").replace(", pt(", ",\n        pt(");
        let mut step = Step {
            change: Change::Code(scene.clone(), Some(raw.clone())),
            before: pick.clone(),
            after: Selection::knot(0, 2),
        };
        for undo in [false, true, false] {
            step.swap(&mut scene, &mut pick, &mut template, undo);
            assert_eq!(template.as_deref(), (!undo).then_some(raw.as_str()));
            assert_eq!(pick.single(), Some(if undo { 1 } else { 2 }));
        }
    }

    #[test]
    fn corner_at_a_split_endpoint_survives_editing_other_points() {
        let mut o = spline();
        o.sharp = vec![0, 3];
        o.toggle_corners(&[0, 1, 2, 3]);
        assert_eq!(o.sharp, [0, 1, 2, 3]);
        o.toggle_corners(&[0, 1, 2, 3]);
        assert_eq!(o.sharp, [0, 3]);
    }

    #[test]
    fn closure_uses_the_other_endpoint_and_never_takes_the_hover_as_a_vertex() {
        let o = spline();
        let mut path = Placement::extend(2, &o, 0).unwrap();
        assert!(path.near_start(o.points[3], 1.));
        path.tail = Some(o.points[3]);
        let closed = path.result(true, true, Some(0xaaaaaa));
        assert!(closed.closed());
        assert_eq!(closed.style.fill, Some(0xaaaaaa));
        assert_eq!(closed.points, o.points);
        let mut path = Placement::new(Object::new(
            Tool::THROUGH,
            o.points[0],
            o.style,
            String::new(),
        ));
        assert!(!path.ready());
        path.push(o.points[1]);
        assert!(path.ready());
        assert!(!path.near_start(o.points[0], 1.));
        path.tail = Some(o.points[2]);
        assert_eq!(path.result(false, false, None).points, o.points[..2]);
        assert!(path.back());
        assert!(!path.back());
    }
}
