//! One work board per desktop connection. Planning is a read. Only an
//! explicit confirmation sends the reviewed reservations and their grants.
use super::*;
use crate::appearance::rgb;
use fuzukue_v3::{
    office::{Action, Board, Change, Exchange, Job, Reservation, Route, Status},
    AgentRun, PermissionMode,
};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex, WindowExt as _,
    },
    div, AnyElement, Div, KeyDownEvent,
};

mod history;
mod hub;
mod intake;
mod jobs;
mod progress;
mod team;

const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x58716e;
const LINE: u32 = 0xdfe6e3;
const WARN: u32 = 0x99472c;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    #[default]
    Intake,
    Queue,
    Progress,
    History,
    Import,
    Team,
    Hub,
}

#[derive(Default)]
pub(super) struct Office {
    pub enabled: bool,
    pub open: bool,
    in_rail: bool,
    page: Page,
    board: Board,
    team: team::State,
    hub: hub::State,
    listed: bool,
    // A delayed background List must never overwrite a newer action.
    sequence: u64,
    polled: Option<Instant>,
    polling: bool,
    busy: bool,
    error: String,
    draft: Option<Entity<TextareaState>>,
    planned: String,
    routes: Vec<intake::Draft>,
    filter: jobs::Filter,
    job_page: usize,
    adopt_to: String,
    compare: Option<Exchange>,
    compare_from: String,
    sessions: imports::Page,
    preview: Option<imports::Preview>,
    preview_start: usize,
}

impl Office {
    pub fn in_rail(&self) -> bool {
        self.open && self.in_rail
    }

    pub fn close(&mut self) {
        self.open = false;
        self.in_rail = false;
    }

    pub fn leave_rail(&mut self) {
        if self.in_rail() {
            self.close();
        }
    }

    pub fn unsent(&self, cx: &gpui_kit::App) -> bool {
        self.busy
            || self.hub.unsent(cx)
            || self.team.unsent(cx)
            || self
                .draft
                .as_ref()
                .is_some_and(|d| d.read(cx).text().len() > 0)
    }
}

fn hint(text: impl Into<String>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(MUTED))
        .whitespace_normal()
        .child(text.into())
}

fn card() -> Div {
    v_flex()
        .w_full()
        .flex_none()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(0xffffff))
}

fn compact(text: &str, length: usize) -> String {
    let mut label = text.chars().take(length).collect::<String>();
    if label.len() < text.len() {
        label.push('…');
    }
    label.replace(['\n', '\r'], " ")
}

fn job_action(job: &Job, change: Change) -> Action {
    Action::Change {
        id: job.id.clone(),
        generation: job.generation,
        change,
    }
}

fn control(
    id: impl Into<String>,
    label: impl Into<String>,
    cx: &Cx,
    f: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
) -> Button {
    Button::new(id.into())
        .label(label.into())
        .on_click(cx.listener(move |s, _, w, cx| {
            if !w.has_marked_text(cx) {
                f(s, w, cx);
                cx.notify();
            }
        }))
}

fn select(
    id: impl Into<String>,
    label: impl Into<String>,
    options: Vec<(String, String, bool)>,
    cx: &Cx,
    f: impl Fn(&mut Desk, &str, &mut Window, &mut Cx) + 'static,
) -> impl IntoElement {
    let desk = cx.weak_entity();
    let f = std::rc::Rc::new(f);
    let label = label.into();
    Button::new(id.into())
        .label(format!("{}  ▾", compact(&label, 24)))
        .tooltip(label)
        .disabled(options.is_empty())
        .dropdown_menu(move |mut menu, _, _| {
            for (value, title, checked) in &options {
                let value = value.clone();
                let desk = desk.clone();
                let f = f.clone();
                menu = menu.item(
                    PopupMenuItem::new(compact(title, 48))
                        .checked(*checked)
                        .on_click(move |_, w, cx| {
                            if !w.has_marked_text(cx) {
                                let _ = desk.update(cx, |s, cx| {
                                    if !s.office.busy {
                                        f(s, &value, w, cx);
                                        cx.notify();
                                    }
                                });
                            }
                        }),
                );
            }
            menu
        })
}

