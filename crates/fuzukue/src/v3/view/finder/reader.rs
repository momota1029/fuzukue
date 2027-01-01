use super::*;
use fuzukue_v3::layout::source_labels;
use gpui_kit::ObjectFit;

// A separate reader owns one raster, a bounded route and the edition at
// opening. Never take the editor's renderer or focus when turning a page.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    page: usize,
    target: Option<Site>,
}
#[derive(Clone, Copy)]
enum TurnPage {
    Go(Place),
    Back,
    Forward,
}
struct Trail {
    here: Place,
    past: VecDeque<Place>,
    future: Vec<Place>,
}
impl Trail {
    fn destination(&self, action: TurnPage, count: usize) -> Option<Place> {
        let to = match action {
            TurnPage::Go(p) => p,
            TurnPage::Back => *self.past.back()?,
            TurnPage::Forward => *self.future.last()?,
        };
        (to != self.here && to.page < count).then_some(to)
    }
    // Called only after successfully displaying the requested page.
    fn commit(&mut self, action: TurnPage, to: Place) {
        match action {
            TurnPage::Back => {
                self.past.pop_back();
                self.future.push(self.here);
            }
            TurnPage::Forward | TurnPage::Go(_) => {
                if matches!(action, TurnPage::Forward) {
                    self.future.pop();
                } else {
                    self.future.clear()
                }
                if self.past.len() == 128 {
                    self.past.pop_front();
                }
                self.past.push_back(self.here);
            }
        }
        self.here = to;
    }
}
pub(super) struct Detached {
    embedded: bool,
    image: Arc<RenderImage>,
    index: Arc<Index>,
    route: Trail,
    sheet: (f32, f32),
    count: usize,
    renderer: Option<Renderer>,
    request: Option<engine::Draw>,
    edition: Option<u64>,
    failed: bool,
}
impl Detached {
    fn navigate(&mut self, action: TurnPage, cx: &mut Context<Self>) {
        let Some(to) = self.route.destination(action, self.count) else {
            return;
        };
        let Some(mut renderer) = self.renderer.take() else {
            return;
        };
        self.failed = false;
        cx.notify();
        if to.page == self.route.here.page {
            self.renderer = Some(renderer);
            self.route.commit(action, to);
            return;
        }
        let mut request = self.request.take();
        let rev = self.edition;
        cx.spawn(async move |reader, cx| {
            let (renderer, request, result) = smol::unblock(move || {
                let result = match (rev, &mut request) {
                    (Some(r), _) => renderer.adjacent(r, to.page, 1440),
                    (_, Some(req)) => {
                        req.page = to.page;
                        renderer.draw(req)
                    }
                    _ => unreachable!(),
                };
                (renderer, request, result)
            })
            .await;
            let _ = reader.update(cx, |s, cx| {
                s.failed = true;
                if let Ok(p) = result {
                    if p.index == to.page
                        && p.count == s.count
                        && renderer.index.revision == s.index.revision
                    {
                        let (id, image) = p.reference_frame();
                        s.edition = Some(id);
                        s.index = renderer.index.clone();
                        let previous = std::mem::replace(&mut s.image, image);
                        cx.drop_image(previous, None);
                        s.route.commit(action, to);
                        s.failed = false;
                    }
                }
                if s.edition.is_none() {
                    s.request = request
                }
                s.renderer = Some(renderer);
                cx.notify();
            });
        })
        .detach();
    }
}
impl Render for Detached {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let here = self.route.here;
        let mut bar = h_flex()
            .flex_none()
            .when(!self.embedded, |b| b.h(px(38.)).gap_2())
            .when(self.embedded, |b| b.min_h(px(32.)).flex_wrap())
            .px_2()
            .bg(rgb(SOFT))
            .child(format!("p.{} / {}", here.page + 1, self.count));
        for (symbol, action) in [
            ("←", TurnPage::Back),
            ("→", TurnPage::Forward),
            (
                "‹",
                TurnPage::Go(Place {
                    page: here.page.wrapping_sub(1),
                    target: None,
                }),
            ),
            (
                "›",
                TurnPage::Go(Place {
                    page: here.page + 1,
                    target: None,
                }),
            ),
        ] {
            let enabled =
                self.renderer.is_some() && self.route.destination(action, self.count).is_some();
            let prefix = match action {
                TurnPage::Go(_) => symbol.to_owned(),
                _ => format!("{} {symbol}", tr!("nav-trail")),
            };
            let caption = self.route.destination(action, self.count).map_or_else(
                || symbol.to_owned(),
                |p| format!("{prefix} p.{}", p.page + 1),
            );
            let button = div().id(symbol).px_2().rounded_md().child(caption);
            bar = bar.child(if enabled {
                button
                    .cursor_pointer()
                    .hover(|x| x.bg(rgb(PAPER)))
                    .on_click(cx.listener(move |s, _, _, cx| s.navigate(action, cx)))
            } else {
                button.opacity(0.35)
            });
        }
        if self.renderer.is_none() {
            bar = bar.child("…")
        } else if self.failed {
            bar = bar.child(tr!("nav-side-error"))
        }
        let (x, y) = self.sheet;
        let scale = (f32::from(w.viewport_size().width) / x)
            .min((f32::from(w.viewport_size().height) - 38.) / y)
            .max(0.);
        let mut page = div()
            .relative()
            .flex_none()
            .w(px(scale * x))
            .h(px(scale * y))
            .child(
                img(self.image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        if self.embedded {
            page = page.w_full().h_auto().aspect_ratio(x / y);
        }
        if let Some(t) = here.target {
            page = page.child(
                div()
                    .absolute()
                    .left_0()
                    .w_full()
                    .top(relative(t.top / y))
                    .h(px(((t.bottom - t.top) * scale).max(5.)))
                    .bg(gpui_kit::rgba(0x15957936)),
            );
        }
        for (j, (hit, k)) in self.index.page_links(here.page).enumerate() {
            let dest = self.index.rows[k].site;
            page = page.child(
                div()
                    .id(("window-link", j))
                    .absolute()
                    .cursor_pointer()
                    .top(relative(hit.top / y))
                    .left(relative(hit.left / x))
                    .w(relative((hit.right - hit.left) / x))
                    .h(relative((hit.bottom - hit.top) / y))
                    .hover(|v| v.bg(gpui_kit::rgba(0x15957932)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.route.here == here {
                            s.navigate(
                                TurnPage::Go(Place {
                                    page: dest.page,
                                    target: Some(dest),
                                }),
                                cx,
                            );
                        }
                    })),
            );
        }
        v_flex()
            .size_full()
            .text_color(rgb(INK))
            .bg(rgb(PAPER))
            .child(bar)
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(page),
            )
    }
}
#[test]
fn separate_reader_turns_only_on_success_and_drops_forward_branch() {
    let at = |page| Place { page, target: None };
    let mut route = Trail {
        here: at(0),
        past: Default::default(),
        future: vec![],
    };
    assert_eq!(route.destination(TurnPage::Back, 3), None);
    assert_eq!(route.destination(TurnPage::Go(at(3)), 3), None);
    assert_eq!(route.destination(TurnPage::Go(at(1)), 3), Some(at(1)));
    assert_eq!(route.here, at(0));
    for (action, page) in [
        (TurnPage::Go(at(1)), 1),
        (TurnPage::Back, 0),
        (TurnPage::Forward, 1),
        (TurnPage::Back, 0),
        (TurnPage::Go(at(2)), 2),
    ] {
        let to = route.destination(action, 3).unwrap();
        route.commit(action, to);
        assert_eq!(to.page, page);
    }
    assert_eq!(route.destination(TurnPage::Forward, 3), None);
    for p in 3..200 {
        route.commit(TurnPage::Go(at(p)), at(p));
    }
    assert_eq!(route.past.len(), 128);
}
fn detached(reader: Detached, name: String, w: &mut Window, cx: &mut Cx) -> Result<()> {
    let parent = w.window_handle().window_id();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(700.), px(820.)), cx)),
        ..Default::default()
    };
    cx.open_window(options, move |w, cx| {
        w.set_window_title(&name);
        let child = w.window_handle();
        cx.new(|cx| {
            let close = cx.on_window_closed(move |cx, id| {
                if id == parent {
                    cx.defer(move |cx| {
                        let _ = child.update(cx, |_, w, _| w.remove_window());
                    });
                }
            });
            cx.on_release(move |s: &mut Detached, cx| {
                drop(close);
                cx.drop_image(s.image.clone(), None)
            })
            .detach();
            reader
        })
    })?;
    Ok(())
}

