//! A local front desk can be pinned beside the conversations on its host.
//! It is not a thread: no chat creation, archive operation, or room key.
use super::*;

pub(super) struct OfficeLink {
    pub target: Entity<Desk>,
    pub name: String,
    pinned: bool,
    selected: bool,
    pending: bool,
}

#[derive(Clone, Copy)]
pub(super) enum OfficeAction {
    Intake,
    Resume,
    Unpin,
}

impl Desk {
    pub(super) fn office_links(&self, cx: &gpui_kit::App) -> Vec<OfficeLink> {
        let Some(host) = self.workspace.upgrade() else {
            return vec![];
        };
        host.read(cx)
            .desks
            .iter()
            .enumerate()
            .filter_map(|(i, entity)| {
                let current = i == self.servers.current;
                let desk = if current { self } else { entity.read(cx) };
                desk.office.enabled.then(|| OfficeLink {
                    target: entity.clone(),
                    name: self.servers.name(i).to_owned(),
                    pinned: desk.tabs.office_pinned,
                    selected: current && desk.office.in_rail(),
                    pending: desk.office.unsent(cx),
                })
            })
            .collect()
    }

    pub(super) fn office_at(
        &self,
        target: Entity<Desk>,
        action: OfficeAction,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.foreground
            || self.exporting
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
        {
            return;
        }
        // Defer until the popup has dismissed and released keyboard focus.
        // Resolve by entity, as a disconnect can shift the server indices.
        self.with_workspace(w, cx, move |host, w, cx| {
            let Some(server) = host.desks.iter().position(|desk| *desk == target) else {
                return;
            };
            if !target.read(cx).office.enabled || w.has_marked_text(cx) {
                return;
            }
            if matches!(action, OfficeAction::Unpin) {
                target.update(cx, |s, cx| {
                    s.tabs.pin_office(false);
                    if s.office.in_rail() {
                        s.office.close();
                        w.blur(cx);
                    }
                    cx.notify();
                });
            } else {
                host.activate(server, w, cx);
                target.update(cx, |s, cx| {
                    s.open_rail_office(matches!(action, OfficeAction::Intake), w, cx)
                });
            }
            cx.notify();
        });
    }

    pub(super) fn pinned_offices(&self, cx: &Cx) -> Option<impl IntoElement> {
        let links = self.office_links(cx);
        let mut rows = v_flex()
            .id("office-pins")
            .max_h(px(132.))
            .overflow_y_scroll()
            .px(px(10.))
            .gap_1()
            .pb_1();
        let mut visible = false;
        for (i, link) in links.into_iter().enumerate().filter(|(_, o)| o.pinned) {
            visible = true;
            let target = link.target.clone();
            let mut title = v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(tr!("v3-office")));
            if self.servers.items.len() > 1 {
                title = title.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(link.name),
                );
            }
            rows = rows.child(
                h_flex()
                    .h(px(40.))
                    .flex_none()
                    .w_full()
                    .rounded_md()
                    .text_color(rgb(if link.selected { GREEN } else { INK }))
                    .when(link.selected, |d| d.bg(rgb(0xddeee7)).font_semibold())
                    .when(!link.selected, |d| d.hover(|s| s.bg(rgb(0xe9efec))))
                    .child(
                        h_flex()
                            .id(format!("office-row-{i}"))
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .pl_3()
                            .cursor_pointer()
                            .child(icon!("inbox"))
                            .child(title)
                            .when(link.pending, |d| d.child(label(tr!("v3-draft"))))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.office_at(target.clone(), OfficeAction::Resume, w, cx)
                            })),
                    )
                    .child(symbol(
                        &format!("unpin-office-{i}"),
                        tr!("v3-office-unpin"),
                        icon!("x"),
                        false,
                        cx,
                        move |s, w, cx| {
                            s.office_at(link.target.clone(), OfficeAction::Unpin, w, cx)
                        },
                    )),
            );
        }
        visible.then_some(rows)
    }
}