impl Desk {
    fn office_targets(&self, current: &str) -> Vec<(String, String, bool)> {
        self.threads
            .iter()
            .filter(|t| !t.archived && t.app().is_empty())
            .map(|t| (t.key.clone(), t.title.clone(), t.key == current))
            .collect()
    }

    fn office_visit(&mut self, file: String, w: &mut Window, cx: &mut Cx) {
        if !self.foreground || !self.office.open || w.has_marked_text(cx) {
            return;
        }
        self.office.close();
        self.visit(self.servers.current, file, w, cx);
    }

    pub(super) fn turn_stop_button(&self, turn: &str, cx: &Cx) -> Option<Button> {
        // A queued turn can only be stopped via the owning desktop's work board.
        // Chat and board snapshots may arrive in either order after a retry.
        let action = if turn.starts_with("office/") {
            if !self.office.enabled {
                return None;
            }
            let job = self.office.board.jobs.iter().find(|job| {
                job.managed
                    && job.status == Status::Running
                    && job.file == self.file
                    && job.turn == turn
            })?;
            Some(job_action(job, Change::Cancel))
        } else {
            None
        };
        let room = self.room_key();
        let turn = turn.to_owned();
        Some(
            sizes::touch_button(format!("stop-turn-{room:?}-{turn:?}"))
                .label(tr!("v3-stop"))
                .outline()
                .disabled(if action.is_some() {
                    self.office.busy
                } else {
                    self.busy()
                })
                .on_click(cx.listener(move |s, _, w, cx| {
                    if !s.foreground || s.room_key() != room || s.supplement_target() != Some(&turn)
                    {
                        return;
                    }
                    if let Some(action) = &action {
                        s.office_request(action.clone(), w, cx);
                    } else {
                        s.schedule(sync::Operation::Stop(turn.clone()), cx);
                    }
                })),
        )
    }

