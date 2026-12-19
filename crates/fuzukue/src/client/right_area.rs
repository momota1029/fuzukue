use crate::{desk_ui, sizes::touch_button};

use gpui_kit::component::scroll::ScrollableElement as _;
use std::{io::Write as _, path::Path};
use std::time::{Duration, Instant};

use std::collections::{HashMap, HashSet};

use fuzukue_i18n::FluentArgs;
use fuzukue_server_protocol::{DocumentRoot, DocumentSummary, EditorTabTarget, Request, Response};
use gpui_kit::{
    assets::IconName,
    base::{Button as BaseButton, Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        v_flex, ActiveTheme as _, Icon,
    },
    canvas, div,
    prelude::*,
    px, relative, AnyElement, Context, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Window,
};

use super::Client;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RightArea {
    References,
    Progress,
    History,
    Inbox,
    Files,
}

const MIN_WIDTH: f32 = 220.;
const MAX_WIDTH: f32 = 620.;
const HANDLE_WIDTH: Pixels = px(16.);

pub(super) struct PaneWidth {
    preferred: f32,
    drag: Option<(Pixels, Pixels)>,
}

impl PaneWidth {
    pub(super) fn load() -> Self {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> Self {
        let preferred = std::fs::read(path).ok()
            .and_then(|bytes| serde_json::from_slice::<f32>(&bytes).ok())
            .filter(|width| width.is_finite())
            .unwrap_or(340.)
            .clamp(MIN_WIDTH, MAX_WIDTH);
        Self { preferred, drag: None }
    }

    fn path() -> std::path::PathBuf {
        super::client_state_dir().join("right-pane-width.json")
    }

    fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        let directory = path.parent().expect("pane settings directory");
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&serde_json::to_vec(&self.preferred)?)?;
        file.persist(path)?;
        Ok(())
    }

    fn resize(&mut self, x: Pixels, maximum: Pixels) {
        if let Some((start_x, start_width)) = self.drag {
            if x != start_x || px(self.preferred) <= maximum {
                self.preferred = f32::from((start_width + start_x - x).min(maximum))
                    .round().clamp(MIN_WIDTH, MAX_WIDTH);
            }
        }
    }

    pub(super) fn finish(&mut self) {
        if self.drag.take().is_some() {
            if let Err(error) = self.save_to(&Self::path()) {
                eprintln!("Could not save right pane width: {error:#}");
            }
        }
    }
}

#[cfg(test)]
#[test]
fn preferred_width_survives_reload() -> anyhow::Result<()> {
    let profile = tempfile::tempdir()?;
    let path = profile.path().join("client/right-pane-width.json");
    let mut width = PaneWidth::load_from(&path);
    assert_eq!(width.preferred, 340.);
    width.preferred = 480.;
    width.save_to(&path)?;
    assert_eq!(PaneWidth::load_from(&path).preferred, 480.);
    Ok(())
}

pub(super) struct CompactRequest {
    revision: String,
    error: Option<&'static str>,
}

fn compaction_state<'a>(info: &'a serde_json::Value, local: Option<&CompactRequest>) -> &'a str {
    // A newer snapshot, including a quick completion before the ack, wins.
    if let Some(request) = local.filter(|r| info["revision"] == r.revision) {
        return request.error.unwrap_or("running");
    }
    info["state"].as_str().unwrap_or("unsupported")
}

impl Client {
    pub(super) fn compacting(&self, draft: &super::Draft) -> bool {
        compaction_state(&self.open_work["context_compaction"], draft.compaction.as_ref()) == "running"
    }

    fn compact_revision(&self, thread: &str) -> Option<&str> {
        let draft = self.drafts.get(thread)?;
        if self.selected.as_deref() != Some(thread) || self.stream_error.is_some()
            || self.transcript.as_ref()?.active || !self.open_work["desk"].is_null()
            || self.compacting(draft) || draft.action_pending
            || draft.post.as_ref().is_some_and(|post| post.sending)
        {
            return None;
        }
        self.open_work["context_compaction"]["revision"].as_str()
    }

