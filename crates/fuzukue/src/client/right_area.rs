use crate::sizes::touch_button;

use gpui_kit::component::scroll::ScrollableElement as _;
use std::time::{Duration, Instant};

use std::collections::{HashMap, HashSet};

use fuzukue_server_protocol::{DocumentRoot, DocumentSummary, EditorTabTarget, Request, Response};
use gpui_kit::{
    assets::IconName,
    base::{Button as BaseButton, Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        v_flex, ActiveTheme as _,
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
    ChatSettings,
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
            .gap(crate::sizes::TARGET_GAP)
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
                    (
                        RightArea::ChatSettings,
                        "chat-settings",
                        IconName::Menu,
                        include_bytes!("../../assets/icons/settings.svg").as_slice(),
                        "chat-settings-title",
                    ),
                ]
                .into_iter()
                .map(|(area, id, icon, svg, key)| {
                    let label = self.locale.text(key);
                    touch_button(id)
                        .ghost()
                        .icon(gpui_kit::component::Icon::new(icon).data(svg))
                        .selected(self.right_area == Some(area))
                        .tooltip(label)
                        .accessibility_label(label)
                        .disabled(matches!(area, RightArea::Inbox | RightArea::ChatSettings) && self.selected.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if area == RightArea::ChatSettings {
                                this.toggle_chat_settings(cx);
                            } else {
                                this.select_right_area((this.right_area != Some(area)).then_some(area), cx);
                            }
                        }))
                }),
            )
    }

    pub(super) fn select_right_area(&mut self, area: Option<RightArea>, cx: &mut Context<Self>) {
        self.right_area = area;
        self.load_history_for_right_area(cx);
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
                self.reference_roots = None;
                self.reference_roots_task = Some(cx.spawn(async move |view, cx| {
                    use super::document_browser::{document_roots, legacy_document_roots};
                    let mut roots = document_roots(address).await;
                    if let (Ok(roots), Ok(legacy)) = (&mut roots, legacy_document_roots(address).await) {
                        for root in legacy {
                            if !roots.iter().any(|candidate| candidate.toryo_id == root.toryo_id && candidate.root_id == root.root_id) {
                                roots.push(root);
                            }
                        }
                    }
                    let _ = view.update(cx, |this, cx| {
                        this.reference_roots = Some(roots.map_err(|error| error.to_string()));
                        this.reference_roots_task = None;
                        cx.notify();
                    });
                }));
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
        let (border, background) = {
            let theme = cx.theme();
            (theme.border, theme.background)
        };
        let panel = match area {
            RightArea::Progress => self.render_work_pane(cx).into_any_element(),
            RightArea::Inbox => self.inbox_panel(cx)?.into_any_element(),
            RightArea::History => self.history_panel(cx),
            RightArea::References => self.references_panel(cx).into_any_element(),
            RightArea::ChatSettings => self.chat_settings_panel(cx)?.into_any_element(),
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

    fn references_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let muted = cx.theme().muted_foreground;
        let hover = cx.theme().muted;
        let roots = self.reference_roots.as_ref().and_then(|roots| roots.as_ref().ok());
        let groups = reference_groups(&self.sidebar_search.documents, roots.map_or(&[], Vec::as_slice));
        let status = match (&self.reference_roots, &self.sidebar_search.error) {
            (Some(Err(error)), _) | (_, Some(error)) => Some(error.as_str()),
            (None, _) => Some(locale.text("fuzukue-client-references-loading")),
            (_, _) if self.sidebar_search.loading => Some(locale.text("fuzukue-client-references-loading")),
            (_, _) if groups.is_empty() => Some(locale.text("fuzukue-client-references-empty")),
            _ => None,
        };
        v_flex()
            .id("reference-materials")
            .h_full()
            .overflow_y_scrollbar().id("reference-materials")
            .gap_2()
            .p_3()
            .child(div().font_semibold().child(locale.text("fuzukue-client-references")))
            .child(h_flex().justify_between().gap(crate::sizes::TARGET_GAP)
                .child(div().text_xs().text_color(muted).child(locale.text("fuzukue-client-reference-folders")))
                .child(touch_button("reference-add-folder")
                    .ghost()
                    .label(locale.text("fuzukue-client-add-folder"))
                    .on_click(cx.listener(|this, _, window, cx| this.pick_reference_folder(window, cx)))))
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
                        touch_button(format!("reference-folder-{index}"))
                            .ghost()
                            .justify_start()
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
            .child(div().pt_2().text_xs().text_color(muted).child(locale.text("fuzukue-client-reference-files")))
            .children(status.map(|status| div().text_sm().text_color(muted).child(status.to_owned())))
            .children(groups.into_iter().map(|(root, documents)| {
                let location = format!("{} · {}", root.name, root.toryo_id);
                v_flex()
                    .gap(crate::sizes::TARGET_GAP)
                    .child(div().min_w_0().truncate().text_sm().child(location.clone()))
                    .children(documents.into_iter().map(|document| {
                        let id = document.id.clone();
                        let path = document.locator.relative_path.clone();
                        BaseButton::new(format!("reference-{id}"))
                            .min_h(crate::sizes::ROW_HEIGHT)
                            .w_full()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .hover(move |style| style.bg(hover))
                            .text_sm()
                            .accessibility_label(format!("{location} / {path}"))
                            .child(div().w_full().truncate().child(path))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_search_result(
                                    EditorTabTarget::Document { document_id: id.clone() },
                                    window,
                                    cx,
                                );
                            }))
                    }))
            }))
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

fn reference_groups<'a>(
    documents: &'a [DocumentSummary],
    roots: &'a [DocumentRoot],
) -> Vec<(&'a DocumentRoot, Vec<&'a DocumentSummary>)> {
    let mut groups: HashMap<_, Vec<_>> = HashMap::new();
    let mut seen = HashSet::new();
    for document in documents {
        let locator = &document.locator;
        let root = (locator.toryo_id.as_str(), locator.root_id.as_str());
        if seen.insert((root, locator.relative_path.as_str())) {
            groups.entry(root).or_default().push(document);
        }
    }
    // Historic and legacy local-client roots have no entry in the configured workspace list.
    roots.iter().filter_map(|root| {
        groups.remove(&(root.toryo_id.as_str(), root.root_id.as_str()))
            .map(|documents| (root, documents))
    }).collect()
}