    pub(super) fn poll_office(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.office.enabled
            || !self.online
            || !self.foreground
            || self.office.busy
            || self.office.polling
        {
            return;
        }
        let delay = if self.office.open { 2 } else { 6 };
        if self
            .office
            .polled
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(delay))
        {
            self.office_request(Action::List, w, cx);
        }
    }

    fn office_request(&mut self, action: Action, w: &mut Window, cx: &mut Cx) {
        if self.office.busy
            || !self.office.enabled
            || (!matches!(action, Action::List) && w.has_marked_text(cx))
        {
            return;
        }
        let Some(key) = roots::key(&self.config.endpoint) else {
            return;
        };
        let poll = matches!(action, Action::List);
        let plan = matches!(action, Action::Plan { .. });
        let enqueue = matches!(action, Action::Enqueue { .. });
        let import = matches!(action, Action::Import { .. } | Action::ImportClaude { .. });
        let receipt = team::Receipt::for_action(&action);
        let hub_receipt = hub::Receipt::for_action(&action);
        let goal = matches!(&action, Action::Enqueue { jobs } if jobs.iter().any(|job| job.agents.as_ref().is_some_and(|a| a.autonomous)));
        if poll {
            if self.office.polling {
                return;
            }
            self.office.polling = true;
        } else {
            self.office.busy = true;
            self.office.error.clear();
            cx.notify();
        }
        self.office.sequence += 1;
        let sequence = self.office.sequence;
        let endpoint = self.config.endpoint.clone();
        cx.spawn_in(w, async move |desk, cx| {
            let result = smol::unblock(move || {
                match endpoint
                    .connection()
                    .call(Request::Office { key, action })?
                {
                    Reply::Office { board } => Ok(board),
                    _ => bail!(tr!("v3-office-unavailable")),
                }
            })
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                if poll {
                    s.office.polling = false;
                } else {
                    s.office.busy = false;
                }
                if sequence != s.office.sequence {
                    return;
                }
                s.office.polled = Some(Instant::now());
                match result {
                    Err(e) => {
                        if !poll || s.office.open {
                            s.office.error = e.to_string();
                            if !s.office.open {
                                w.push_notification(s.office.error.clone(), cx);
                            }
                        }
                    }
                    Ok(board) if plan => s.office_planned(board.routes, cx),
                    Ok(mut board) => {
                        let opened = std::mem::take(&mut board.opened);
                        // The first snapshot establishes a baseline. Later snapshots
                        // may contain several finishes between polls, even for a
                        // direct request that never appeared as Running here.
                        if s.office.listed && s.foreground {
                            // Polling can finish just before the user opens a proposal.
                            // Keep its Save and Apply actions clear of duplicate alerts.
                            let dialogue = (s.dialogue()
                                && s.archive.is_none()
                                && (!s.special() || s.task.is_some() || s.review.is_some()))
                            .then_some(s.file.as_str());
                            if let Some(note) =
                                jobs::notification(&s.office.board, &board, dialogue)
                            {
                                w.push_notification(note, cx);
                            }
                        }
                        if !poll && !board.notice.is_empty() {
                            w.push_notification(std::mem::take(&mut board.notice), cx);
                        }
                        s.office.listed = true;
                        s.office.board = board;
                        s.office.team.received(receipt);
                        s.office.hub.received(hub_receipt);
                        if s.office.page == Page::Team {
                            s.prepare_team(w, cx);
                        }
                        if !poll {
                            s.last_list = Instant::now() - Duration::from_secs(5);
                            s.next_sync = Instant::now();
                        }
                        if enqueue {
                            s.office.draft = None;
                            s.office.planned.clear();
                            s.office.routes.clear();
                            s.office.filter = Default::default();
                            s.office.job_page = 0;
                            s.office.page = if goal {
                                s.office.team.tab = team::Tab::Goals;
                                Page::Team
                            } else {
                                Page::Queue
                            };
                        }
                        if import {
                            if let Some(origin) = s.office.preview.take().and_then(|p| p.origin) {
                                if s.tabs.record_import(&opened, origin).is_err() {
                                    w.push_notification(
                                        tr!("v3-office-import-index-error").to_owned(),
                                        cx,
                                    );
                                }
                            }
                        }
                        if !opened.is_empty() && !poll {
                            s.office_visit(opened, w, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_office(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.office.open {
            self.office.close();
            w.blur(cx);
        } else if self.office.enabled {
            self.open_intake(w, cx);
        }
        cx.notify();
    }

    fn open_intake(&mut self, w: &mut Window, cx: &mut Cx) {
        self.show_office(Page::Intake, w, cx);
        if let Some(input) = &self.office.draft {
            input.update(cx, |e, cx| e.focus(w, cx));
        }
    }

    // The + menu always goes to intake. Selecting the pinned row resumes
    // the last page. Both share the same editor and pending reservations.
    pub(super) fn open_rail_office(&mut self, intake: bool, w: &mut Window, cx: &mut Cx) {
        if !self.foreground || !self.office.enabled || w.has_marked_text(cx) {
            return;
        }
        if intake {
            self.tabs.pin_office(true);
        }
        self.tabs.show_history = false;
        self.apps_open = false;
        self.office.in_rail = true;
        if intake || self.office.page == Page::Intake {
            self.open_intake(w, cx);
        } else {
            self.show_office(self.office.page, w, cx);
        }
        cx.notify();
    }

    fn show_office(&mut self, page: Page, w: &mut Window, cx: &mut Cx) {
        w.blur(cx);
        if self.office.page == Page::Hub || page == Page::Hub {
            self.office.hub.clear_confirmation();
            self.office.team.clear_selection();
        }
        self.office.open = true;
        self.office.page = page;
        self.office.job_page = 0;
        self.office.error.clear();
        if page == Page::Intake && self.office.draft.is_none() {
            self.reload_agent_choices();
            let editor =
                cx.new(|cx| TextareaState::new(w, cx).placeholder(tr!("v3-office-example")));
            cx.subscribe(&editor, |s, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    s.office.error.clear();
                    cx.notify();
                }
            })
            .detach();
            self.office.draft = Some(editor);
        }
        if page == Page::Team {
            self.prepare_team(w, cx);
        }
        if page == Page::Import && self.office.sessions.items.is_empty() {
            self.browse_sessions(self.office.sessions.source, 0, None, cx);
        }
        self.office.polled = None;
        self.poll_office(w, cx);
    }

    pub(super) fn office_button(&self, cx: &Cx) -> Button {
        let unread = self
            .office
            .board
            .jobs
            .iter()
            .filter(|j| jobs::unread(j))
            .count();
        let label = if unread > 0 {
            tr!("v3-office-notice", count = unread)
        } else {
            tr!("v3-office").to_owned()
        };
        control("open-office", label, cx, move |s, w, cx| {
            if s.office.open {
                s.office.close();
                w.blur(cx);
            } else {
                let page = if unread > 0 && !s.office.unsent(cx) {
                    s.office.filter = jobs::Filter::Unread;
                    Page::Queue
                } else {
                    s.office.page
                };
                s.show_office(page, w, cx);
            }
        })
        .tooltip(format!("{}  ·  Ctrl+Shift+O", tr!("v3-office")))
        .when(unread > 0 || self.office.open, |b| b.primary())
    }

    pub(super) fn office_screen(&self, cx: &Cx) -> AnyElement {
        let page = self.office.page;
        let mut nav = h_flex()
            .w_full()
            .flex_none()
            .gap_2()
            .flex_wrap()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .bg(rgb(0xffffff));
        for (tab, label) in [
            (Page::Intake, tr!("v3-office-intake")),
            (Page::Queue, tr!("v3-office-queue")),
            (Page::History, tr!("v3-office-history")),
            (Page::Import, tr!("v3-office-import")),
            (Page::Progress, tr!("v3-office-progress")),
            (Page::Team, tr!("v3-team")),
            (Page::Hub, tr!("v3-hub")),
        ] {
            nav = nav.child(
                control(format!("office-{tab:?}"), label, cx, move |s, w, cx| {
                    s.show_office(tab, w, cx)
                })
                .when(tab == page, |b| b.primary())
                .disabled(self.office.busy),
            );
        }
        nav = nav
            .child(div().flex_1())
            .when(self.office.busy, |d| {
                d.child(hint(tr!("v3-office-working")))
            })
            .child(control("office-back", tr!("v3-back"), cx, |s, w, cx| {
                s.office.close();
                w.blur(cx);
            }));
        let content = match page {
            Page::Intake => self.intake_page(cx),
            Page::Queue => self.jobs_page(cx),
            Page::Progress => self.progress_page(cx),
            Page::History => self.history_page(cx),
            Page::Import => self.import_page(cx),
            Page::Team => self.team_page(cx),
            Page::Hub => self.hub_page(cx),
        };
        v_flex()
            .id("office")
            .when(self.office.in_rail(), |d| d.h_full())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .bg(rgb(0xf5f8f7))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && !w.has_marked_text(cx) {
                    s.office.close();
                    w.blur(cx);
                    cx.notify();
                }
            }))
            .child(nav)
            .when(!self.office.error.is_empty() || !self.office.enabled, |d| {
                d.child(
                    div()
                        .flex_none()
                        .p_2()
                        .text_color(rgb(WARN))
                        .bg(rgb(0xfff4dc))
                        .whitespace_normal()
                        .child(if self.office.enabled {
                            self.office.error.clone()
                        } else {
                            tr!("v3-office-unavailable").to_owned()
                        }),
                )
            })
            .child(
                v_flex()
                    .id(format!(
                        "office-body-{page:?}-{:?}-{:?}",
                        self.office.team.tab, self.office.hub.tab
                    ))
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .overflow_y_scroll()
                    .items_center()
                    .p_4()
                    .child(
                        content
                            .max_w(px(980.))
                            .w_full()
                            .min_w_0()
                            .flex_none()
                            .gap_3(),
                    ),
            )
            .into_any_element()
    }
}
