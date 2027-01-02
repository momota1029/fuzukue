//! The thread of the selected document. Turns arrive in chronological order.
mod diagram;
#[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
mod headless;
mod markup;
pub(super) use markup::message as guide_text;

use crate::{agents, appearance::rgb, rows::Rows};
use fuzukue_v3::{Phase, Turn, Worker};
use gpui_kit::{
    base::{ElementExt as _, Scrollbar, ScrollbarMode, StyledExt as _, TextSelectionScopeId},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex, v_flex, Icon, Sizable as _,
    },
    div,
    prelude::*,
    px, AnyElement, ClipboardItem, Context, Div, Pixels, SharedString, Window,
};

pub(super) const WIDTH: f32 = 900.;
const INK: u32 = 0x203138;
const MUTED: u32 = 0x657876;
const GREEN: u32 = 0x126759;
const SOFT: u32 = 0xe5f3ee;
const RULE: u32 = 0xe1e8e5;

pub fn conversation<T: 'static>(
    key: &str,
    turns: &[Turn],
    show_sent: bool,
    demo: bool,
    app: &str,
    shortcuts: Option<AnyElement>,
    quote: Option<fn(&mut T, String, &mut Window, &mut Context<T>)>,
    proposal: Option<fn(&mut T, String, Option<usize>, &mut Window, &mut Context<T>)>,
    window: &mut Window,
    cx: &mut Context<T>,
) -> AnyElement {
    let history = v_flex()
        .id(format!("v3-conversation-{key}"))
        .w_full()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(20.))
        .text_color(rgb(INK))
        .text_size(px(14.))
        .line_height(px(22.));
    if turns.is_empty() {
        return history
            .child(empty(key, demo, app).children(shortcuts))
            .into_any_element();
    }

    // Keep a single selection across messages. The identity survives chat
    // polling. Older messages are laid out when they come near the viewport.
    let scope = *window
        .use_keyed_state(format!("v3-history-selection-{key}"), cx, |_, _| {
            TextSelectionScopeId::new()
        })
        .read(cx);
    let rows = Rows::new(
        key,
        turns.iter().map(|t| t.id.as_str()),
        |i, width| estimate(&turns[i], width),
        Some(show_sent),
        window,
        cx,
    );
    let mut entries = Vec::with_capacity(rows.range.len());
    // Keep at most one extra parser on each side of the laid-out rows.
    // Short replies are parsed synchronously by TextView when they return.
    let nearby = rows.range.start.saturating_sub(1)..(rows.range.end + 1).min(turns.len());
    for index in nearby {
        let turn = &turns[index];
        let in_range = rows.range.contains(&index);
        if !in_range && turn.reply.len() <= 4 * 1024 {
            continue;
        }
        let answer = markup::Answer::new(key, turn, window, cx);
        if !in_range {
            continue;
        }
        let reply = SharedString::from(turn.reply.clone());
        let mut entry = v_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .max_w(px(WIDTH - 40.))
            .mx_auto()
            .py(px(16.))
            .gap(px(10.))
            .child(user_bubble(
                &turn.id,
                &turn.message,
                &turn.attachments,
                false,
            ));
        if let Some(t) = &turn.trace {
            let mut info = vec![t.task.clone(), t.reason.clone()];
            if !t.team.is_empty() {
                info.push(t.team.clone());
            }
            if t.improve != fuzukue_v3::routing::Improve::Off {
                info.push(format!("Dogfood {:?}", t.improve));
            }
            if let Some(ms) = t.elapsed_ms {
                info.push(format!("{:.1}s", ms as f64 / 1000.));
            }
            info.extend(t.checks.iter().cloned());
            entry = entry.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .child(info.join("  ·  ")),
            );
        }
        let has_commentary = turn
            .progress
            .iter()
            .any(|u| matches!(u, fuzukue_v3::ChatUpdate::Message { .. }));
        let mut supplements = turn.supplements.iter().peekable();
        for index in 0..=turn.progress.len() {
            while let Some(note) =
                supplements.next_if(|s| s.after.min(turn.progress.len()) <= index)
            {
                entry = entry.child(user_bubble(
                    &format!("{}-{}", turn.id, note.id),
                    &note.message,
                    &note.attachments,
                    true,
                ));
            }
            let Some(update) = turn.progress.get(index) else {
                break;
            };
            if let fuzukue_v3::ChatUpdate::Message { text } = update {
                entry = entry.child(div().min_w_0().child(markup::message(
                    format!("v3-comment-{}-{index}", turn.id),
                    text.clone(),
                    false,
                )));
                continue;
            }
            let latest = index + 1 == turn.progress.len();
            // After the model speaks, the status header still tracks the
            // current operation. Keep the transcript in the model's words.
            if has_commentary
                || (turn.permission.is_some_and(|p| p.automatic())
                    && !(latest && turn.phase.active()))
            {
                continue;
            }
            if let Some(text) = progress_text(update, latest && turn.phase.active()) {
                entry = entry.child(
                    div()
                        .id(format!("v3-update-{}-{index}", turn.id))
                        .w_full()
                        .min_w_0()
                        .text_size(px(13.))
                        .text_color(rgb(MUTED))
                        .whitespace_normal()
                        .child(text),
                );
            }
        }
        if reply.is_empty() && (turn.phase.active() || turn.phase == Phase::Failed) {
            entry = entry.child(header(turn, SharedString::default()));
        }

        if let Some(answer) = answer {
            entry = entry.child(
                div()
                    .id(format!("v3-answer-{}", turn.id))
                    .min_w_0()
                    .child(answer.view()),
            );
        }
        if let Some(note) = &turn.journal {
            entry = entry.child(
                v_flex()
                    .mt_2()
                    .gap_1()
                    .border_l_2()
                    .border_color(rgb(GREEN))
                    .pl_3()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(GREEN))
                            .child(tr!("v3-journal-saved")),
                    )
                    .child(div().whitespace_normal().child(note.text.clone())),
            );
        }
        if let Some(proposal) = proposal.filter(|_| turn.phase == Phase::Proposed) {
            let id = turn.id.clone();
            let style = ButtonCustomVariant::new(cx)
                .color(rgb(GREEN).into())
                .foreground(rgb(GREEN).into())
                .hover(rgb(SOFT).into())
                .active(rgb(RULE).into());
            entry = entry
                .child(
                    div()
                        .whitespace_normal()
                        .text_color(rgb(MUTED))
                        .text_size(px(13.))
                        .child(if turn.skill_edit.is_some() {
                            tr!("v3-skill-review")
                        } else if turn.document_edit {
                            tr!("v3-review-apply")
                        } else {
                            tr!("v3-review-local")
                        }),
                )
                .child(
                    Button::new(format!("v3-proposal-{id}"))
                        .custom(style)
                        .w_full()
                        .h(px(38.))
                        .icon(
                            Icon::default()
                                .data(include_bytes!("../../assets/icons/file-diff.svg")),
                        )
                        .label(tr!("v3-review-proposal"))
                        .accessibility_label(tr!("v3-review-proposal"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            proposal(this, id.clone(), None, window, cx);
                        })),
                );
        }
        if let Some(review) = proposal {
            for (i, task) in turn.suggestions.iter().enumerate() {
                let id = turn.id.clone();
                let name = match task {
                    fuzukue_v3::Suggestion::Open {
                        project,
                        path,
                        title,
                        ..
                    } => format!("{title} · {project}/{path}"),
                    fuzukue_v3::Suggestion::Call { name, .. } => name.clone(),
                    fuzukue_v3::Suggestion::Edit { project, edit, .. } => {
                        format!("{project}/{}", edit.path)
                    }
                    fuzukue_v3::Suggestion::Migration { project, map, .. } => {
                        let path = map["draft"]["path"].as_str().unwrap_or("main.yu");
                        format!("{project}/{path}  ·  {}.map.json", fuzukue_v3::leaf(path))
                    }
                    fuzukue_v3::Suggestion::Manuscript { project, name, .. } => {
                        format!("{project}/{name}")
                    }
                };
                entry = entry.child(
                    Button::new(format!("task-{id}-{i}"))
                        .w_full()
                        .label(format!(
                            "{} · {name}",
                            if matches!(task, fuzukue_v3::Suggestion::Open { .. }) {
                                tr!("v3-open")
                            } else {
                                tr!("v3-review-proposal")
                            }
                        ))
                        .on_click(
                            cx.listener(move |s, _, w, cx| review(s, id.clone(), Some(i), w, cx)),
                        ),
                );
            }
        }
        if !reply.is_empty() {
            let mut controls = header(turn, reply);
            if let Some(save) = quote.filter(|_| !turn.phase.active()) {
                let id = turn.id.clone();
                controls = controls.child(
                    Button::new(format!("remark-{id}"))
                        .label(tr!("nav-reply-quote"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |s, _, w, cx| save(s, id.clone(), w, cx))),
                );
            }
            entry = entry.child(controls);
        }
        entries.push(rows.row(entry));
    }
    let scroll = rows.scroll.clone();
    let history = rows
        .fill(history, entries)
        .track_scroll(&scroll)
        .text_selection_region(scope);
    v_flex()
        .relative()
        .w_full()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(rows.settle())
        .child(history)
        .child(Scrollbar::vertical(&scroll).mode(ScrollbarMode::Always))
        .into_any_element()
}

