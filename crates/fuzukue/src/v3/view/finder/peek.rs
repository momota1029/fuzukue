//! One transient preview for the whole desk. The overlay never owns focus,
//! mutates the manuscript, or visits a page just to obtain a thumbnail.
use super::*;
use gpui_kit::{ObjectFit, Task};

#[derive(Default)]
pub(super) struct Peek {
    hover: Option<(usize, Option<Site>)>,
    timer: Option<Task<()>>,
    card: Option<Card>,
    warm: Option<Instant>,
    scrolled: Option<Instant>,
    plate: Option<Plate>,
}
struct Card {
    i: usize,
    origin: Option<Site>,
    anchor: (f32, f32),
    pinned: bool,
    inside: bool,
    reveal: bool,
    expanded: bool,
    past: Vec<usize>,
}
impl Peek {
    pub(super) fn reset(&mut self, cx: &mut Cx) {
        self.drop_plate(cx);
        *self = Self::default();
    }
    fn drop_plate(&mut self, cx: &mut Cx) {
        if let Some(image) = self.plate.take().and_then(|p| p.image) {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }
    fn close(&mut self) {
        self.timer = None;
        self.hover = None;
        self.card = None;
    }
    fn held(&self) -> bool {
        self.card.as_ref().is_some_and(|c| c.pinned || c.inside)
    }
}
fn wait_ms(speed: u8, warm: bool) -> u64 {
    match speed {
        1 => 0,
        2 => 500,
        _ if warm => 50,
        _ => 150,
    }
}
fn position(anchor: (f32, f32), vw: f32, vh: f32) -> (f32, f32, f32, f32) {
    let width = 382f32.min((vw - 16.).max(1.));
    let (x, y) = anchor;
    let left = (x - 38.).clamp(8., (vw - width - 8.).max(8.));
    let above = y > vh - y;
    let free = ((if above { y } else { vh - y }) - 25.).clamp(90., 344.);
    let top = if above { y - free - 16. } else { y + 16. };
    (left, top.clamp(6., (vh - free - 6.).max(6.)), width, free)
}
impl Navigator {
    pub(crate) fn hover_disabled(&self) -> bool {
        self.ledger.no_hover
    }
    pub(crate) fn hover_wait(&self) -> Duration {
        Duration::from_millis(wait_ms(self.ledger.hover_speed, false))
    }
    pub(in crate::view::finder) fn clear_peek(&mut self) {
        self.dock.peek.close();
        self.dock.reveal = false;
    }
}
impl Desk {
    pub(crate) fn close_peek(&mut self) {
        self.navigator.dock.peek.close()
    }
    pub(crate) fn peek_scroll(&mut self) {
        let p = &mut self.navigator.dock.peek;
        p.scrolled = Some(Instant::now());
        if !p.held() {
            p.close()
        }
    }
    fn peek_leave(&mut self, w: &mut Window, cx: &mut Cx) {
        let p = &mut self.navigator.dock.peek;
        p.timer = None;
        if p.held() || p.card.is_none() {
            return;
        }
        let wait = cx.background_executor().timer(Duration::from_millis(250));
        p.timer = Some(cx.spawn_in(w, async move |desk, cx| {
            wait.await;
            let _ = desk.update_in(cx, |s, _, cx| {
                let p = &mut s.navigator.dock.peek;
                if p.hover.is_none() && !p.held() {
                    p.card = None;
                    cx.notify()
                }
            });
        }));
    }
    pub(crate) fn peek_hover(
        &mut self,
        i: usize,
        from: Option<Site>,
        over: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !over {
            if self.navigator.dock.peek.hover == Some((i, from)) {
                self.navigator.dock.peek.hover = None;
                self.peek_leave(w, cx);
            }
            return;
        }
        if self.navigator.ledger.no_hover
            || !self.nav_live(cx)
            || self.navigator.index.rows.get(i).is_none()
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
            || w.has_active_dialog(cx)
        {
            return;
        }
        let speed = self.navigator.ledger.hover_speed;
        let p = &mut self.navigator.dock.peek;
        if p.held()
            || p.scrolled
                .is_some_and(|t| t.elapsed() < Duration::from_millis(95))
        {
            return;
        }
        p.hover = Some((i, from));
        p.timer = None;
        if p.card
            .as_ref()
            .is_some_and(|c| c.i == i && c.origin == from)
        {
            return;
        }
        let warm = p.card.is_some()
            || p.warm
                .is_some_and(|t| t.elapsed() < Duration::from_millis(850));
        let wait = cx
            .background_executor()
            .timer(Duration::from_millis(wait_ms(speed, warm)));
        let edition = self.navigator.index.clone();
        p.timer = Some(cx.spawn_in(w, async move |desk, cx| {
            wait.await;
            let _ = desk.update_in(cx, |s, w, cx| {
                let p = &s.navigator.dock.peek;
                if p.hover == Some((i, from))
                    && !p.held()
                    && Arc::ptr_eq(&edition, &s.navigator.index)
                    && s.nav_live(cx)
                    && !w.has_active_dialog(cx)
                    && !s.navigator.ledger.no_hover
                {
                    s.show_peek(i, from, false, w, cx);
                }
            });
        }));
    }
    fn show_peek(
        &mut self,
        i: usize,
        origin: Option<Site>,
        keyboard: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let mouse = w.mouse_position();
        let anchor = if keyboard {
            (f32::from(w.viewport_size().width) * 0.5, 80.)
        } else {
            (mouse.x.into(), mouse.y.into())
        };
        let p = &mut self.navigator.dock.peek;
        p.card = Some(Card {
            i,
            origin,
            anchor,
            pinned: keyboard,
            inside: false,
            reveal: false,
            expanded: false,
            past: vec![],
        });
        p.warm = Some(Instant::now());
        self.load_peek(w, cx);
        cx.notify()
    }
    pub(crate) fn peek_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) -> bool {
        if w.has_marked_text(cx) || w.has_active_dialog(cx) {
            return false;
        }
        if e.keystroke.key == "escape" && self.navigator.dock.peek.card.is_some() {
            self.close_peek();
            cx.notify();
            return true;
        }
        if e.keystroke.key == "o"
            && e.keystroke.modifiers.control
            && e.keystroke.modifiers.shift
            && self.nav_live(cx)
            && self.columns_active()
        {
            if let Some(i) = self.nav_here(cx).or(self.navigator.current) {
                self.show_overview(self.navigator.index.paragraph(i), false, cx);
                return true;
            }
        }
        if e.keystroke.key == "p"
            && e.keystroke.modifiers.control
            && e.keystroke.modifiers.shift
            && self.nav_live(cx)
            && !self.dialogue()
        {
            let pending = self.navigator.dock.peek.hover.map(|a| a.0);
            if let Some(i) = pending.or_else(|| self.nav_here(cx)) {
                self.show_peek(i, None, true, w, cx);
                return true;
            }
        }
        false
    }
    fn open_nested(&mut self, to: Option<usize>, w: &mut Window, cx: &mut Cx) {
        let Some(c) = self.navigator.dock.peek.card.as_mut() else {
            return;
        };
        if let Some(k) = to {
            if c.past.len() >= 32 {
                c.past.remove(0);
            }
            c.past.push(c.i);
            c.i = k;
        } else if let Some(k) = c.past.pop() {
            c.i = k
        }
        c.expanded = false;
        c.reveal = false;
        self.load_peek(w, cx);
    }
    fn peek_crop(&self, cx: &Cx) -> Option<(u64, Site)> {
        let nav = &self.navigator;
        let c = nav.dock.peek.card.as_ref()?;
        let idx = &nav.index;
        let r = idx.rows.get(c.i)?;
        if !self.nav_live(cx)
            || idx.hidden.contains(&c.i)
            || ((r.clue || r.concealed()) && !(c.reveal || nav.dock.columns.study_visible(r.clue)))
        {
            return None;
        }
        let k = idx
            .argument
            .get(&c.i)
            .and_then(|a| a.primary)
            .unwrap_or(c.i);
        if idx.guarded(k, &nav.dock.columns) && (k != c.i || !c.reveal) {
            return None;
        }
        let r = idx.rows.get(k)?;
        if !matches!(r.kind, Kind::Figure | Kind::Formula)
            && !r.body.contains('\u{fffc}')
            && !c.expanded
        {
            return None;
        }
        let b = idx.crop(k)?;
        // Do not let an image of a nearby hidden solution bypass its mask.
        if idx.bands.get(&b.page)?.iter().any(|(id, s)| {
            *id != r.id
                && s.top < b.bottom
                && s.bottom > b.top
                && idx
                    .by_id
                    .get(id)
                    .is_some_and(|k| idx.hidden.contains(k) || idx.rows[*k].concealed())
        }) {
            return None;
        }
        Some((self.paper.read(cx).edition()?, b))
    }
    pub(crate) fn load_peek(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some((rev, b)) = self.peek_crop(cx) else {
            return;
        };
        let page = b.page;
        if self
            .navigator
            .dock
            .peek
            .plate
            .as_ref()
            .is_some_and(|p| p.revision == rev && p.page == page)
            || self.redraw
        {
            return;
        }
        let Some(mut renderer) = self.render.take() else {
            return;
        };
        let id = self.draw_id;
        renderer.canvas.tone = paper::Tone::current(cx);
        cx.spawn_in(w, async move |desk, cx| {
            let (renderer, result) = smol::unblock(move || {
                let result = renderer.adjacent(rev, page, 1280);
                (renderer, result)
            })
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.render = Some(renderer);
                if id != s.draw_id || s.redraw {
                    return;
                }
                if s.peek_crop(cx).map(|(r, b)| (r, b.page)) != Some((rev, page)) {
                    // A second hover could not take the renderer while the first
                    // page was being fetched. Service only the latest request.
                    s.load_peek(w, cx);
                    return;
                }
                let p = &mut s.navigator.dock.peek;
                p.drop_plate(cx);
                p.plate = Some(Plate {
                    revision: rev,
                    page,
                    image: result.ok().map(|p| p.reference_frame().1),
                });
                cx.notify();
            });
        })
        .detach();
    }
    fn peek_image(
        &self,
        width: f32,
        fit_height: Option<f32>,
        cx: &Cx,
    ) -> Option<(AnyElement, f32)> {
        let (revision, b) = self.peek_crop(cx)?;
        let image = self
            .navigator
            .dock
            .peek
            .plate
            .as_ref()
            .filter(|p| p.revision == revision && p.page == b.page)?
            .image
            .clone()?;
        let (x, y) = self.sheet;
        let mut scale = (width / (b.right - b.left).max(1.)).min(2.5);
        if let Some(available) = fit_height {
            scale = scale.min(available / (b.bottom - b.top).max(1.));
        }
        let h = (b.bottom - b.top) * scale;
        Some((
            div()
                .relative()
                .overflow_hidden()
                .flex_none()
                .w(px((b.right - b.left) * scale))
                .h(px(h))
                .child(
                    img(image)
                        .absolute()
                        .left(px(-b.left * scale))
                        .top(px(-b.top * scale))
                        .w(px(x * scale))
                        .h(px(y * scale))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            h,
        ))
    }
    pub(crate) fn peek_card(&self, w: &mut Window, cx: &mut Cx) -> Option<AnyElement> {
        let nav = &self.navigator;
        let d = &nav.dock;
        let card = d.peek.card.as_ref()?;
        if !self.nav_live(cx) || self.dialogue() || self.special() || w.has_active_dialog(cx) {
            return None;
        }
        let i = card.i;
        let idx = &nav.index;
        let r = idx.rows.get(i)?;
        let site = r.site;
        let from = card.origin;
        let blocked = idx.hidden.contains(&i)
            || ((r.concealed() || r.clue) && !d.columns.study_visible(r.clue));
        let locked = idx.hidden.contains(&i) || (blocked && !card.reveal);
        let full = idx;
        let title = if (card.reveal || d.columns.study_visible(r.clue))
            && !locked
            && (r.clue || r.concealed())
        {
            full.rows[i].caption()
        } else {
            Self::destination_title(idx, i)
        };
        let mut visible = d.columns.clone();
        if card.reveal && !idx.hidden.contains(&i) {
            visible.review_answers = true
        }
        let mut body = if locked {
            tr!("peek-protected").to_string()
        } else if card.expanded {
            full.intro(i, true)
        } else {
            idx.summary(i, &visible, 90)
        };
        let proof = idx
            .proof_map
            .get(&i)
            .and_then(|v| v.iter().copied().find(|&k| !idx.guarded(k, &visible)));
        if !locked && !card.expanded {
            if let Some(k) = proof {
                body.push_str(&format!(
                    "\n{} · {}",
                    tr!("outline-proof"),
                    idx.summary(k, &visible, 65)
                ));
            }
            if let Some(a) = idx.argument.get(&i) {
                for &k in a
                    .heading_items
                    .iter()
                    .filter(|&&k| !idx.guarded(k, &visible))
                    .take(2)
                {
                    body.push_str(&format!("\n{}", short(&idx.topic(k), 35)))
                }
                if !a.source.is_empty() {
                    body.push_str(&format!(
                        "\n{} · {}",
                        tr!("outline-source"),
                        short(&a.source, 60)
                    ))
                }
                if !a.lean.is_empty() {
                    body.push_str(&format!(
                        "\nLean · {} · {}",
                        short(&a.lean, 45),
                        tr!("outline-status")
                    ))
                }
            }
        }
        if !locked && card.expanded {
            if let Some(a) = idx.argument.get(&i) {
                for (key, value) in [
                    (tr!("outline-premise"), &a.premise),
                    (tr!("outline-result"), &a.conclusion),
                    (tr!("outline-code"), &a.code),
                    ("Lean", &a.lean),
                    (tr!("outline-record"), &a.record),
                    (tr!("outline-status"), &a.status),
                ] {
                    if !value.is_empty() {
                        body.push_str(&format!(
                            "\n{} · {key} · {}",
                            tr!("outline-author"),
                            short(value, 140)
                        ));
                    }
                }
            }
            if !self.study_restricted() {
                for note in self
                    .outline_annotations(i)
                    .into_iter()
                    .chain(self.outline_comments(&r.body, r.key(), &idx.revision))
                    .take(6)
                {
                    body.push_str(&format!("\n{note}"));
                }
            }
        }
        let (left, top, width, max_h) = position(
            card.anchor,
            w.viewport_size().width.into(),
            w.viewport_size().height.into(),
        );
        let mut path = idx.path(i, true);
        path.retain(|&k| k != i);
        if locked && (r.concealed() || r.clue) {
            if let Some(&q) = idx.peers(i).iter().find(|&&k| {
                !idx.rows[k].concealed() && !idx.rows[k].clue && idx.rows[k].kind == Kind::Heading
            }) {
                path = idx.path(q, true);
                path.retain(|&k| k != q);
            }
        }
        let context = path
            .iter()
            .map(|&k| Self::destination_title(idx, k))
            .collect::<Vec<_>>()
            .join(" › ");
        let mut head = h_flex()
            .flex_none()
            .w_full()
            .bg(rgb(SOFT))
            .px_2()
            .gap_1()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(rgb(GREEN))
                    .child(if context.is_empty() {
                        r.kind.name().into()
                    } else {
                        context
                    }),
            );
        head = head
            .child(btn(
                "peek-pin",
                if card.pinned {
                    tr!("nav-release")
                } else {
                    tr!("nav-pin-side")
                },
                card.pinned,
                cx,
                |s, _, _| {
                    if let Some(c) = s.navigator.dock.peek.card.as_mut() {
                        c.pinned ^= true
                    }
                },
            ))
            .child(btn("peek-x", "×", false, cx, |s, _, _| s.close_peek()));
        let mut text = v_flex()
            .id(("peek-content", i))
            .w_full()
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .font_semibold()
                    .text_size(px(15.))
                    .text_color(rgb(GREEN))
                    .child(title.clone()),
            );
        let mut height = 142.;
        let fit = (!card.expanded).then_some(if r.kind == Kind::Figure {
            (max_h - height - 32.).max(65.)
        } else {
            74.
        });
        let image = self.peek_image(width - 30., fit, cx);
        let illustrated = image.is_some();
        if let Some((image, h)) = image {
            text = text.child(image);
            height += h;
        }
        let intro = if illustrated && !card.expanded {
            let math = idx
                .argument
                .get(&i)
                .and_then(|a| idx.argument.get(&a.primary.unwrap_or(i)))
                .map(|a| a.math.as_str())
                .unwrap_or("");
            body.strip_prefix(math).unwrap_or(&body).trim().to_string()
        } else {
            body.replace('\u{fffc}', "…")
        };
        if !intro.trim().is_empty()
            && intro != title
            && (!illustrated || !matches!(r.kind, Kind::Figure | Kind::Formula) || card.expanded)
        {
            height += 22.
                * intro
                    .lines()
                    .map(|s| 1 + s.chars().count() / 23)
                    .sum::<usize>() as f32;
            text = text.child(
                div()
                    .flex_none()
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .whitespace_normal()
                    .child(intro),
            );
        }
        if blocked && !idx.hidden.contains(&i) {
            height += 34.;
            text = text.child(btn(
                "peek-reveal",
                if locked {
                    tr!("peek-reveal")
                } else {
                    tr!("nav-mask")
                },
                false,
                cx,
                |s, w, cx| {
                    if let Some(c) = s.navigator.dock.peek.card.as_mut() {
                        c.reveal ^= true
                    }
                    s.load_peek(w, cx)
                },
            ));
        }
        if !locked {
            let mut actions = h_flex().w_full().flex_none().child(btn(
                "peek-detail",
                if card.expanded {
                    tr!("outline-fold")
                } else {
                    tr!("outline-show")
                },
                card.expanded,
                cx,
                |s, w, cx| {
                    if let Some(c) = s.navigator.dock.peek.card.as_mut() {
                        c.expanded ^= true;
                        c.pinned = true;
                    }
                    s.load_peek(w, cx)
                },
            ));
            if let Some(k) = proof {
                let edition = idx.clone();
                actions = actions.child(btn(
                    "peek-proof",
                    tr!("nav-proof"),
                    false,
                    cx,
                    move |s, w, cx| {
                        if Arc::ptr_eq(&edition, &s.navigator.index) {
                            s.close_peek();
                            s.navigate_to(from, edition.rows[k].site, w, cx)
                        }
                    },
                ))
            }
            text = text.child(actions);
            height += 34.;
        }
        let mut related = idx.peers(i).to_vec();
        if let Some(claim) = idx.claim(i).filter(|_| !locked) {
            related.push(claim)
        }

        if !locked {
            for k in idx.targets(i) {
                if !related.contains(&k) {
                    related.push(k)
                }
            }
        }
        if !card.past.is_empty() {
            text = text.child(btn("peek-back", tr!("peek-back"), false, cx, |s, w, cx| {
                s.open_nested(None, w, cx)
            }));
            height += 36.;
        }
        let limit = if card.expanded {
            24
        } else if locked {
            2
        } else if height + 36. < max_h {
            1
        } else {
            0
        };
        for k in related
            .into_iter()
            .filter(|&k| k != i && !idx.hidden.contains(&k))
            .take(limit)
        {
            text = text.child(
                div()
                    .id(("peek-related", k))
                    .cursor_pointer()
                    .flex_none()
                    .w_full()
                    .text_sm()
                    .text_color(rgb(GREEN))
                    .hover(|d| d.bg(rgb(SOFT)))
                    .child(format!("↗ {}", idx.topic(k)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.open_nested(Some(k), w, cx);
                        cx.notify()
                    })),
            );
            height += 30.;
        }
        let distance = match site.page.cmp(&self.page) {
            std::cmp::Ordering::Less => tr!("step-ago", n = self.page - site.page),
            std::cmp::Ordering::Greater => tr!("step-ahead", n = site.page - self.page),
            _ => tr!("step-same").into(),
        };
        let edition = idx.clone();
        let side = idx.clone();
        let foot = h_flex()
            .flex_none()
            .w_full()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(rgb(LINE))
            .child(
                label(format!("p.{} · {distance}", site.page + 1))
                    .min_w_0()
                    .flex_1()
                    .truncate(),
            )
            .child(btn(
                "peek-outline",
                tr!("outline-tab"),
                false,
                cx,
                move |s, _, cx| s.show_overview(i, true, cx),
            ))
            .child(btn(
                "peek-main",
                tr!("nav-main"),
                true,
                cx,
                move |s, w, cx| {
                    if Arc::ptr_eq(&edition, &s.navigator.index) {
                        s.close_peek();
                        s.navigate_to(from, site, w, cx)
                    }
                },
            ))
            .child(btn(
                "peek-side",
                tr!("nav-side"),
                false,
                cx,
                move |s, w, cx| {
                    if Arc::ptr_eq(&side, &s.navigator.index) {
                        s.close_peek();
                        s.open_alongside(site, w, cx)
                    }
                },
            ));
        let h = height.min(max_h);
        let y = if top < card.anchor.1 {
            top + max_h - h
        } else {
            top
        };
        Some(
            v_flex()
                .id("destination-preview")
                .absolute()
                .left(px(left))
                .top(px(y))
                .w(px(width))
                .h(px(h))
                .occlude()
                .bg(rgb(PAPER))
                .rounded_lg()
                .border_1()
                .border_color(rgb(LINE))
                .shadow_lg()
                .overflow_hidden()
                .on_hover(cx.listener(|s, over: &bool, w, cx| {
                    let p = &mut s.navigator.dock.peek;
                    if let Some(c) = p.card.as_mut() {
                        c.inside = *over
                    }
                    if *over {
                        p.timer = None
                    } else if p.hover.is_none() {
                        s.peek_leave(w, cx)
                    }
                }))
                .child(head)
                .child(text)
                .child(foot)
                .into_any_element(),
        )
    }
    pub(super) fn peek_controls(&self, cx: &Cx) -> AnyElement {
        let d = &self.navigator.dock;
        let log = &self.navigator.ledger;
        let speed = if log.no_hover { 3 } else { log.hover_speed };
        let mut bar = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .px_2()
            .child(label(tr!("nav-hover")));
        for (k, title) in [
            (1, tr!("peek-now")),
            (0, tr!("peek-fast")),
            (2, tr!("nav-normal")),
            (3, tr!("peek-off")),
        ] {
            bar = bar.child(btn(
                &format!("peek-speed-{k}"),
                title,
                speed == k,
                cx,
                move |s, _, cx| {
                    s.close_peek();
                    s.navigator.ledger.no_hover = k == 3;
                    s.navigator.ledger.hover_speed = if k < 3 { k } else { 0 };
                    s.nav_save();
                    s.nav_configure(cx)
                },
            ));
        }
        if !self.navigator.index.practice.is_empty() || !self.navigator.index.companions.is_empty()
        {
            for (k, title) in [
                (0, tr!("peek-questions")),
                (1, tr!("peek-clues")),
                (2, tr!("outline-proof")),
                (3, tr!("outline-answer")),
                (4, tr!("peek-review")),
            ] {
                let c = &d.columns;
                let on = match k {
                    0 => c.hide_clues,
                    1 => !c.hide_clues && c.hide_answers && !c.sketch_only,
                    2 => c.sketch_only,
                    3 => c.review_answers && c.hide_proofs,
                    _ => c.review_answers && !c.hide_proofs,
                };
                bar = bar.child(btn(
                    &format!("study-phase-{k}"),
                    title,
                    on,
                    cx,
                    move |s, _, cx| {
                        s.close_peek();
                        let d = &mut s.navigator.dock;
                        d.reveal = false;
                        d.columns.hide_clues = k == 0;
                        d.columns.hide_answers = k < 3;
                        d.columns.review_answers = k >= 3;
                        d.columns.hide_proofs = k < 4;
                        d.columns.sketch_only = k == 2;
                        s.navigator.writing = false;
                        s.save_columns();
                        s.nav_configure(cx)
                    },
                ));
            }
        }
        bar.child(btn(
            "peek-audit",
            format!(
                "{} · {}",
                tr!("peek-audit"),
                self.navigator.index.audit.len() + self.navigator.index.warnings.len()
            ),
            d.audit_open,
            cx,
            |s, _, _| {
                let d = &mut s.navigator.dock;
                d.audit_open ^= true;
                d.units = false;
                d.menu = false;
            },
        ))
        .into_any_element()
    }
    pub(super) fn audit_panel(&self, cx: &Cx) -> AnyElement {
        let idx = &self.navigator.index;
        let mut area = v_flex()
            .id("link-check")
            .flex_none()
            .w_full()
            .max_h(px(175.))
            .overflow_y_scroll()
            .px_2()
            .py_1()
            .gap_1();
        area = area.child(
            h_flex()
                .flex_none()
                .child(label(format!(
                    "{} {}/{} · {} {}",
                    tr!("peek-count"),
                    idx.named_links,
                    idx.link_count,
                    tr!("peek-summary"),
                    idx.audit.len() + idx.warnings.len() + self.outline_reviews()
                )))
                .child(btn(
                    "peek-close",
                    tr!("peek-close"),
                    false,
                    cx,
                    |s, _, _| s.navigator.dock.audit_open = false,
                )),
        );
        let stale = self.outline_reviews();
        if stale > 0 {
            area = area.child(label(format!(
                "{} · {} {stale}",
                tr!("nav-journal"),
                tr!("outline-review")
            )));
        }
        for issue in &idx.warnings {
            area = area.child(label(issue.clone()));
        }
        for (n, (i, reason)) in idx.audit.iter().enumerate() {
            let k = *i;
            let r = &idx.rows[k];
            let to = idx.target(k).map(|j| idx.topic(j)).unwrap_or_default();
            let caption = if r.concealed() || r.clue {
                idx.topic(k)
            } else {
                r.link_text
                    .clone()
                    .unwrap_or_else(|| tr!("peek-source-label").into())
            };
            let at = r.site;
            let edition = idx.clone();
            area = area.child(
                div()
                    .id(("link-check-item", n))
                    .flex_none()
                    .text_sm()
                    .text_color(rgb(GREEN))
                    .cursor_pointer()
                    .hover(|v| v.bg(rgb(SOFT)))
                    .child(format!("p.{} · {reason} · {caption} → {to}", at.page + 1))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if Arc::ptr_eq(&edition, &s.navigator.index) {
                            s.navigate_to(None, at, w, cx)
                        }
                    })),
            );
        }
        area.into_any_element()
    }
}

