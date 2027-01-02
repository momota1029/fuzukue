//! Only the operator window has a next frame, timings or thumbnails.
use super::*;
use gpui_kit::rgb as color;

const SURFACE: u32 = 0x14242b;
const PANEL: u32 = 0x20343c;
const LIGHT: u32 = 0xedf5f4;
const DIM: u32 = 0xb2c6c9;
const ACCENT: u32 = 0x87e4cd;

fn caption(text: impl Into<String>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(color(DIM))
        .child(text.into())
}

fn button(
    text: impl Into<String>,
    action: Action,
    primary: bool,
    cx: &Context<Screen>,
) -> AnyElement {
    h_flex()
        .id(format!("present-{action:?}"))
        .flex_none()
        .whitespace_nowrap()
        .cursor_pointer()
        .rounded_md()
        .h(px(34.))
        .px_3()
        .text_size(px(13.))
        .font_semibold()
        .when(primary, |b| {
            b.bg(color(ACCENT))
                .text_color(color(SURFACE))
                .hover(|b| b.bg(color(0xb7f3e6)))
        })
        .when(!primary, |b| {
            b.bg(color(0x304750))
                .text_color(color(LIGHT))
                .hover(|b| b.bg(color(0x405e68)))
        })
        .child(text.into())
        .on_click(cx.listener(move |s, _, w, cx| s.perform(action, w, cx)))
        .into_any_element()
}

fn position(deck: &Deck, page: usize) -> String {
    let i = deck.index(page);
    let steps = &deck.slides[i];
    let mut title = format!("{}  /  {}", i + 1, deck.slides.len());
    if steps.len() > 1 {
        title += &format!(
            "     {} {} / {}",
            tr!("v3-show-step"),
            page - steps.start + 1,
            steps.len()
        );
    }
    title
}

fn tile(session: &Session, key: Image) -> Div {
    let tile = v_flex()
        .relative()
        .size_full()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded_md()
        .bg(color(0x0a1419));
    if session.frames.contains_key(&key) {
        tile.child(session.picture(key))
    } else if session.failed.contains(&key) {
        tile.child(tr!("v3-show-missing"))
    } else {
        tile.child(caption("…"))
    }
}