    fn request_compaction(&mut self, thread: &str, revision: &str, cx: &mut Context<Self>) {
        if self.compact_revision(thread) != Some(revision) {
            return;
        }
        let thread = thread.to_owned();
        let revision = revision.to_owned();
        // A tab can close or switch before the server takes the request permit.
        // Count only outstanding acknowledgements, never stale draft revisions.
        self.pending_compactions += 1;
        self.drafts.get_mut(&thread).expect("selected draft").compaction =
            Some(CompactRequest { revision: revision.clone(), error: None });
        let address = self.address;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let response = super::wire::command(address, &Request::CompactContext {
                thread_id: thread.clone(), revision: revision.clone(),
            }).await;
            let error = match response {
                Ok(Response::Accepted { thread_id, .. }) if thread_id == thread => None,
                Ok(Response::Error { code, .. }) if code == "unsupported_compaction" => Some("unsupported"),
                Ok(Response::Error { code, .. }) if code == "busy" => Some("busy"),
                _ => Some("unconfirmed"),
            };
            let _ = view.update(cx, |this, cx| {
                this.pending_compactions -= 1;
                if let Some(request) = this.drafts.get_mut(&thread).and_then(|d| d.compaction.as_mut())
                    .filter(|r| r.revision == revision)
                {
                    request.error = error;
                    cx.notify();
                }
            });
        }).detach();
    }

    fn context_panel(&self, thread: &str, window: &Window, cx: &Context<Self>) -> AnyElement {
        if self.selected.as_deref() != Some(thread) {
            return div().into_any_element();
        }
        let info = &self.open_work["context_compaction"];
        let state = compaction_state(info, self.drafts[thread].compaction.as_ref());
        let revision = self.compact_revision(thread).map(str::to_owned);
        let message = match state {
            "running" => Some("fuzukue-client-context-running"),
            "unsupported" => Some("fuzukue-client-context-unsupported"),
            _ if revision.is_none() => Some("fuzukue-client-context-busy"),
            "failed" => Some("fuzukue-client-context-failed"),
            "unconfirmed" => Some("fuzukue-client-context-unconfirmed"),
            "busy" => Some("fuzukue-client-context-busy"),
            "completed" => Some("fuzukue-client-context-completed"),
            "awaiting_usage" => Some("fuzukue-client-context-awaiting"),
            _ => None,
        };
        let thread = thread.to_owned();
        v_flex().id("context-details").w(px(300.)).max_w(window.viewport_size().width - px(32.))
            .gap_2().p_2().text_sm()
            .child(self.locale.text("fuzukue-client-context-description"))
            .children(message.map(|key| div().id("context-compact-status")
                .text_color(if matches!(state, "failed" | "unconfirmed") { cx.theme().danger }
                    else { cx.theme().muted_foreground })
                .child(self.locale.text(key))))
            .child(touch_button("context-compact").primary().w_full()
                .label(self.locale.text("fuzukue-client-context-compact"))
                .disabled(revision.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(revision) = &revision {
                        this.request_compaction(&thread, revision, cx);
                    }
                })))
            .into_any_element()
    }

    pub(super) fn desk_activity_label(&self) -> Option<String> {
        let desk = &self.open_work["desk"];
        if desk["cursor"].as_u64().is_some_and(|cursor| {
            self.transcript.as_ref().and_then(|t| t.turn_cursor()) == Some(cursor)
        }) {
            if let Ok(activity) = serde_json::from_value(desk["activity"].clone()) {
                return Some(super::work_pane::activity_label(self.locale, activity));
            }
        }
        if let Some(job) = self
            .work_jobs()
            .iter()
            .find(|job| job["open"] != false && job["state"] == "running")
        {
            let activity = serde_json::from_value(job["activity"].clone())
                .ok()
                .map(|activity| super::work_pane::activity_label(self.locale, activity))
                .unwrap_or_else(|| {
                    self.locale
                        .text("fuzukue-client-delegation-running")
                        .to_owned()
                });
            return Some(self.task_label(job, &activity));
        }
        None
    }

    pub(super) fn task_label(&self, job: &serde_json::Value, status: &str) -> String {
        let todo = job["todo_ids"][0].as_i64().and_then(|id| self.open_work["todos"].as_array()?
            .iter().find(|todo| todo["id"] == id)?["text"].as_str());
        let title = todo.or_else(|| job["text"].as_str()).unwrap_or_default()
            .lines().next().unwrap_or_default().trim();
        if title.is_empty() {
            return status.to_owned();
        }
        let mut chars = title.chars();
        let mut short: String = chars.by_ref().take(22).collect();
        if chars.next().is_some() {
            short.push('…');
        }
        format!("{status} · {short}")
    }

    pub(super) fn chat_status_row(&self, thread: &str, status: Option<AnyElement>, narrow: bool, cx: &Context<Self>) -> impl IntoElement {
        let mut args = FluentArgs::new();
        let (doing, total) = self.todo_counts();
        args.set("doing", doing.to_string());
        args.set("total", total.to_string());
        let todo = self.locale.format("fuzukue-client-status-todo", &args);
        let info = &self.open_work["context_compaction"];
        let percent = self.open_work["context_used_percent"].as_u64();
        let state = compaction_state(info, self.drafts[thread].compaction.as_ref());
        let status = status.or_else(|| {
            let key = match state {
                "running" => "fuzukue-client-context-running",
                "failed" => "fuzukue-client-context-failed",
                "unconfirmed" => "fuzukue-client-context-unconfirmed",
                "completed" | "awaiting_usage" => "fuzukue-client-context-completed",
                _ => return None,
            };
            Some(div().id("context-progress").truncate()
                .when(matches!(state, "failed" | "unconfirmed"), |d| d.text_color(cx.theme().danger))
                .child(self.locale.text(key)).into_any_element())
        });
        let approval = self.transcript.as_ref().and_then(|transcript| {
            use fuzukue_server_protocol::PromptKind;
            if self.stream_error.is_some() {
                return None;
            }
            if transcript.pending.as_ref().is_some_and(|p| p.kind == PromptKind::Approval) {
                return Some(self.locale.text("fuzukue-client-desk-approval").to_owned());
            }
            let worker = transcript.worker_prompts.values().any(|p| p.pending.kind == PromptKind::Approval);
            if transcript.active || worker {
                if let Some(job) = self.work_jobs().iter().find(|job| job["open"] != false && job["state"] == "approval") {
                    return Some(self.task_label(job, self.locale.text("fuzukue-client-worker-approval")));
                }
            }
            worker.then(|| self.locale.text("fuzukue-client-worker-approval").to_owned())
        });
        // Keep room for approval and live activity when all controls are present.
        let compact = narrow && (approval.is_some() || status.is_some());
        let context = (percent.is_some() || info.is_object()).then(|| {
            let label = if let Some(percent) = percent {
                args.set("percent", percent.to_string());
                self.locale.format("fuzukue-client-status-context", &args)
            } else {
                self.locale.text("fuzukue-client-context-unknown").to_owned()
            };
            let view = cx.weak_entity();
            let thread = thread.to_owned();
            gpui_kit::component::popover::Popover::new(format!("chat-context-{thread}"))
                .anchor(gpui_kit::Anchor::BottomRight)
                .min_w(crate::sizes::TOUCH_TARGET).flex_shrink(1.)
                .trigger(touch_button("chat-status-context").ghost().px(px(6.))
                    .accessibility_label(label.clone()).tooltip(label.clone())
                    .child(div().text_sm().min_w_0().truncate()
                        .text_color(cx.theme().muted_foreground)
                        .when(percent.is_some_and(|p| p > 80), |d| d.text_color(cx.theme().warning))
                        .child(if compact { percent.map_or_else(|| "…".into(), |p| format!("{p}%")) } else { label })))
                .content(move |_, window, cx| {
                    view.update(cx, |this, cx| this.context_panel(&thread, window, cx))
                        .unwrap_or_else(|_| div().into_any_element())
                })
        });
        h_flex()
            .id("chat-status-row")
            .w_full()
            .min_w_0()
            .h(crate::sizes::TOUCH_TARGET)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(h_flex().flex_1().min_w_0().gap_2().overflow_hidden()
                .children(approval.map(|label| div().id("chat-approval-status")
                    .min_w_0().flex_shrink(1.).truncate().rounded_md().px_2().py_1()
                    .when(status.is_some(), |badge| badge.max_w(gpui_kit::relative(if compact { 0.72 } else { 0.55 })))
                    .when(compact, |badge| badge.px_1().text_xs())
                    .bg(cx.theme().danger.opacity(0.10)).text_color(cx.theme().danger)
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(if compact { self.locale.text("break-approval").to_owned() } else { label })))
                .children(status.map(|text| div().id("chat-status")
                    .flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(text))))
            .child(self.progress_toggle(thread, cx))
            .child(touch_button("work-toggle").ghost()
                .selected(self.right_area == Some(RightArea::Progress))
                .accessibility_label(todo.clone())
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(todo))
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_right_area(RightArea::Progress, cx);
                })))
            .children(context)
            .child(gpui_kit::component::popover::Popover::new(format!("chat-settings-popover-{thread}"))
                .anchor(gpui_kit::Anchor::BottomRight)
                .trigger(touch_button("chat-settings").ghost()
                    .selected(self.chat_role_models.is_some())
                    .icon(Icon::new(IconName::Menu).data(desk_ui::SETTINGS))
                    .tooltip(self.locale.text("chat-settings-title"))
                    .accessibility_label(self.locale.text("chat-settings-title")))
                .on_open_change({
                    let view = cx.weak_entity();
                    let thread = thread.to_owned();
                    move |open, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if this.selected.as_deref() == Some(thread.as_str()) {
                                this.chat_role_models = open.then(|| super::chat_settings::RoleModels::open(this, Some(thread.clone()), cx));
                                cx.notify();
                            }
                        });
                    }
                })
                .content({
                    let view = cx.weak_entity();
                    move |_, window, cx| {
                        let width = desk_ui::dialog_width(window, 380.).max(px(180.)) - px(12.);
                        let height = window.viewport_size().height * 0.65;
                        let popup = cx.weak_entity();
                        view.update(cx, |this, cx| {
                            div().w(width).max_h(height)
                                .children(this.chat_settings_panel(height, popup, cx)).into_any_element()
                        }).unwrap_or_else(|_| div().into_any_element())
                    }
                }))
    }

    fn right_pane_divider(&self, width: Pixels, maximum: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let capture = canvas(|_, _, _| (), move |_, (), window, _| {
            let moving = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() {
                    let _ = moving.update(cx, |this, cx| {
                        if this.right_pane.drag.is_some() {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.right_pane.resize(event.position.x, maximum);
                            } else {
                                this.right_pane.finish();
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }
                    });
                }
            });
            let release = view.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase.capture() && event.button == MouseButton::Left {
                    let _ = release.update(cx, |this, cx| {
                        if this.right_pane.drag.is_some() {
                            this.right_pane.resize(event.position.x, maximum);
                            this.right_pane.finish();
                            cx.notify();
                            cx.stop_propagation();
                        }
                    });
                }
            });
        }).absolute().size(px(0.));
        let accent = cx.theme().ring;
        div().id("right-pane-divider").absolute().left(px(0.)).top_0()
            .w(HANDLE_WIDTH).h_full().cursor_col_resize().group("right-pane-divider")
            .child(div().w(px(1.)).h_full()
                .bg(if self.right_pane.drag.is_some() { accent } else { cx.theme().border })
                .group_hover("right-pane-divider", move |style| style.bg(accent)))
            .child(capture)
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                this.right_pane.drag = Some((event.position.x, width));
                cx.notify();
                cx.stop_propagation();
            }))
    }

    pub(super) fn toggle_right_area(&mut self, area: RightArea, cx: &mut Context<Self>) {
        self.select_right_area((self.right_area != Some(area)).then_some(area), cx);
    }

    pub(super) fn select_right_area(&mut self, area: Option<RightArea>, cx: &mut Context<Self>) {
        self.right_pane.finish();
        self.right_area = area;
        self.watch_github_inbox(cx);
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
                    let roots = super::document_browser::document_roots_with_legacy(address).await;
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

    pub(super) fn right_pane_widths(&self, area: RightArea, window: &Window) -> (Pixels, Pixels) {
        let available = window.viewport_size().width - self.sidebar.inset(window);
        // Saving a folder opens References alongside the current work. Keep room
        // for the composer and its actions, or use the full width below them.
        let maximum = if area == RightArea::References {
            let frame = gpui_kit::component::window_paddings(window);
            available - frame.left - frame.right - px(320.)
        } else {
            (available - px(240.)).max(available * 0.45)
        }.min(px(MAX_WIDTH));
        let stacked = area == RightArea::References && maximum < px(MIN_WIDTH);
        let width = if stacked { px(0.) } else { px(self.right_pane.preferred).min(maximum) };
        (width, maximum)
    }

    pub(super) fn right_area_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Pixels, AnyElement)> {
        let area = self.right_area?;
        let (width, maximum) = self.right_pane_widths(area, window);
        let stacked = width == px(0.);
        let background = cx.theme().background;
        let panel = match area {
            RightArea::Progress => self.render_work_pane(window, cx).into_any_element(),
            RightArea::Inbox => self.inbox_panel(cx)?.into_any_element(),
            RightArea::History => return None,
            RightArea::References => self.references_panel(cx).into_any_element(),
            RightArea::Files => self.files_panes.right()?.clone().into_any_element(),
        };
        Some((
            width,
            v_flex()
                .id("right-area-content")
                .relative()
                .flex_none()
                .min_h_0()
                .bg(background)
                .when_else(stacked,
                    |pane| pane.w_full().h(relative(0.44)).border_t_1().border_color(cx.theme().border),
                    |pane| pane.w(width).h_full().pl(HANDLE_WIDTH))
                .children((!matches!(area, RightArea::Progress | RightArea::Files)).then(|| {
                    h_flex().justify_end()
                        .child(self.close_right_area_button("right-pane-close", cx))
                }))
                .child(div().flex_1().min_h_0().child(panel))
                .when(!stacked, |pane| pane.child(self.right_pane_divider(width, maximum, cx)))
                .into_any_element(),
        ))
    }

    pub(super) fn close_right_area_button(&self, id: &'static str, cx: &Context<Self>) -> gpui_kit::component::button::Button {
        let label = self.locale.text("fuzukue-client-close");
        touch_button(id).ghost().icon(IconName::Close).accessibility_label(label).tooltip(label)
            .on_click(cx.listener(|this, _, _, cx| this.select_right_area(None, cx)))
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
            .min_h_0()
            .child(div().px_3().pt_3().font_semibold().child(locale.text("fuzukue-client-references")))
            .child(v_flex()
            .id("reference-materials-content")
            .flex_1().min_h_0()
            .overflow_y_scrollbar().id("reference-materials-content")
            .gap_2().p_3().pt_2()
            .child(h_flex().flex_wrap().justify_between().gap(crate::sizes::TARGET_GAP)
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
                        let name = crate::document_browser::workspace::folder_location(&folder);
                        let title = crate::document_browser::workspace::folder_name(&folder);
                        touch_button(format!("reference-folder-{index}"))
                            .ghost().h(px(58.)).w_full().min_w_0().flex_none()
                            .justify_start()
                            .accessibility_label(name.clone()).tooltip(name.clone())
                            .child(desk_ui::context(desk_ui::FOLDER, title, None, name, cx))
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
            })))
    }

    pub(super) fn minor_notice(
        &mut self,
        window: &mut Window,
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
                // Search has a persistent local error with a refresh action.
                let in_search = self.sidebar_search.visible && message.is_some()
                    && (message == self.sidebar_search.error.as_ref() || message == self.list_error.as_ref());
                if message.is_some() && !in_search {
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
        } else if self.notice.as_ref().is_some_and(|(message, _)| !current.contains(&Some(message))) {
            // A resolved error must not cover the input of the next tab for
            // the remainder of the notification timeout.
            self.notice = None;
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

#[cfg(test)]
#[test]
fn compaction_snapshot_supersedes_local_requests_and_old_servers_are_unavailable() {
    use serde_json::json;
    let mut request = CompactRequest { revision: "first".into(), error: None };
    let ready = json!({"state":"ready","revision":"first"});
    assert_eq!(compaction_state(&ready, None), "ready");
    assert_eq!(compaction_state(&ready, Some(&request)), "running");
    request.error = Some("unconfirmed");
    assert_eq!(compaction_state(&ready, Some(&request)), "unconfirmed");
    for state in ["running", "completed", "failed", "unsupported", "awaiting_usage"] {
        let next = json!({"state":state,"revision":"next"});
        assert_eq!(compaction_state(&next, Some(&request)), state);
    }
    assert_eq!(compaction_state(&json!(null), None), "unsupported");
}

impl PaneWidth {
    pub(super) fn desk_width(&mut self, width: f32) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::Status::*;
        if self.drag.is_some() {
            return Busy;
        }
        if !(MIN_WIDTH..=MAX_WIDTH).contains(&width) {
            return OutOfRange;
        }
        self.preferred = width;
        if self.save_to(&Self::path()).is_ok() {
            Applied
        } else {
            Failed
        }
    }
}