#[cfg(all(test, target_os = "macos"))]
impl Desk {
    pub(crate) fn test_peek(&self) -> Option<Site> {
        self.navigator
            .dock
            .peek
            .card
            .as_ref()
            .map(|c| self.navigator.index.rows[c.i].site)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hints_need_an_explicit_study_stage() {
        let mut c = crate::waypoints::Columns::default();
        assert!(!c.study_visible(true));
        c.hide_answers = true;
        assert!(c.study_visible(true));
        assert!(!c.study_visible(false));
        c.hide_clues = true;
        assert!(!c.study_visible(true));
        c.review_answers = true;
        assert!(c.study_visible(false));
    }
    #[test]
    fn speed_and_bounds() {
        assert_eq!(
            [
                wait_ms(0, false),
                wait_ms(0, true),
                wait_ms(1, false),
                wait_ms(2, true)
            ],
            [150, 50, 0, 500]
        );
        for (w, h) in [(360., 540.), (1360., 860.)] {
            for (x, y) in [(0., 0.), (w / 2., h / 2.), (w - 1., h - 1.)] {
                let (left, top, width, height) = position((x, y), w, h);
                assert!(left >= 0. && top >= 0. && left + width <= w && top + height <= h);
                assert!(top > y || top + height < y);
            }
        }
    }
}