impl Screen {
    pub(super) fn controls(&self, session: &Session, w: &Window, cx: &Context<Self>) -> Div {
        let root = v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .bg(color(SURFACE))
            .text_color(color(LIGHT))
            .text_size(px(14.));
        let Some(deck) = &session.deck else {
            return root
                .items_center()
                .justify_center()
                .child(if session.error {
                    tr!("v3-show-error")
                } else {
                    tr!("v3-show-wait")
                })
                .child(button(tr!("v3-show-close"), Action::Escape, false, cx));
        };
        let grid = deck.grid.is_some();
        let header = h_flex()
            .flex_none()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(session.name.clone()),
            )
            .child(caption(tr!("v3-show-copy")).flex_none())
            .when(!session.index.rows.is_empty(), |h| {
                h.child(button(
                    tr!("nav-find"),
                    Action::Search,
                    self.query.is_some(),
                    cx,
                ))
            })
            .when(!session.returns.is_empty(), |d| {
                d.child(button(tr!("v3-back"), Action::Return, false, cx))
            })
            .child(div().flex_1())
            .child(button(
                if grid {
                    tr!("v3-show-back")
                } else {
                    tr!("v3-show-grid")
                },
                Action::Grid,
                grid,
                cx,
            ))
            .when(session.audience.is_some(), |b| {
                b.child(button(
                    if session.blank {
                        tr!("v3-show-unblank")
                    } else {
                        tr!("v3-show-blank")
                    },
                    Action::Black,
                    session.blank,
                    cx,
                ))
            })
            .child(button(
                if session.audience.is_some() {
                    tr!("v3-show-stop")
                } else {
                    tr!("v3-show-project")
                },
                Action::Project,
                session.audience.is_none(),
                cx,
            ));
        let now = Instant::now();
        let layout =
            if grid {
                overview(session, deck, now, cx)
            } else {
                let side = (f32::from(w.viewport_size().width) * 0.27).clamp(238., 360.);
                h_flex()
                    .items_stretch()
                    .gap_4()
                    .min_h_0()
                    .flex_1()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_3()
                            .child(
                                h_flex()
                                    .flex_none()
                                    .gap_3()
                                    .child(div().font_semibold().child(position(deck, deck.page)))
                                    .when(session.blank, |row| {
                                        row.child(
                                            div()
                                                .text_color(color(0xffcb89))
                                                .child(tr!("v3-show-black")),
                                        )
                                    })
                                    .when(deck.target != deck.page, |b| {
                                        b.child(caption(format!(
                                            "→  {}",
                                            position(deck, deck.target)
                                        )))
                                    }),
                            )
                            .child(div().flex_1().min_h_0().child(self.linked(
                                tile(session, Image::Full(deck.page)),
                                session,
                                cx,
                            )))
                            .child(
                                div()
                                    .flex_none()
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(color(PANEL))
                                    .child(
                                        div().h_full().rounded_full().bg(color(ACCENT)).w(
                                            relative((deck.page + 1) as f32 / deck.count() as f32),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .w(px(side))
                            .gap_3()
                            .child(
                                h_flex()
                                    .flex_none()
                                    .justify_between()
                                    .child(caption(tr!("v3-show-upcoming")))
                                    .when(deck.page + 1 < deck.count(), |b| {
                                        b.child(caption(position(deck, deck.page + 1)))
                                    }),
                            )
                            .child(div().min_h_0().flex_1().child(
                                if deck.page + 1 < deck.count() {
                                    tile(session, Image::Full(deck.page + 1))
                                } else {
                                    v_flex()
                                        .size_full()
                                        .items_center()
                                        .justify_center()
                                        .rounded_md()
                                        .bg(color(PANEL))
                                        .child(caption(tr!("v3-show-end")))
                                },
                            ))
                            .when_some(session.private.get(&deck.page), |col, notes| {
                                col.child(
                                    v_flex()
                                        .id("private-slide-notes")
                                        .max_h(px(144.))
                                        .overflow_y_scroll()
                                        .child(caption(tr!("nav-slide-notes")))
                                        .children(notes.iter().map(|n| {
                                            div().flex_none().whitespace_normal().child(n.clone())
                                        })),
                                )
                            })
                            .child(timing(deck, now, cx)),
                    )
            };
        let footer = if grid {
            let range = deck.batch();
            h_flex()
                .gap_2()
                .child(caption(tr!("v3-show-choose")))
                .child(div().flex_1())
                .child(button("‹", Action::Browse(false), false, cx))
                .child(format!(
                    "{} – {}  /  {}",
                    range.start + 1,
                    range.end,
                    deck.slides.len()
                ))
                .child(button("›", Action::Browse(true), false, cx))
        } else {
            h_flex()
                .gap_2()
                .child(button(
                    tr!("v3-show-first"),
                    Action::Move(Move::First),
                    false,
                    cx,
                ))
                .child(button(
                    format!("‹   {}", tr!("v3-show-prev")),
                    Action::Move(Move::Backward),
                    false,
                    cx,
                ))
                .child(button(
                    format!("{}   ›", tr!("v3-show-next")),
                    Action::Move(Move::Forward),
                    deck.page + 1 < deck.count(),
                    cx,
                ))
                .child(div().flex_1())
                .child(caption(tr!("v3-show-keys")))
        };
        root.child(header)
            .when_some(self.query.as_ref(), |root, query| {
                let q = crate::waypoints::fold(&query.read(cx).value());
                let mut row = h_flex()
                    .id("slide-search")
                    .gap_2()
                    .flex_none()
                    .overflow_x_scroll()
                    .child(div().flex_none().w(px(230.)).child(
                        gpui_kit::component::input::Input::new(query).aria_label(tr!("nav-query")),
                    ));
                let mut seen = HashSet::new();
                for r in session
                    .index
                    .rows
                    .iter()
                    .filter(|r| {
                        r.role == crate::waypoints::Role::Body
                            && !r.concealed()
                            && q.split_whitespace().all(|word| r.search.contains(word))
                            && seen.insert(r.site.page)
                    })
                    .take(10)
                {
                    let name = crate::waypoints::short(&r.caption(), 22);
                    row = row.child(button(
                        format!("{} · {name}", r.site.page + 1),
                        Action::Follow(r.site.page),
                        false,
                        cx,
                    ));
                }
                root.child(row)
            })
            .when(session.error, |r| r.child(tr!("v3-show-error")))
            .when(!session.failed.is_empty(), |r| {
                r.child(
                    h_flex()
                        .gap_3()
                        .flex_none()
                        .child(tr!("v3-show-missing"))
                        .child(button(tr!("v3-show-retry"), Action::Retry, false, cx)),
                )
            })
            .child(layout)
            .child(footer.flex_none())
            .child(
                h_flex()
                    .gap_2()
                    .flex_none()
                    .justify_between()
                    .child(caption(tr!("v3-show-hint")))
                    .when(deck.jump.is_empty(), |r| {
                        r.child(caption(tr!("v3-show-number")))
                    })
                    .when(!deck.jump.is_empty(), |r| {
                        r.child(
                            div()
                                .font_semibold()
                                .text_color(color(if deck.jump_index().is_some() {
                                    ACCENT
                                } else {
                                    0xffcb89
                                }))
                                .child(format!(
                                    "{}   {} / {}     Enter   ·   Esc",
                                    tr!("v3-show-jump"),
                                    deck.jump,
                                    deck.slides.len()
                                )),
                        )
                    }),
            )
    }
}

fn timing(deck: &Deck, now: Instant, cx: &Context<Screen>) -> Div {
    let i = deck.index(deck.page);
    let elapsed = deck.clock.elapsed(now);
    let name = if deck.clock.running() {
        tr!("v3-show-pause")
    } else if elapsed.is_zero() {
        tr!("v3-show-start")
    } else {
        tr!("v3-show-resume")
    };
    v_flex()
        .flex_none()
        .gap_3()
        .rounded_lg()
        .bg(color(PANEL))
        .p_3()
        .child(
            h_flex()
                .justify_between()
                .child(
                    v_flex().child(caption(tr!("v3-show-total"))).child(
                        div()
                            .text_size(px(27.))
                            .font_semibold()
                            .text_color(color(ACCENT))
                            .child(stamp_time(elapsed)),
                    ),
                )
                .child(
                    v_flex().child(caption(tr!("v3-show-current"))).child(
                        div()
                            .text_size(px(27.))
                            .font_semibold()
                            .child(stamp_time(deck.clock.time(i, i, now))),
                    ),
                ),
        )
        .child(
            h_flex()
                .gap_2()
                .child(button(name, Action::Time, false, cx))
                .child(button(tr!("v3-show-reset"), Action::Reset, false, cx)),
        )
}

fn overview(session: &Session, deck: &Deck, now: Instant, cx: &Context<Screen>) -> Div {
    let current = deck.index(deck.page);
    let mut grid = v_flex().min_h_0().flex_1().gap_3();
    for row in 0..2 {
        let mut items = h_flex().items_stretch().min_h_0().flex_1().gap_3();
        for col in 0..3 {
            let Some(i) = deck.batch().nth(row * 3 + col) else {
                items = items.child(div().flex_1());
                continue;
            };
            let slide = &deck.slides[i];
            items = items.child(
                v_flex()
                    .id(("slide-thumb", i))
                    .cursor_pointer()
                    .flex_1()
                    .min_w_0()
                    .p_2()
                    .gap_2()
                    .rounded_lg()
                    .bg(color(PANEL))
                    .border_2()
                    .border_color(color(if i == current { ACCENT } else { PANEL }))
                    .hover(|d| d.border_color(color(0x669f9c)))
                    .child(
                        div()
                            .min_h_0()
                            .flex_1()
                            .child(tile(session, Image::Thumb(slide.end - 1))),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_none()
                            .child(format!("{:02}", i + 1))
                            .when(slide.len() > 1, |b| {
                                b.child(caption(format!("{} {}", tr!("v3-show-step"), slide.len())))
                            })
                            .child(div().flex_1())
                            .child(caption(stamp_time(deck.clock.time(i, current, now)))),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.perform(Action::Move(Move::Select(i)), w, cx)
                    })),
            );
        }
        grid = grid.child(items);
    }
    grid
}
