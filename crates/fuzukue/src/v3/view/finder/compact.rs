//! Shared document controls. Keep the toolbar outside the two editable panes
//! so it stays put when the source, preview or either side column is hidden.
use super::*;
use crate::view::insert::Item;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};

// A menu can outlive the tab that opened it.
#[derive(Clone)]
struct Target {
    desk: gpui_kit::WeakEntity<Desk>,
    input: Input,
    app: usize,
}
impl Target {
    fn item(
        &self,
        label: &'static str,
        run: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
    ) -> PopupMenuItem {
        let target = self.clone();
        PopupMenuItem::new(label).on_click(move |_, w, cx| {
            let _ = target.desk.update(cx, |s, cx| {
                if s.source != target.input
                    || s.active != target.app
                    || !s.foreground
                    || s.special()
                    || s.dialogue()
                    || w.has_marked_text(cx)
                    || s.paper.read(cx).composing()
                {
                    return;
                }
                run(s, w, cx);
                cx.notify();
            });
        })
    }
}

impl Desk {
    fn paper_mode(&mut self, writing: bool, w: &mut Window, cx: &mut Cx) {
        if !self.panes.paper() {
            self.set_panes(self.panes.toggle_paper(), w, cx);
        }
        self.navigator.writing = writing;
        self.paper.update(cx, |p, cx| p.focus_source(cx));
        w.blur(cx);
        self.nav_configure(cx);
    }

    pub(in crate::view) fn slide_controls(&self, cx: &Cx) -> AnyElement {
        h_flex()
            .id("slide-controls")
            .w_full()
            .flex_none()
            .overflow_x_scroll()
            .px_2()
            .h(px(36.))
            .child(self.slide_tabs(cx))
            .into_any_element()
    }