/// A rough height, replaced by the real one when the turn is laid out.
fn estimate(turn: &Turn, width: Pixels) -> Pixels {
    let columns = ((width.min(px(WIDTH)) - px(40.)) / px(11.)).max(8.) as usize;
    let updates = turn.progress.iter().filter_map(|u| match u {
        fuzukue_v3::ChatUpdate::Message { text } => Some(text.as_str()),
        _ => None,
    });
    let lines: usize = std::iter::once(turn.message.as_str())
        .chain(turn.supplements.iter().map(|s| s.message.as_str()))
        .chain(updates)
        .chain([turn.reply.as_str()])
        .flat_map(str::lines)
        .map(|line| 1 + line.chars().count() / columns)
        .sum();
    px(110. + 22. * lines as f32)
}

fn empty(key: &str, demo: bool, app: &str) -> Div {
    let (title, prompt) = if fuzukue_v3::is_dialogue(key) && app != "research" {
        (tr!("v3-new-chat"), tr!("v3-chat-hint"))
    } else if app == "research" {
        (tr!("v3-research-start"), tr!("v3-research-hint"))
    } else if app == "studio" {
        (tr!("v3-discuss"), tr!("v3-writing-hint"))
    } else {
        (tr!("v3-discuss"), tr!("v3-document-hint"))
    };
    v_flex()
        .w_full()
        .flex_1()
        .justify_center()
        .items_center()
        .py(px(24.))
        .gap(px(10.))
        .text_center()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(44.))
                .rounded_full()
                .bg(rgb(SOFT))
                .child(
                    Icon::default()
                        .data(include_bytes!("../../assets/icons/message-square.svg"))
                        .with_size(px(21.))
                        .text_color(rgb(GREEN)),
                ),
        )
        .child(div().font_semibold().child(title))
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(MUTED))
                .whitespace_normal()
                .child(prompt),
        )
        .when(demo, |d| {
            d.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(
                if fuzukue_v3::is_dialogue(key) && app != "research" {
                    tr!("v3-demo-chat")
                } else {
                    if app == "research" {
                        tr!("v3-research-demo")
                    } else if app == "studio" {
                        tr!("v3-demo-write")
                    } else {
                        tr!("v3-demo-replace")
                    }
                },
            ))
        })
}

