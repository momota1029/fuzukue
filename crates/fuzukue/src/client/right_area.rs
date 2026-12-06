use std::time::{Duration, Instant};

use fuzukue_server_protocol::{EditorTabTarget, Request, Response};
use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, Selectable as _},
    component::{
        button::{Button, ButtonVariants as _},
        v_flex, ActiveTheme as _, Sizable as _,
    },
    div,
    prelude::*,
    px, AnyElement, Context, Window,
};

use super::Client;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RightArea {
    References,
    Progress,
    History,
    Inbox,
}

impl Client {
    pub(super) fn right_area_switch(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .id("right-area-switch")
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.background)
            .gap_1()
            .p_1()
            .children(
                [
                    (
                        RightArea::References,
                        "reference-toggle",
                        IconName::BookOpen,
                        include_bytes!("../../assets/icons/book-open.svg").as_slice(),
                        "fuzukue-client-references",
                    ),
                    (
                        RightArea::Progress,
                        "work-toggle",
                        IconName::LayoutList,
                        include_bytes!("../../assets/icons/layout-list.svg").as_slice(),
                        "fuzukue-client-progress",
                    ),
                    (
                        RightArea::History,
                        "history-toggle",
                        IconName::GitBranch,
                        include_bytes!("../../assets/icons/git-branch.svg").as_slice(),
                        "fuzukue-client-history",
                    ),
                    (
                        RightArea::Inbox,
                        "inbox",
                        IconName::Inbox,
                        include_bytes!("../../assets/icons/inbox.svg").as_slice(),
                        "fuzukue-client-inbox",
                    ),
                ]
                .into_iter()
                .map(|(area, id, icon, svg, key)| {
                    let label = self.locale.text(key);
                    Button::new(id)
                        .ghost()
                        .small()
                        .icon(gpui_kit::component::Icon::new(icon).data(svg))
                        .selected(self.right_area == Some(area))
                        .tooltip(label)
                        .accessibility_label(label)
                        .disabled(area == RightArea::Inbox && self.selected.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_right_area(
                                (this.right_area != Some(area)).then_some(area),
                                cx,
                            );
                        }))
                }),
            )
            .child(
                Button::new("chat-settings")
                    .ghost()
                    .small()
                    .icon(gpui_kit::component::Icon::new(IconName::Settings)
                        .data(include_bytes!("../../assets/icons/settings.svg")))
                    .selected(self.chat_settings_open)
                    .tooltip(self.locale.text("chat-settings-title"))
                    .accessibility_label(self.locale.text("chat-settings-title"))
                    .disabled(self.selected.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.chat_settings_open {
                            this.chat_settings_open = false;
                            cx.notify();
                        } else {
                            this.open_chat_settings(window, cx);
                        }
                    })),
            )
    }

    pub(super) fn select_right_area(&mut self, area: Option<RightArea>, cx: &mut Context<Self>) {
        self.right_area = area;
        match area {
            Some(RightArea::References) => {
                self.load_sidebar_items(cx);
                let address = self.address;
                cx.spawn(async move |view, cx| {
                    if let Ok(Response::ReferenceFolders { folders }) =
                        super::wire::command(address, &Request::ListReferenceFolders).await
                    {
                        let _ = view.update(cx, |this, cx| {
                            for folder in folders {
                                if !this.reference_folders.contains(&folder) {
                                    this.reference_folders.push(folder);
                                }
                            }
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Some(RightArea::History) => self.load_commits(true, cx),
            Some(RightArea::Inbox) => {
                if let Some(thread) = self.selected.clone() {
                    self.refresh_inbox(&thread, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn right_area_content(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let area = self.right_area?;
        let (border, background, muted) = {
            let theme = cx.theme();
            (theme.border, theme.background, theme.muted_foreground)
        };
        let panel = match area {
            RightArea::Progress => self.render_work_pane(cx).into_any_element(),
            RightArea::Inbox => self.inbox_panel(cx)?.into_any_element(),
            RightArea::History => self.history_panel(cx),
            RightArea::References => v_flex()
                .id("reference-materials")
                .h_full()
                .overflow_y_scroll()
                .gap_1()
                .p_3()
                .when(
                    self.sidebar_search.documents.is_empty() && self.reference_folders.is_empty(),
                    |panel| {
                        panel.child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child(self.locale.text("fuzukue-client-references-empty")),
                        )
                    },
                )
                .children(
                    self.reference_folders
                        .iter()
                        .enumerate()
                        .map(|(index, folder)| {
                            let folder = folder.clone();
                            let name = if folder.path.is_empty() {
                                folder.toryo_id.clone()
                            } else {
                                format!("{} / {}", folder.toryo_id, folder.path)
                            };
                            Button::new(format!("reference-folder-{index}"))
                                .ghost()
                                .small()
                                .label(name)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let view = cx.weak_entity();
                                    super::document_browser::DocumentBrowser::open_saved_folder(
                                        this.address,
                                        this.locale,
                                        folder.clone(),
                                        window,
                                        cx,
                                        move |file, window, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                this.open_document_id(file.id, window, cx)
                                            });
                                        },
                                    );
                                }))
                        }),
                )
                .children(self.sidebar_search.documents.iter().map(|document| {
                    let document_id = document.id.clone();
                    Button::new(format!("reference-{}", document.id))
                        .ghost()
                        .small()
                        .label(document.display_name.clone())
                        .tooltip(document.locator.relative_path.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_search_result(
                                EditorTabTarget::Document {
                                    document_id: document_id.clone(),
                                },
                                window,
                                cx,
                            );
                        }))
                }))
                .into_any_element(),
        };
        Some(
            div()
                .id("right-area-content")
                .flex_none()
                .w((window.viewport_size().width * 0.37).min(px(340.)))
                .h_full()
                .min_h_0()
                .border_l_1()
                .border_color(border)
                .bg(background)
                .child(panel)
                .into_any_element(),
        )
    }

    pub(super) fn minor_notice(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let current = [
            self.list_error.as_ref(),
            self.sidebar_search.error.as_ref(),
            self.stream_error.as_ref(),
            self.document_error.as_ref(),
            self.selected
                .as_ref()
                .and_then(|id| self.drafts.get(id))
                .and_then(|draft| draft.error.as_ref()),
        ];
        let mut latest = None;
        for (message, seen) in current.into_iter().zip(&mut self.seen_notices) {
            if message != seen.as_ref() {
                *seen = message.cloned();
                if message.is_some() {
                    latest = message;
                }
            }
        }
        if let Some(message) = latest {
            self.notice = Some((message.clone(), Instant::now()));
            cx.spawn(async move |view, cx| {
                smol::Timer::after(Duration::from_secs(3)).await;
                let _ = view.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        let (message, started) = self.notice.as_ref()?;
        let elapsed = started.elapsed().as_secs_f32();
        if elapsed >= 3.5 {
            return None;
        }
        if elapsed >= 3.0 {
            window.request_animation_frame();
        }
        let theme = cx.theme();
        Some(
            div()
                .id("minor-notice")
                .absolute()
                .right_4()
                .bottom_4()
                .max_w(px(420.))
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .shadow_md()
                .px_4()
                .py_2()
                .text_sm()
                .opacity(((3.5 - elapsed) * 2.0).min(1.0))
                .child(message.clone())
                .into_any_element(),
        )
    }
}