    fn manuscript_menu(&self, cx: &Cx) -> AnyElement {
        let target = Target {
            desk: cx.weak_entity(),
            input: self.source.clone(),
            app: self.active,
        };
        let current = self.panes;
        let write = self.navigator.writing;
        let paper = self.panes.paper();
        let slides = self.paper.read(cx).slides();
        let linked = self.tex.paired;
        let studio = self.tab_app() == "studio";
        let local = !self.remote;
        let insert = self.can_insert(cx) && (self.pages > 0 || self.panes.code());
        let available = self.columns_active();
        let right = self.display_columns().visible[1];
        let chosen = paper && self.paper.read(cx).selected_text(cx).is_some();
        let selected = self.panes.code() && !self.source.read(cx).selected_range().is_empty();
        let back = self.paper.read(cx).can_return(cx) || !self.navigator.parents.is_empty();
        let forward = self.paper.read(cx).can_forward(cx) || !self.navigator.next_tabs.is_empty();
        let live = self.nav_live(cx);
        Button::new("manuscript-more")
            .ghost()
            .size(px(32.))
            .icon(icon!("ellipsis").text_color(rgb(INK)))
            .tooltip(tr!("compact-more"))
            .accessibility_label(tr!("compact-more"))
            .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |mut menu, w, cx| {
                let t = &target;
                menu = menu
                    .min_w(px(196.))
                    .item(
                        t.item(tr!("nav-read"), |s, w, cx| s.paper_mode(false, w, cx))
                            .checked(paper && !write),
                    )
                    .item(
                        t.item(tr!("nav-write"), |s, w, cx| s.paper_mode(true, w, cx))
                            .checked(paper && write),
                    );
                if slides && !write {
                    menu = menu.item(t.item(tr!("v3-show-open"), Self::open_presentation));
                }
                if chosen {
                    menu = menu
                        .separator()
                        .item(t.item(tr!("v3-add-comment"), Self::start_note))
                        .item(t.item(tr!("nav-ask-selection"), Self::attach_selection));
                }
                let go = t.clone();
                menu = menu
                    .submenu(tr!("compact-go"), w, cx, move |mut m, _, _| {
                        m = m
                            .item(
                                go.item(tr!("v3-back"), |s, w, cx| s.history_move(false, w, cx))
                                    .disabled(!back || !live),
                            )
                            .item(
                                go.item(tr!("compact-forward"), |s, w, cx| {
                                    s.history_move(true, w, cx)
                                })
                                .disabled(!forward || !live),
                            );
                        if available {
                            if back {
                                m = m.item(
                                    go.item(tr!("compact-history"), |s, _, _| s.local_history()),
                                );
                            }
                            m = m.item(go.item(tr!("compact-within"), |s, _, _| s.local_outline()));
                        }
                        for pane in [
                            Pane::Contents,
                            Pane::Find,
                            Pane::Trail,
                            Pane::Marks,
                            Pane::Related,
                        ] {
                            m = m.item(
                                go.item(pane.title(), move |s, w, cx| s.show_nav(pane, w, cx))
                                    .disabled(!available),
                            );
                        }
                        m
                    })
                    .separator();
                let math = t.clone();
                menu = menu.submenu(tr!("compact-math"), w, cx, move |m, _, _| {
                    m.item(math.item(tr!("nav-math-review"), |s, w, cx| s.review_math(w, cx)))
                        .item(
                            math.item(tr!("nav-make-math"), |s, w, cx| {
                                s.enclose_math(false, w, cx)
                            })
                            .disabled(!selected),
                        )
                        .item(
                            math.item(tr!("nav-numbers"), |s, w, cx| s.enclose_math(true, w, cx))
                                .disabled(!selected),
                        )
                        .item(
                            math.item(tr!("compact-italic"), Self::italic_selection)
                                .disabled(!selected),
                        )
                });
                if write && !slides && paper {
                    let fmt = t.clone();
                    menu = menu.submenu(tr!("compact-style"), w, cx, move |mut m, _, _| {
                        for (redo, name) in [(false, tr!("v3-undo")), (true, tr!("compact-redo"))] {
                            m = m.item(fmt.item(name, move |s, w, cx| s.replay_edit(redo, w, cx)));
                        }
                        m = m.separator();
                        for (i, name) in [
                            tr!("deck-bold"),
                            tr!("deck-underline"),
                            tr!("deck-strike"),
                            tr!("deck-math"),
                            tr!("deck-body"),
                            tr!("deck-heading"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            m = m.item(fmt.item(name, move |s, w, cx| {
                                s.paper.update(cx, |p, cx| p.format_button(i, w, cx))
                            }));
                        }
                        if local {
                            m = m
                                .separator()
                                .item(fmt.item(tr!("deck-make-slide"), Self::attach_slide))
                                .item(fmt.item(tr!("deck-show-shared"), Self::show_linked_slides));
                        }
                        m
                    });
                }
                if insert {
                    let add = t.clone();
                    menu = menu
                        .submenu(tr!("compact-insert"), w, cx, move |mut m, _, _| {
                            if write && available && !slides {
                                m = m.item(add.item(tr!("nav-add"), |s, w, cx| {
                                    s.show_nav(Pane::Insert, w, cx)
                                }));
                            }
                            for (kind, title) in [
                                (Item::Slide, tr!("v3-add-slide")),
                                (Item::Text, tr!("v3-text-box")),
                                (Item::Table, tr!("compact-table")),
                                (Item::Image, tr!("v3-insert-image")),
                                (Item::Rect, tr!("v3-rect")),
                                (Item::Circle, tr!("v3-circle")),
                                (Item::Line, tr!("v3-line")),
                                (Item::Ask, tr!("v3-ask-draw")),
                            ] {
                                if !slides && kind == Item::Slide {
                                    continue;
                                }
                                m = m.item(add.item(title, move |s, w, cx| s.insert(kind, w, cx)));
                            }
                            m
                        })
                        .item(t.item(tr!("v3-draw"), |s, w, cx| s.insert(Item::Drawing, w, cx)));
                    if !slides {
                        menu = menu.item(t.item(tr!("v3-compose-settings"), |s, _, cx| {
                            if s.can_insert(cx) {
                                s.composition_open ^= true;
                                s.insert_open = false;
                            }
                        }));
                    }
                }
                if studio && !linked && !slides {
                    menu = menu.item(t.item(tr!("v3-article-open"), Self::write_body));
                }
                let layout = t.clone();
                menu = menu
                    .separator()
                    .submenu(tr!("nav-desk"), w, cx, move |mut m, _, _| {
                        for (panes, name) in [
                            (Panes::Paper, tr!("compact-paper")),
                            (Panes::Both, tr!("compact-both")),
                            (Panes::Code, tr!("compact-code")),
                        ] {
                            m = m.item(
                                layout
                                    .item(name, move |s, w, cx| s.set_panes(panes, w, cx))
                                    .checked(current == panes),
                            );
                        }
                        if available {
                            m = m.separator().item(
                                layout.item(tr!("compact-layout"), |s, _, _| s.layout_options()),
                            );
                        }
                        m
                    });
                if available {
                    menu = menu.item(
                        t.item(tr!("compact-reference"), |s, w, cx| {
                            s.toggle_column(1, w, cx)
                        })
                        .checked(right),
                    );
                }
                if linked {
                    menu = menu.item(t.item(tr!("v3-tex-sync"), Self::start_tex_sync));
                }
                let out = t.clone();
                menu.separator()
                    .item(t.item(tr!("v3-save-as"), |s, w, cx| {
                        s.choose_manuscript(true, w, cx)
                    }))
                    .submenu(tr!("compact-export"), w, cx, move |mut m, _, _| {
                        for (name, kind) in
                            [("PDF", "pdf"), ("TeX", "tex"), (tr!("v3-tex-zip"), "zip")]
                        {
                            m = m.item(out.item(name, move |s, w, cx| s.export(kind, w, cx)));
                        }
                        m
                    })
            })
            .into_any_element()
    }
    pub(in crate::view) fn compact_bar(&self, saving: &str, cx: &Cx) -> AnyElement {
        let dock = self.columns_active();
        let paper = self.panes.paper();
        let chosen = paper
            && self.paper.read(cx).on_paper()
            && self.paper.read(cx).selected_text(cx).is_some();
        let selected = self.display_columns().visible[0];
        let mut bar = h_flex()
            .id("compact-manuscript")
            .w_full()
            .min_w_0()
            .flex_none()
            .h(px(38.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .bg(rgb(PAPER));
        if dock && !self.editing_slides(cx) {
            bar = bar
                .child(symbol(
                    "dock-left",
                    tr!("compact-navigation"),
                    icon!("menu"),
                    selected,
                    cx,
                    |s, w, cx| s.toggle_column(0, w, cx),
                ))
                .child(self.dock_location(cx));
        } else {
            if !self.editing_slides(cx) {
                bar = bar.child(symbol(
                    "nav-fallback",
                    tr!("v3-paper-contents"),
                    icon!("menu"),
                    false,
                    cx,
                    |s, w, cx| s.choose_heading(w, cx),
                ));
            }
            bar = bar.child(div().flex_1().min_w_0());
        }
        if chosen {
            bar = bar
                .child(symbol(
                    "annotate",
                    tr!("v3-add-comment"),
                    icon!("message-square"),
                    true,
                    cx,
                    Self::start_note,
                ))
                .child(symbol(
                    "selection-ask",
                    tr!("nav-ask-selection"),
                    icon!("sidebar-chat-plus"),
                    false,
                    cx,
                    Self::attach_selection,
                ));
        }
        let draft = saving == tr!("v3-draft") || saving == tr!("v3-saving-draft");
        if draft {
            bar = bar.child(label(saving.to_owned()).whitespace_nowrap());
        }
        if paper && self.pages > 0 && !self.editing_slides(cx) {
            bar = bar
                .child(self.page_step(false, cx))
                .child(self.page_number(cx))
                .child(self.page_step(true, cx))
                .child(div().flex_none().w(px(1.)).h(px(15.)).mx_1().bg(rgb(LINE)));
        }
        let sync = self.editor_options.click_sync;
        bar = bar
            .child(btn(
                "linked-source",
                ".yu",
                self.panes.code(),
                cx,
                |s, w, cx| s.set_panes(s.panes.toggle_code(), w, cx),
            ))
            .child(symbol(
                "click-sync",
                tr!("nav-click-sync"),
                icon!("arrow-left-right"),
                sync,
                cx,
                |s, _, _| {
                    s.change_editor_options(|o| o.click_sync = !o.click_sync);
                    s.source_jump = None;
                    s.source_press = None;
                },
            ))
            .child(self.manuscript_menu(cx));
        let tex = self.tex.paired && self.tex.attention();
        if (draft || saving.is_empty()) && !tex {
            return bar.into_any_element();
        }
        let context = h_flex()
            .id("manuscript-context")
            .w_full()
            .flex_none()
            .overflow_x_scroll()
            .px_2()
            .gap_1()
            .py_1()
            .when(!saving.is_empty(), |d| d.child(label(saving.to_owned())))
            .when(tex, |d| d.child(self.tex.button(cx)));
        v_flex()
            .w_full()
            .flex_none()
            .child(bar)
            .child(context)
            .into_any_element()
    }
}