pub(super) fn reference_text(status: &str, pages: u32) -> Option<String> {
    Some(match status {
        "" => return None,
        "applied" => tr!("v3-tex-reference-applied", pages = pages).into(),
        "missing" => tr!("v3-tex-reference-missing").into(),
        "mismatch" => tr!("v3-tex-reference-mismatch").into(),
        _ => tr!("v3-tex-reference-skipped").into(),
    })
}

fn add_migration_counts(
    report: &mut String,
    formulas: u32,
    literal: u32,
    pending: u32,
    unresolved: Option<u32>,
) {
    if formulas > 0 {
        report.push(' ');
        report.push_str(&tr!(
            "v3-progress-tex-formulas",
            formulas = formulas,
            converted = formulas.saturating_sub(literal)
        ));
    }
    if pending > 0 {
        report.push(' ');
        report.push_str(&tr!("v3-progress-tex-blocks", pending = pending));
    }
    if let Some(count) = unresolved.filter(|n| *n > 0) {
        report.push(' ');
        report.push_str(&tr!("v3-progress-tex-unresolved", count = count));
    }
}

fn user_bubble(id: &str, message: &str, attachments: &[String], supplement: bool) -> Div {
    div().w_full().min_w_0().flex().justify_end().child(
        crate::chat_ui::style_user_bubble(
            v_flex()
                .id(format!("v3-question-{id}"))
                .min_w_0()
                .max_w(gpui_kit::relative(0.82))
                .px_4()
                .when(supplement, |d| d.py_2().gap_1())
                .when(!supplement, |d| d.py_3().gap_2())
                .bg(rgb(SOFT)),
            gpui_kit::rems(0.75),
        )
        .when(supplement, |d| {
            d.child(
                div()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(tr!("v3-steer-note")),
            )
        })
        .when(
            attachments.is_empty() || !message.trim().is_empty() && message != "📎",
            |d| {
                d.child(markup::message(
                    format!("v3-user-{id}"),
                    message.to_owned(),
                    true,
                ))
            },
        )
        .children(attachments.iter().map(|name| {
            h_flex()
                .gap_1()
                .text_color(rgb(GREEN))
                .child(
                    Icon::default()
                        .data(include_bytes!("../../assets/icons/file-text.svg"))
                        .small(),
                )
                .child(div().min_w_0().truncate().child(name.clone()))
        })),
    )
}