impl Desk {
    pub(in crate::view::finder) fn compare_document(
        &mut self,
        other: Option<External>,
        center: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let comparison_id = rand::random::<u64>();
        let local = self.file.clone();
        let file = other
            .as_ref()
            .map_or_else(|| local.clone(), |e| e.file.clone());
        let title = if other.is_none() {
            tr!("nav-previous-edition").to_owned()
        } else {
            fuzukue_v3::leaf(&file).to_owned()
        };
        let origin = other.clone();
        let version = self.navigator.index.revision.clone();
        let pairs = other
            .as_ref()
            .map(|e| self.registered_offsets(e))
            .unwrap_or_default();
        let previous = other
            .is_none()
            .then(|| self.previous_source.clone())
            .flatten();
        let inputs = if other.is_none() {
            self.inputs.clone()
        } else {
            Default::default()
        };
        let mut remote = self.config.endpoint.connection();
        let mut renderer = Renderer::new(self.config.endpoint.connection());
        let tone = paper::Tone::current(cx);
        self.navigator.dock.comparing = Some(comparison_id);
        self.status = format!("{} …", tr!("nav-compare-text"));
        cx.notify();
        cx.spawn(async move |desk, cx| {
            let loaded = smol::unblock(move || -> Result<_> {
                let (source, at) = if let Some(e) = other {
                    let Reply::Material { bytes } = remote.call(Request::ReadMaterial {
                        path: e.file.clone(),
                    })?
                    else {
                        bail!(tr!("nav-side-error"))
                    };
                    anyhow::ensure!(bytes.len() <= 48 * 1024 * 1024, tr!("nav-side-error"));
                    let src = String::from_utf8(STANDARD.decode(bytes)?)?;
                    anyhow::ensure!(
                        stamp(&src) == *e.revision && src.is_char_boundary(e.offset),
                        tr!("nav-source-changed")
                    );
                    (src, Some(e.offset))
                } else {
                    (previous.context(tr!("nav-stale"))?, None)
                };
                let request = engine::Draw {
                    file,
                    source,
                    inputs,
                    tone,
                    width_px: Some(1440),
                    page: 0,
                    remote: false,
                    revision: String::new(),
                };
                let mut p = renderer.draw(&request)?;
                let mut links = vec![];
                for (k, offset) in pairs {
                    if request.source.is_char_boundary(offset) {
                        if let Ok(Some(site)) = renderer.locate(offset) {
                            links.push((k, site))
                        }
                    }
                }
                let target = if let Some(offset) = at {
                    renderer.locate(offset)?
                } else {
                    None
                };
                if let Some(site) = target {
                    if site.page != 0 {
                        let rev = p.reference_frame().0;
                        p = renderer.adjacent(rev, site.page, 1440)?
                    }
                }
                let (page, count, sheet) = (p.index, p.count, (p.width_pt, p.height_pt));
                let (edition, image) = p.reference_frame();
                Ok((
                    links,
                    Detached {
                        embedded: true,
                        image,
                        index: renderer.index.clone(),
                        route: Trail {
                            here: Place { page, target },
                            past: VecDeque::new(),
                            future: vec![],
                        },
                        count,
                        sheet,
                        renderer: Some(renderer),
                        request: None,
                        edition: Some(edition),
                        failed: false,
                    },
                ))
            })
            .await;
            let _ = desk.update(cx, |s, cx| {
                let d = &mut s.navigator.dock;
                if d.comparing != Some(comparison_id) || s.file != local {
                    return;
                }
                d.comparing = None;
                match loaded {
                    Ok((links, reader)) => {
                        d.compared = origin;
                        d.linked = false;
                        d.last_pair = None;
                        d.correspondences = if version == s.navigator.index.revision {
                            links
                        } else {
                            vec![]
                        };
                        let entity = cx.new(|cx| {
                            cx.on_release(|r: &mut Detached, cx| {
                                cx.drop_image(r.image.clone(), None)
                            })
                            .detach();
                            reader
                        });
                        d.comparison = Some((title, entity));
                        d.menu = false;
                        if !center {
                            d.show(1);
                            d.right = Right::Comparison;
                        }
                        d.foreground_tab = center;
                        s.status.clear()
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(super) fn follow_registered_pair(&mut self, cx: &mut Cx) {
        let d = &self.navigator.dock;
        if !d.linked || d.right != Right::Comparison || d.foreground_tab || !self.nav_live(cx) {
            return;
        }
        let here = self.nav_here(cx).map(|i| self.navigator.index.paragraph(i));
        if here == d.last_pair {
            return;
        }
        let Some((_, site)) = d.correspondences.iter().find(|(i, _)| Some(*i) == here) else {
            self.navigator.dock.last_pair = None;
            return;
        };
        let Some((_, reader)) = &d.comparison else {
            return;
        };
        if reader.read(cx).renderer.is_none() {
            return;
        }
        let target = *site;
        reader.update(cx, |r, cx| {
            r.navigate(
                TurnPage::Go(Place {
                    page: target.page,
                    target: Some(target),
                }),
                cx,
            )
        });
        self.navigator.dock.last_pair = here;
    }
    pub(super) fn full_comparison(&self, center: bool, cx: &Cx) -> AnyElement {
        let d = &self.navigator.dock;
        if self.navigator.index.masks != (false, false) || self.navigator.index.mask_clues {
            return btn(
                "masked-comparison",
                tr!("nav-study-compare"),
                false,
                cx,
                |s, _, _| {
                    let d = &mut s.navigator.dock;
                    d.foreground_tab = false;
                    d.right = Right::Related;
                },
            );
        }
        let Some((title, reader)) = &d.comparison else {
            return label(tr!("nav-side-empty")).into_any_element();
        };
        let bar = h_flex()
            .flex_none()
            .flex_wrap()
            .child(
                label(format!("{} · {}", title, tr!("nav-check-only")))
                    .min_w_0()
                    .truncate(),
            )
            .when(!center && !d.correspondences.is_empty(), |bar| {
                bar.child(btn(
                    "linked-compare",
                    tr!("nav-linked-compare"),
                    d.linked,
                    cx,
                    |s, _, cx| {
                        let d = &mut s.navigator.dock;
                        d.linked ^= true;
                        d.last_pair = None;
                        s.follow_registered_pair(cx);
                    },
                ))
            })
            .child(btn(
                "compare-tab",
                if center {
                    tr!("nav-resume-editor")
                } else {
                    tr!("nav-main-tab")
                },
                false,
                cx,
                move |s, _, _| {
                    let d = &mut s.navigator.dock;
                    if center {
                        d.show(1);
                        d.right = Right::Comparison;
                    } else {
                        d.right = Right::Related;
                    }
                    d.foreground_tab = !center;
                },
            ))
            .child(btn("close-comparison", "×", false, cx, |s, _, _| {
                let d = &mut s.navigator.dock;
                d.foreground_tab = false;
                d.comparing = None;
                d.comparison = None;
                d.compared = None;
                d.correspondences.clear();
                d.linked = false;
                d.right = Right::Related;
            }));
        v_flex()
            .size_full()
            .min_h_0()
            .child(bar)
            .child(div().min_h_0().flex_1().child(reader.clone()))
            .into_any_element()
    }
    pub(super) fn change_panel(&self, cx: &Cx) -> AnyElement {
        if self.navigator.index.masks != (false, false) || self.navigator.index.mask_clues {
            return label(tr!("nav-study-compare")).into_any_element();
        }
        let Some(before) = self.previous_source.as_ref() else {
            return div().into_any_element();
        };
        let after = &self.base;
        let diff = similar::TextDiff::configure()
            .timeout(Duration::from_millis(100))
            .diff_lines(before, after);
        let mut list = v_flex()
            .id("changed-lines")
            .max_h(px(224.))
            .overflow_y_scroll()
            .p_2();
        let confirm = self.navigator.dock.undo_confirm;
        let expected = (stamp(before), stamp(after));
        list = list.child(
            h_flex()
                .flex_wrap()
                .child(label(tr!("nav-old-diff")))
                .child(btn(
                    "revert-edition",
                    if confirm {
                        tr!("nav-revert-confirm")
                    } else {
                        tr!("nav-revert")
                    },
                    false,
                    cx,
                    move |s, w, cx| {
                        let Some(old) = &s.previous_source else {
                            return;
                        };
                        if s.busy()
                            || s.dirty(cx)
                            || !s.conflicts.is_empty()
                            || w.has_marked_text(cx)
                            || s.paper.read(cx).composing()
                            || !s.source.read(cx).is_editable()
                            || (stamp(old), stamp(&s.base)) != expected
                        {
                            s.status = tr!("nav-stale").into();
                            return;
                        }
                        if !confirm {
                            s.navigator.dock.undo_confirm = true;
                            return;
                        }
                        s.source.update(cx, |e, cx| {
                            e.replace_range_atomically(0..s.base.len(), old, w, cx)
                        });
                        s.navigator.dock.see_changes = false;
                        s.navigator.dock.undo_confirm = false;
                    },
                ))
                .child(btn("close-diff", "×", false, cx, |s, _, _| {
                    s.navigator.dock.see_changes = false;
                    s.navigator.dock.undo_confirm = false;
                })),
        );
        let mut offset = 0;
        for (j, c) in diff.iter_all_changes().enumerate() {
            let at = offset;
            if c.tag() != similar::ChangeTag::Delete {
                offset += c.value().len()
            }
            if c.tag() == similar::ChangeTag::Equal {
                continue;
            }
            let text = format!("{} {}", c.tag(), c.value());
            list = list.child(
                div()
                    .id(("change-line", j))
                    .cursor_pointer()
                    .text_color(rgb(if c.tag() == similar::ChangeTag::Delete {
                        0x9b3435
                    } else {
                        GREEN
                    }))
                    .child(text)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !s.dirty(cx) && s.base.is_char_boundary(at) {
                            s.navigator.dock.see_changes = false;
                            s.jump_to_heading(at, w, cx)
                        }
                    })),
            );
        }
        list.into_any_element()
    }
    pub(crate) fn open_alongside(&mut self, site: Site, w: &mut Window, cx: &mut Cx) {
        if !self.nav_live(cx) || w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let idx = &self.navigator.index;
        if let Some(i) = idx.nearest(site).filter(|&i| idx.rows[i].site == site) {
            if f32::from(w.viewport_size().width) < 650. {
                let mut picker = Picker::new(Pane::Find, None);
                picker.choices = Some(vec![i]);
                picker.preview = Some(0);
                self.open_picker(picker, w, cx);
            } else {
                self.side_open(i, cx)
            }
        } else {
            self.status = tr!("nav-choose").into();
        }
    }
    pub(super) fn side_open(&mut self, i: usize, cx: &mut Cx) {
        if self.navigator.index.rows.get(i).is_none() || !self.nav_live(cx) {
            return;
        }
        let mut v = self.nav_visit(i, cx);
        v.caret = None;
        let d = &mut self.navigator.dock;
        d.show(1);
        d.paper_view = false;
        d.surroundings = false;
        d.columns.spread = false;
        d.page = None;
        d.reveal = false;
        d.other = None;
        d.other_source = None;
        d.view_pin = d.pinned.as_ref().is_some_and(|a| a.same(&v));
        if !d.view_pin {
            d.route.push(v.clone());
        }
        let log = &mut self.navigator.ledger;
        if !log.paused {
            if !log.side_history.last().is_some_and(|a| a.same(&v)) {
                log.side_history.push(v);
            }
            if log.side_history.len() > 512 {
                log.side_history.drain(..log.side_history.len() - 512);
            }
            self.capture_workspace(false, cx);
        }
        self.save_columns();
        cx.notify()
    }
    pub(crate) fn show_uses(&mut self, target: usize, w: &mut Window, cx: &mut Cx) {
        if !w.has_marked_text(cx) {
            self.select_links(Pane::Uses, target, w, cx);
        }
    }
    fn select_links(&mut self, pane: Pane, target: usize, w: &mut Window, cx: &mut Cx) {
        let d = &mut self.navigator.dock;
        d.pick_tab(pane, Some(target));
        d.list.query.clear();
        if let Some(q) = &d.query {
            q.update(cx, |e, cx| e.set_value("", w, cx));
        }
    }
    fn side_index(&self, cx: &Cx) -> Option<usize> {
        let d = &self.navigator.dock;
        if let Some(v) = d.at() {
            if v.file != self.file || v.app != self.tab_app() {
                return None;
            }
            let hits = self.navigator.index.resolve(v);
            if let [i] = hits.as_slice() {
                return Some(*i);
            }
            return None;
        }
        if d.other.is_some() {
            return None;
        }
        self.nav_here(cx)
    }
    fn wanted_page(&self, cx: &Cx) -> Option<(u64, usize)> {
        let d = &self.navigator.dock;
        if !d.active
            || !d.columns.visible[1]
            || d.native[1]
            || d.columns.notes[2]
            || !self.nav_live(cx)
        {
            return None;
        }
        let page = if d.columns.spread {
            self.page.checked_add(1)?
        } else {
            if !d.paper_view {
                return None;
            }
            d.at()?;
            let i = self.side_index(cx)?;
            let r = &self.navigator.index.rows[i];
            if (r.clue || r.concealed()) && !d.reveal && !d.columns.study_visible(r.clue) {
                return None;
            }
            d.page.unwrap_or(r.site.page)
        };
        (page < self.pages).then_some((self.paper.read(cx).edition()?, page))
    }
    // Use the existing accepted edition, never compose a second document in
    // the foreground. At most one request and one reference image are kept.
    pub(crate) fn load_reference_page(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some((revision, page)) = self.wanted_page(cx) else {
            self.navigator.dock.clear_page(cx);
            return;
        };
        if self
            .navigator
            .dock
            .plate
            .as_ref()
            .is_some_and(|p| p.revision == revision && p.page == page)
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
                let result = renderer.adjacent(revision, page, 1280);
                (renderer, result)
            })
            .await;
            let _ = desk.update_in(cx, |s, _, cx| {
                s.render = Some(renderer);
                if id != s.draw_id || s.redraw || s.wanted_page(cx) != Some((revision, page)) {
                    return;
                }
                s.navigator.dock.clear_page(cx);
                let image = result.ok().map(|p| p.reference_frame().1);
                s.navigator.dock.plate = Some(Plate {
                    revision,
                    page,
                    image,
                });
                cx.notify();
            });
        })
        .detach();
    }
    fn reference_controls(&self, cx: &Cx) -> AnyElement {
        let d = &self.navigator.dock;
        let mut row = h_flex().flex_wrap().flex_none();
        for (next, sym, dest) in [
            (false, "↩", d.route.past.back()),
            (true, "↪", d.route.future.last()),
        ] {
            if let Some(v) = dest {
                row = row.child(btn(
                    &format!("side-{sym}"),
                    format!(
                        "{} {sym} {}",
                        tr!("nav-trail"),
                        short(
                            if self.study_restricted() {
                                tr!("peek-protected")
                            } else {
                                v.safe_name()
                            },
                            14
                        )
                    ),
                    false,
                    cx,
                    move |s, _, _| s.navigator.dock.shift(next),
                ))
            }
        }
        if let Some(v) = &d.pinned {
            row = row
                .child(btn(
                    "fixed",
                    format!(
                        "● {}",
                        short(
                            if self.study_restricted() {
                                tr!("peek-protected")
                            } else {
                                v.safe_name()
                            },
                            12
                        )
                    ),
                    d.view_pin,
                    cx,
                    |s, _, _| {
                        let d = &mut s.navigator.dock;
                        d.view_pin = true;
                        d.page = None;
                        d.reveal = false;
                        d.columns.spread = false;
                    },
                ))
                .child(btn(
                    "side-tab",
                    tr!("nav-new-side"),
                    !d.view_pin,
                    cx,
                    |s, _, _| {
                        let d = &mut s.navigator.dock;
                        d.view_pin = false;
                        d.page = None;
                        d.reveal = false;
                        d.columns.spread = false;
                    },
                ));
        }
        if self.pages > 1 && (d.details || d.columns.spread) {
            row = row.child(btn(
                "spread",
                tr!("nav-spread"),
                d.columns.spread,
                cx,
                |s, _, _| {
                    s.navigator.dock.columns.spread ^= true;
                    s.save_columns();
                },
            ));
        }
        row.into_any_element()
    }
    fn page_view(&self, width: f32, site: Option<Site>, cx: &Cx) -> AnyElement {
        let d = &self.navigator.dock;
        let Some((rev, n)) = self.wanted_page(cx) else {
            return label("—").into_any_element();
        };
        let mut tools =
            h_flex()
                .flex_wrap()
                .flex_none()
                .child(label(format!("p.{} / {}", n + 1, self.pages)));
        if !d.columns.spread {
            for (caption, page) in [("‹", n.checked_sub(1)), ("›", Some(n + 1))] {
                if let Some(page) = page.filter(|p| *p < self.pages) {
                    tools = tools.child(btn(
                        &format!("ref-page-{caption}"),
                        format!("{caption} p.{}", page + 1),
                        false,
                        cx,
                        move |s, _, _| s.navigator.dock.page = Some(page),
                    ));
                }
            }
        }
        let Some(plate) = d
            .plate
            .as_ref()
            .filter(|p| p.page == n && p.revision == rev)
        else {
            return tools.child(label("…")).into_any_element();
        };
        let Some(image) = plate.image.clone() else {
            return tools.child(label(tr!("nav-side-error"))).into_any_element();
        };
        let snapshot = image.clone();
        let name = format!("{} · {}", fuzukue_v3::leaf(&self.file), tr!("nav-side"));
        tools = tools.child(btn(
            "ref-window",
            tr!("nav-window"),
            false,
            cx,
            move |s, w, cx| {
                if !s.nav_live(cx) || s.wanted_page(cx) != Some((rev, n)) || w.has_marked_text(cx) {
                    return;
                }
                let reader = Detached {
                    embedded: false,
                    image: snapshot.clone(),
                    index: s.navigator.index.clone(),
                    route: Trail {
                        here: Place {
                            page: n,
                            target: site.filter(|a| a.page == n),
                        },
                        past: Default::default(),
                        future: vec![],
                    },
                    count: s.pages,
                    sheet: s.sheet,
                    renderer: Some(Renderer::new(s.config.endpoint.connection())),
                    edition: None,
                    failed: false,
                    request: Some(engine::Draw {
                        width_px: Some(1440),
                        tone: paper::Tone::current(cx),
                        file: s.file.clone(),
                        source: crate::text(&s.source, cx),
                        page: n,
                        remote: s.remote,
                        revision: s.known.source.clone(),
                        inputs: if s.remote {
                            Files::new()
                        } else {
                            s.inputs.clone()
                        },
                    }),
                };
                if let Err(e) = detached(reader, name.clone(), w, cx) {
                    s.status = e.to_string()
                }
            },
        ));
        let (x, y) = self.sheet;
        let height = (width - 24.) * y / x.max(1.);
        let mut paper = div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(height))
            .child(img(image).size_full().object_fit(ObjectFit::Contain));
        if let Some(s) = site.filter(|s| s.page == n) {
            paper = paper.child(
                div()
                    .absolute()
                    .left_0()
                    .w_full()
                    .top(relative(s.top / y))
                    .h(px(6.).max(px((s.bottom - s.top) * height / y)))
                    .bg(gpui_kit::rgba(0x15957936)),
            );
        }
        // The raster already accounts for magnification. Keep link regions
        // in page fractions, scoped to this edition and this reference only.
        for (j, (site, target)) in self.navigator.index.page_links(n).enumerate() {
            let idx = self.navigator.index.clone();
            paper = paper.child(
                div()
                    .id(("side-page-link", j))
                    .absolute()
                    .cursor_pointer()
                    .top(relative(site.top / y))
                    .left(relative(site.left / x))
                    .w(relative((site.right - site.left) / x))
                    .h(relative((site.bottom - site.top) / y))
                    .hover(|r| r.bg(gpui_kit::rgba(0x15957932)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !w.has_marked_text(cx)
                            && Arc::ptr_eq(&idx, &s.navigator.index)
                            && s.wanted_page(cx) == Some((rev, n))
                        {
                            s.navigate_to(None, idx.rows[target].site, w, cx)
                        }
                    })),
            );
        }
        v_flex()
            .flex_none()
            .child(tools)
            .child(paper)
            .into_any_element()
    }
    pub(super) fn reader(&self, width: f32, cx: &Cx) -> AnyElement {
        let nav = &self.navigator;
        let d = &nav.dock;
        let idx = &nav.index;
        let root = v_flex()
            .size_full()
            .p_2()
            .gap_1()
            .child(self.reference_controls(cx))
            .child(line());
        if (idx.masks != (false, false) || idx.mask_clues) && (d.paper_view || d.columns.spread) {
            return root
                .child(btn(
                    "study-close-page",
                    tr!("nav-resume-editor"),
                    true,
                    cx,
                    |s, _, _| {
                        let d = &mut s.navigator.dock;
                        d.paper_view = false;
                        d.columns.spread = false;
                    },
                ))
                .into_any_element();
        }
        if d.columns.spread {
            return root
                .child(
                    v_flex()
                        .id("spread-view")
                        .min_h_0()
                        .flex_1()
                        .overflow_y_scroll()
                        .child(self.page_view(width, None, cx)),
                )
                .into_any_element();
        }
        let i = self.side_index(cx);
        let mut list = v_flex()
            .id(("reference-view", i.unwrap_or(usize::MAX)))
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .gap_2()
            .p_1();
        if self.study_restricted() && d.other.is_some() && !d.view_pin {
            return root
                .child(label(tr!("nav-study-compare")))
                .into_any_element();
        }
        if let Some(e) = d.other.as_ref().filter(|_| !d.view_pin) {
            let entry = e.clone();
            let mut controls = h_flex().flex_wrap().flex_none();
            if let Some(scan) = &d.other_source {
                let scan = scan.borrow();
                if let Some(pos) = scan.rows.iter().position(|r| {
                    r.file == e.file && r.offset == e.offset && r.revision == e.revision
                }) {
                    for (symbol, next) in [("‹", pos.checked_sub(1)), ("›", Some(pos + 1))] {
                        if let Some(adj) = next
                            .and_then(|k| scan.rows.get(k))
                            .filter(|r| r.file == e.file)
                        {
                            let r = adj.clone();
                            controls = controls.child(btn(
                                &format!("external-{symbol}"),
                                format!("{symbol} {}", short(&r.title, 15)),
                                false,
                                cx,
                                move |s, _, _| {
                                    s.navigator.dock.other = Some(r.clone());
                                },
                            ));
                        }
                    }
                    for r in scan
                        .rows
                        .iter()
                        .skip(pos)
                        .take(6)
                        .take_while(|r| r.file == e.file)
                    {
                        list = list.child(
                            div()
                                .flex_none()
                                .text_sm()
                                .when(r.offset == e.offset, |v| {
                                    v.font_semibold().text_color(rgb(GREEN))
                                })
                                .child(r.context.clone()),
                        );
                    }
                }
            } else {
                list = list.child(div().text_sm().child(e.context.clone()));
            }
            let saved = entry.clone();
            controls = controls.child(btn(
                "full-comparison",
                tr!("nav-compare-text"),
                true,
                cx,
                move |s, w, cx| s.compare_document(Some(saved.clone()), false, w, cx),
            ));
            return root
                .child(label(format!("{} › {}", e.app, e.file)))
                .child(controls)
                .child(list.child(btn(
                    "other-open",
                    tr!("nav-main"),
                    true,
                    cx,
                    move |s, w, cx| s.nav_open(Destination::External(entry.clone()), w, cx),
                )))
                .into_any_element();
        }
        let Some(i) = i else {
            if let Some(v) = d.at() {
                let saved = v.clone();
                list = list
                    .child(label(v.file.clone()))
                    .child(label(if v.file == self.file {
                        tr!("nav-choose").into()
                    } else {
                        if self.study_restricted() {
                            tr!("peek-protected").to_owned()
                        } else {
                            v.safe_name().to_owned()
                        }
                    }))
                    .child(btn(
                        "saved-open",
                        tr!("nav-main"),
                        true,
                        cx,
                        move |s, w, cx| s.nav_open(Destination::Saved(saved.clone()), w, cx),
                    ));
            }
            return root
                .child(list.child(label(tr!("nav-side-empty"))))
                .into_any_element();
        };
        let r = &idx.rows[i];
        if idx.hidden.contains(&i) {
            return root
                .child(
                    list.child(label(idx.topic(i)))
                        .child(label(tr!("peek-protected"))),
                )
                .into_any_element();
        }
        let hidden = (r.clue || r.concealed()) && !d.reveal && !d.columns.study_visible(r.clue);
        let following = d.at().is_none();
        list = list.child(label(format!(
            "{} · p.{}",
            if following {
                tr!("nav-here")
            } else {
                tr!("nav-side")
            },
            r.site.page + 1
        )));
        if hidden {
            list = list.child(div().text_sm().font_semibold().child(idx.topic(i)));
            for &j in idx.peers(i) {
                list = list.child(self.location_button(j, &format!("answer-peer-{j}"), cx));
            }
            return root
                .child(list.child(btn(
                    "show-answer",
                    if r.clue {
                        tr!("nav-hint")
                    } else {
                        tr!("nav-answer")
                    },
                    false,
                    cx,
                    move |s, _, cx| {
                        s.side_open(i, cx);
                        s.navigator.dock.reveal = true;
                    },
                )))
                .into_any_element();
        }
        let section = idx.section_name(i);
        if !section.is_empty() && r.kind != Kind::Heading {
            list = list.child(label(section));
        }
        let full = idx;
        let (title, content) = if d.reveal && (r.concealed() || r.clue) {
            full.rows[i].reading_parts()
        } else {
            r.reading_parts()
        };
        if r.kind == Kind::Heading {
            let intro = if d.reveal {
                full.intro(i, true)
            } else {
                idx.intro(i, d.columns.study_visible(r.clue))
            };
            if !title.is_empty() {
                list = list.child(
                    div()
                        .font_semibold()
                        .text_color(rgb(GREEN))
                        .child(title.clone()),
                );
            }
            if !intro.is_empty() {
                list = list.child(div().text_sm().child(intro));
            }
        }
        if !title.is_empty() && r.kind != Kind::Heading {
            list = list.child(div().font_semibold().text_color(rgb(GREEN)).child(title));
        }
        if d.surroundings {
            if let Some(prev) = idx.rows[..i]
                .iter()
                .rev()
                .find(|p| p.role == Role::Body)
                .filter(|p| !p.concealed() && !p.clue)
            {
                list = list.child(
                    div()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child(prev.body.to_string()),
                );
            }
        }
        if !content.is_empty() {
            list = list.child(div().text_size(px(15.)).child(content.to_string()));
        }
        if d.surroundings {
            if let Some(next) = idx.rows[i + 1..]
                .iter()
                .find(|p| p.role == Role::Body)
                .filter(|p| !p.concealed() && !p.clue)
            {
                list = list.child(
                    div()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child(next.body.to_string()),
                );
            }
        }
        let mut tools = h_flex().flex_wrap().flex_none();
        if !following {
            let site = r.site;
            tools = tools.child(btn(
                "side-main",
                tr!("nav-main"),
                true,
                cx,
                move |s, w, cx| {
                    s.navigator.dock.columns.notes[1] = false;
                    s.navigate_to(None, site, w, cx)
                },
            ));
        }
        let fixed = d.view_pin;
        tools = tools.child(btn(
            "side-pin",
            if fixed {
                tr!("nav-release")
            } else {
                tr!("nav-pin-side")
            },
            fixed,
            cx,
            move |s, _, cx| {
                if !fixed {
                    s.side_open(i, cx);
                }
                let dock = &mut s.navigator.dock;
                dock.pinned = if fixed { None } else { dock.route.at.clone() };
                dock.view_pin = !fixed;
                s.capture_workspace(false, cx);
                s.nav_save()
            },
        ));
        if d.details || d.paper_view {
            tools = tools.child(btn(
                "side-page",
                tr!("nav-preview-page"),
                d.paper_view,
                cx,
                move |s, _, cx| {
                    let next = !s.navigator.dock.paper_view;
                    if following {
                        s.side_open(i, cx);
                    }
                    s.navigator.dock.paper_view = next;
                },
            ));
        }
        tools = tools.child(btn(
            "side-context",
            tr!("nav-context"),
            d.surroundings,
            cx,
            move |s, _, cx| {
                let next = !s.navigator.dock.surroundings;
                if following {
                    s.side_open(i, cx);
                }
                s.navigator.dock.surroundings = next;
            },
        ));
        if !following && d.details {
            tools = tools.child(btn(
                "side-track",
                tr!("nav-follow"),
                false,
                cx,
                |s, _, _| {
                    let d = &mut s.navigator.dock;
                    d.paper_view = false;
                    d.surroundings = false;
                    d.route = Default::default();
                    d.view_pin = false;
                    d.other = None;
                    d.page = None;
                    d.reveal = false;
                },
            ));
        }
        tools = tools.child(btn("more-reference", "⋯", d.details, cx, |s, _, _| {
            s.navigator.dock.details ^= true
        }));
        if !d.details && !d.paper_view {
            return root.child(list.child(tools)).into_any_element();
        }
        let target = idx.target(i).unwrap_or(i);
        let count = idx.uses(target).count();
        if count > 0 {
            tools = tools.child(btn(
                "ref-uses",
                format!("{} {count}", tr!("nav-uses")),
                false,
                cx,
                move |s, w, cx| s.select_links(Pane::Uses, target, w, cx),
            ));
        }
        tools = tools.child(btn(
            "ref-related",
            tr!("nav-related"),
            false,
            cx,
            move |s, w, cx| s.select_links(Pane::Related, target, w, cx),
        ));
        if !r.body.is_empty() {
            let quote = format!(
                "{} · p.{}\n> {}",
                fuzukue_v3::leaf(&self.file),
                r.site.page + 1,
                r.body.replace('\n', "\n> ")
            );
            tools = tools.child(btn(
                "quote-side",
                tr!("nav-quote"),
                false,
                cx,
                move |s, w, cx| {
                    if w.has_marked_text(cx) || s.paper.read(cx).composing() || !s.nav_live(cx) {
                        return;
                    }
                    s.compose_request(&quote, w, cx);
                },
            ));
        }
        if !r.concealed() && !r.body.is_empty() && self.app_inputs.contains_key("desk-material") {
            let edition = idx.clone();
            tools = tools.child(btn(
                "side-slide",
                tr!("nav-slide-draft"),
                false,
                cx,
                move |s, w, cx| {
                    if w.has_marked_text(cx)
                        || s.paper.read(cx).composing()
                        || !s.nav_live(cx)
                        || !Arc::ptr_eq(&s.navigator.index, &edition)
                    {
                        return;
                    }
                    let Some(field) = s.app_inputs.get("desk-material") else {
                        return;
                    };
                    if !text(field, cx).is_empty() {
                        s.status = tr!("nav-material-busy").into();
                        return;
                    }
                    let fragment = s
                        .paper
                        .read(cx)
                        .selected_text(cx)
                        .and_then(|range| text(&s.source, cx).get(range).map(str::to_owned))
                        .filter(|v| !v.trim().is_empty())
                        .unwrap_or_else(|| edition.rows[i].body.to_string());
                    replace(field, &fragment, w, cx);
                    s.status = tr!("nav-slide-ready").into();
                },
            ));
        }
        if nav.writing && !r.key().is_empty() && r.role == Role::Body {
            let selection = self.source.read(cx).selected_range();
            let index = idx.clone();
            tools = tools.child(btn(
                "ref-insert",
                tr!("nav-add"),
                true,
                cx,
                move |s, w, cx| {
                    if !Arc::ptr_eq(&s.navigator.index, &index)
                        || s.source.read(cx).selected_range() != selection
                    {
                        s.status = tr!("nav-stale").into();
                        return;
                    }
                    s.insert_nav(i, Format::Number, "", None, w, cx)
                },
            ));
        }
        list = list.child(tools);
        let mut links = Vec::new();
        if idx.rows[target].kind == Kind::Exercise {
            // A linked hint or solution is an explicit use of this exact
            // exercise. Do not infer pairs from similar titles or proximity.
            for j in idx.uses(target) {
                let use_row = &idx.rows[j];
                if use_row.concealed()
                    || use_row.section.contains(source_labels::HINT)
                    || use_row.section.contains("Hint")
                {
                    if let Some(&k) = use_row.owner.and_then(|id| idx.by_id.get(&id)) {
                        if !links.contains(&k) {
                            links.push(k);
                        }
                    }
                }
                if links.len() == LIMIT {
                    break;
                }
            }
        }
        if target != i {
            links.push(target);
        }
        if let Some(group) = idx.references.get(&r.owner.unwrap_or(r.id)) {
            for &j in group {
                if let Some(to) = idx.target(j) {
                    if !links.contains(&to) {
                        links.push(to)
                    }
                }
                if links.len() == LIMIT {
                    break;
                }
            }
        }
        if r.kind == Kind::Heading {
            let k = idx.headings.partition_point(|&n| n <= i);
            if let Some(&j) = k.checked_sub(2).and_then(|j| idx.headings.get(j)) {
                links.push(j)
            }
            if let Some(&j) = idx.headings.get(k) {
                links.push(j)
            }
        }
        if !links.is_empty() || count > 0 {
            list =
                list.child(line())
                    .child(
                        h_flex()
                            .flex_wrap()
                            .child(label(tr!("nav-deps")))
                            .child(btn("graph", tr!("nav-graph"), d.graph, cx, |s, _, _| {
                                s.navigator.dock.graph ^= true
                            })),
                    );
        }
        if d.graph {
            let mut graph = v_flex().flex_none().gap_1().p_1().bg(rgb(SOFT));
            for j in idx.uses(target).take(6) {
                let site = idx.rows[j].site;
                let edition = idx.clone();
                graph = graph.child(
                    div()
                        .id(("incoming", j))
                        .text_sm()
                        .cursor_pointer()
                        .child(format!("{}  ↘", short(&idx.topic(j), 48)))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if Arc::ptr_eq(&edition, &s.navigator.index) {
                                s.navigate_to(None, site, w, cx)
                            }
                        })),
                );
            }
            list = list.child(
                graph.child(
                    div()
                        .font_semibold()
                        .child(format!("● {}", short(&idx.topic(i), 44))),
                ),
            );
        }
        let mut unique = HashSet::new();
        for j in links.into_iter().filter(|&j| j != i && unique.insert(j)) {
            let linked = &idx.rows[j];
            let title = idx.topic(j);
            let hover = idx.clone();
            let edition = idx.clone();
            let side = idx.clone();
            list = list.child(
                h_flex()
                    .flex_none()
                    .child(
                        div()
                            .id(("side-link", j))
                            .on_hover(cx.listener(move |s, over: &bool, w, cx| {
                                if Arc::ptr_eq(&hover, &s.navigator.index) {
                                    s.peek_hover(j, None, *over, w, cx)
                                }
                            }))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .flex_none()
                            .text_sm()
                            .text_color(rgb(GREEN))
                            .hover(|e| e.bg(rgb(SOFT)))
                            .child(format!(
                                "{}{}  ·  p.{}",
                                if d.graph { "  ↳ " } else { "" },
                                short(&title, 55),
                                linked.site.page + 1
                            ))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if Arc::ptr_eq(&edition, &s.navigator.index) {
                                    s.navigate_to(None, edition.rows[j].site, w, cx)
                                }
                            })),
                    )
                    .child(btn(
                        &format!("related-side-{j}"),
                        "◫",
                        false,
                        cx,
                        move |s, w, cx| {
                            if Arc::ptr_eq(&side, &s.navigator.index) {
                                s.open_alongside(side.rows[j].site, w, cx)
                            }
                        },
                    )),
            );
        }
        if !following && d.paper_view {
            list = list
                .child(line())
                .child(self.page_view(width, Some(r.site), cx));
        }
        root.child(list).into_any_element()
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore = "requires native canvas and fonts"]
fn separate_reader_follows_links_and_returns_to_its_own_edition() -> Result<()> {
    let endpoint = Endpoint::new("127.0.0.1:9".parse()?, None)?;
    let source=format!("use std::mark::format::*\nuse std::mark::article::*\nuse std::mark::jlreq::*\nwrite_japanese(running=\"資料\", manuscript::get())\n\n...\n\n\\contents(depth=2)()\n\n#:start 最初の節\n\n{}\n\n#:last 最後の節\n\n終わり。\n","一行ずつ読む。\n\n".repeat(110));
    let request = engine::Draw {
        width_px: Some(1440),
        tone: paper::Tone::Original,
        file: "main.yu".into(),
        source,
        page: 0,
        inputs: Default::default(),
        remote: false,
        revision: String::new(),
    };
    let mut renderer = Renderer::new(endpoint.connection());
    let page = renderer.draw(&request)?;
    let count = page.count;
    assert!(count > 1);
    let index = renderer.index.clone();
    let target = index
        .rows
        .iter()
        .find(|r| r.role == Role::Body && r.key() == "last")
        .unwrap()
        .site;
    assert!(target.page > 0);
    assert!(index
        .page_links(0)
        .any(|(_, i)| index.rows[i].site == target));
    let mut app = gpui_kit::TestAppContext::single();
    app.update(gpui_kit::init);
    let first = Place {
        page: 0,
        target: None,
    };
    let last = Place {
        page: target.page,
        target: Some(target),
    };
    let (reader, cx) = app.add_window_view(|_, _| Detached {
        embedded: false,
        route: Trail {
            here: first,
            past: Default::default(),
            future: vec![],
        },
        sheet: (page.width_pt, page.height_pt),
        image: page.reference_frame().1,
        count,
        index,
        request: Some(request),
        renderer: Some(Renderer::new(endpoint.connection())),
        edition: None,
        failed: false,
    });
    for (action, expected) in [
        (TurnPage::Go(last), last),
        (TurnPage::Back, first),
        (TurnPage::Forward, last),
    ] {
        cx.update(|_, app| reader.update(app, |s, cx| s.navigate(action, cx)));
        let start = std::time::Instant::now();
        loop {
            cx.run_until_parked();
            if cx.update(|_, app| reader.read(app).renderer.is_some()) {
                break;
            }
            assert!(start.elapsed().as_secs() < 15);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        cx.update(|w, app| {
            w.draw(app).clear(app);
            let state = reader.read(app);
            assert!(!state.failed);
            assert_eq!(state.route.here, expected);
            assert!(state.edition.is_some());
        });
    }
    assert_eq!(
        renderer.index.revision,
        cx.update(|_, app| reader.read(app).index.revision.clone())
    );
    Ok(())
}
