use super::*;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    WindowExt as _,
};

impl Desk {
    pub(super) fn templates(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.can_close(cx) || w.has_marked_text(cx) {
            return;
        }
        let owner = cx.weak_entity();
        let research = self.tabs.thread_settings;
        w.open_dialog(cx, move |dialog, w, _| {
            let mut body = v_flex().gap_2();
            for (i, (intent, app, name, slides)) in [
                (tr!("v3-template-essay"), "studio", tr!("v3-writing"), false),
                (tr!("v3-template-deck"), "studio", tr!("v3-writing"), true),
                (tr!("v3-template-read"), "reading", tr!("v3-reading"), false),
                (tr!("v3-template-book"), "book", tr!("v3-book"), false),
                (
                    tr!("v3-template-study"),
                    "research",
                    tr!("v3-research"),
                    false,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let open = owner.clone();
                let sample = owner.clone();
                body = body.child(
                    h_flex()
                        .py_2()
                        .gap_2()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_semibold().child(intent))
                                .child(label(name)),
                        )
                        .child(
                            Button::new(format!("open-template-{i}"))
                                .ghost()
                                .label(tr!("v3-open-manuscript"))
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ =
                                        open.update(cx, |s, cx| s.from_template(app.into(), w, cx));
                                }),
                        )
                        .child(
                            Button::new(format!("use-template-{i}"))
                                .label(tr!("v3-template-sample"))
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = sample
                                        .update(cx, |s, cx| s.sample(app.into(), slides, w, cx));
                                }),
                        ),
                );
            }
            if research {
                let launch = owner.clone();
                body = body.child(line()).child(
                    Button::new("research-chat")
                        .primary()
                        .label(tr!("v3-template-chat"))
                        .on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = launch.update(cx, |s, cx| {
                                s.create_at(
                                    s.servers.current,
                                    sync::Operation::CreateResearch,
                                    w,
                                    cx,
                                )
                            });
                        }),
                );
            }
            dialog
                .title(tr!("v3-template"))
                .w((w.viewport_size().width - px(40.)).min(px(580.)))
                .child(body)
        });
    }
}