fn progress_text(update: &fuzukue_v3::ChatUpdate, current: bool) -> Option<String> {
    use fuzukue_v3::ChatUpdate::*;
    Some(match update {
        Message { text } => text.clone(),
        CardsConverting if current => tr!("v3-progress-cards-converting").into(),
        CardsFailed if current => tr!("v3-progress-cards-failed").into(),
        CardsReady {
            cards,
            printed,
            formulas,
            literal,
            pending,
            unresolved,
        } => {
            let mut report = tr!(
                "v3-progress-cards-ready",
                cards = *cards,
                printed = *printed
            );
            add_migration_counts(&mut report, *formulas, *literal, *pending, *unresolved);
            report
        }
        TexRead => tr!("v3-progress-tex-read").into(),
        TexConverting if current => tr!("v3-progress-tex-converting").into(),
        TexReady {
            files,
            formulas,
            literal,
            pending,
            unresolved,
            reference,
            reference_pages,
        } => {
            let mut report = tr!("v3-progress-tex-ready", files = *files);
            add_migration_counts(&mut report, *formulas, *literal, *pending, *unresolved);
            if let Some(note) = reference_text(reference, reference_pages.unwrap_or(0)) {
                report.push(' ');
                report.push_str(&note);
            }
            report
        }
        TexFailed if current => tr!("v3-progress-tex-failed").into(),
        EditReady { changes } => tr!("v3-progress-edit-ready", changes = *changes),
        _ => return None,
    })
}

fn header(turn: &Turn, reply: SharedString) -> Div {
    let local = turn.phase == Phase::Done
        && turn.tasks.is_empty()
        && fuzukue_v3::guide::answer(&turn.message, turn.demo == Some(true))
            .is_some_and(|answer| answer == turn.reply);
    let model = if local { "" } else { agents::model_name(turn) };
    let status = match turn.phase {
        Phase::Planning if !turn.progress.is_empty() => match turn.progress.last() {
            Some(
                fuzukue_v3::ChatUpdate::TexReady { .. }
                | fuzukue_v3::ChatUpdate::CardsReady { .. }
                | fuzukue_v3::ChatUpdate::EditReady { .. },
            ) => tr!("v3-preparing").into(),
            _ => tr!("v3-working").into(),
        },
        Phase::Planning => tr!("v3-review-request").into(),
        Phase::Running if turn.tasks.is_empty() => tr!("v3-preparing").into(),
        Phase::Running => {
            let total = visible_tasks(turn).count();
            let finished = visible_tasks(turn)
                .filter(|(_, t)| t.report.is_some())
                .count();
            if total <= 1 {
                tr!("v3-working").into()
            } else {
                tr!("v3-progress", finished = finished, total = total)
            }
        }
        Phase::Synthesizing => tr!("v3-summarizing").into(),
        Phase::Done if turn.needs_input => tr!("v3-office-attention").into(),
        Phase::Done => String::new(),
        Phase::Proposed => tr!("v3-proposed").into(),
        Phase::Failed if turn.stopped => tr!("v3-stop").into(),
        Phase::Failed => tr!("v3-failed").into(),
    };
    h_flex()
        .w_full()
        .gap(px(6.))
        .text_size(px(13.))
        .line_height(px(18.))
        .when(!local && agents::has_front(turn), |row| {
            row.child(
                div()
                    .font_semibold()
                    .text_color(rgb(GREEN))
                    .child(tr!("v3-agent-front")),
            )
        })
        .child(
            div()
                .font_semibold()
                .text_color(rgb(GREEN))
                .child(match turn.demo {
                    _ if local => "Fuzukue",
                    _ if !turn
                        .agents
                        .as_ref()
                        .is_some_and(fuzukue_v3::AgentRun::dedicated)
                        && matches!(
                            turn.message.split_whitespace().next(),
                            Some("/tex" | "/card" | "/cards-yu")
                        )
                        && turn.permission != Some(fuzukue_v3::PermissionMode::Plan) =>
                    {
                        "fuzukue"
                    }
                    Some(true) => tr!("v3-demo"),
                    Some(false) => agents::provider(agents::turn_model(turn)),
                    None => "fuzukue",
                }),
        )
        .when(!model.is_empty(), |row| {
            row.child(div().truncate().min_w_0().text_color(rgb(MUTED)).child(
                if turn.fast
                    && turn.fast_mode == Some(fuzukue_v3::FastMode::Auto)
                    && turn.trace.as_ref().is_some_and(|r| r.ultra)
                {
                    format!(
                        "{} · Ultrafast",
                        super::models::model_label(model, &turn.effort, false)
                    )
                } else {
                    super::models::model_label(model, &turn.effort, turn.fast)
                },
            ))
        })
        .when(
            turn.fast_mode.is_some()
                && !local
                && !model.is_empty()
                && !fuzukue_v3::AgentRun::external(agents::turn_model(turn)),
            |row| {
                let automatic = turn.fast_mode == Some(fuzukue_v3::FastMode::Auto);
                let mut row = row;
                if !turn.fast {
                    row = row.child(div().text_color(rgb(MUTED)).child(tr!("v3-speed-normal")));
                }
                row.when(automatic, |r| {
                    r.child(div().text_color(rgb(MUTED)).child(tr!("v3-speed-auto")))
                })
            },
        )
        .when_some(agents::processors(turn), |row, models| {
            row.child(
                div()
                    .truncate()
                    .min_w_0()
                    .text_color(rgb(MUTED))
                    .child(models),
            )
        })
        .child(div().flex_1())
        .when(turn.input_tokens > 0 || turn.output_tokens > 0, |row| {
            row.child(div().text_color(rgb(MUTED)).text_size(px(12.)).child(tr!(
                "v3-agent-usage",
                input = turn.input_tokens,
                output = turn.output_tokens
            )))
        })
        .child(
            div()
                .text_color(rgb(if turn.phase.active() { GREEN } else { MUTED }))
                .child(status),
        )
        .when(!reply.is_empty(), |row| {
            row.child(
                Button::new(format!("copy-v3-reply-{}", turn.id))
                    .icon(Icon::default().data(include_bytes!("../../assets/icons/copy.svg")))
                    .tooltip(tr!("v3-copy-response"))
                    .accessibility_label(tr!("v3-copy-response"))
                    .small()
                    .ghost()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(reply.to_string()))
                    }),
            )
        })
}

// Older servers included a worker for every shell exit status.
pub(super) fn visible_tasks(turn: &Turn) -> impl DoubleEndedIterator<Item = (usize, &Worker)> {
    turn.tasks.iter().enumerate().filter(|(_, worker)| {
        !(worker.task.starts_with("Command · exit ") && worker.report.as_deref() == Some(""))
    })
}

pub(super) fn task(id: String, worker: &Worker, phase: Phase) -> Div {
    let (status, color) = if worker.failed {
        (tr!("v3-failed"), MUTED)
    } else if worker.report.is_some() {
        (tr!("v3-done"), GREEN)
    } else if phase == Phase::Failed {
        (tr!("v3-stop"), MUTED)
    } else if worker.started {
        (tr!("v3-working"), GREEN)
    } else {
        (tr!("v3-idle"), MUTED)
    };
    v_flex()
        .min_w_0()
        .gap(px(3.))
        .line_height(px(20.))
        .when(!worker.model.is_empty(), |item| {
            let model = crate::models::model_label(&worker.model, &worker.effort, worker.fast);
            item.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(GREEN))
                    .truncate()
                    .child(model),
            )
        })
        .child(
            h_flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w_0().whitespace_normal().child(
                        gpui_kit::base::text::TextView::plain(
                            format!("{id}-name"),
                            worker.task.clone(),
                        )
                        .min_w_0(),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(color))
                        .text_size(px(12.))
                        .child(status),
                ),
        )
        .when_some(
            worker.report.as_ref().filter(|s| !s.is_empty()),
            |v, text| {
                v.child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(MUTED))
                        .whitespace_normal()
                        .child(markup::message(format!("{id}-report"), text.clone(), false)),
                )
            },
        )
}
