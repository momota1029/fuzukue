//! A fold-out on the normal composer. No extra subscription, model or send mode.
use super::*;
use crate::work_pane::WorkSelection;
use gpui_kit::{base::StyledExt as _, component::Icon};
use unicode_segmentation::UnicodeSegmentation as _;

#[derive(Clone, PartialEq, Eq)]
enum Topic {
    Todo(i64),
    Job(String),
}

#[derive(Default)]
pub(super) struct Peek {
    selected: Option<Topic>,
}

struct Row {
    topic: Topic,
    title: String,
    detail: String,
    report: Option<usize>,
}

fn label(text: &str, limit: usize) -> String {
    let line = text.trim().lines().next().unwrap_or("");
    match line.grapheme_indices(true).nth(limit) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.into(),
    }
}

impl Row {
    fn quote(&self) -> String {
        format!("> {} · {}", self.title, self.detail)
    }
}

fn rows(
    locale: Locale,
    todos: &[serde_json::Value],
    jobs: &[serde_json::Value],
    t: &Transcript,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut linked = std::collections::HashSet::new();
    // Worker text is untrusted. Use only the first line of a typed report,
    // never the instruction, spec, activity log, attachments or evidence paths.
    let report = |id: &str| {
        let index = t.job_progress.get(id)?.outcome_row?;
        Some((index, label(&t.lines.get(index)?.text, 96)))
    };
    let worker = locale.text("break-worker");
    let titles: HashMap<_, _> = todos
        .iter()
        .filter_map(|t| Some((t["id"].as_i64()?, t["text"].as_str()?)))
        .collect();
    for job in jobs.iter().rev() {
        let Some(id) = job["id"].as_str() else {
            continue;
        };
        let mut title = None;
        for todo in job["todo_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_i64())
        {
            if let Some(&name) = titles.get(&todo) {
                linked.insert(todo);
                title.get_or_insert(name);
            }
        }
        let title = title.map_or_else(
            || locale.text("fuzukue-client-job").to_string(),
            |s| label(s, 52),
        );
        let status = locale.text(match job["state"].as_str() {
            Some("running") => "fuzukue-client-delegation-running",
            Some("queued") => "fuzukue-client-delegation-queued",
            Some("draft") => "fuzukue-client-delegation-draft",
            Some("approval" | "waiting" | "blocked") => "research-waiting",
            Some("completed") => "fuzukue-client-delegation-completed",
            Some("failed") => "fuzukue-client-delegation-failed",
            Some("cancelled") => "fuzukue-client-delegation-cancelled",
            _ => "research-unknown",
        });
        let mut detail = format!("{worker} · {status}");
        let mut source = None;
        if let Some((row, summary)) = report(id) {
            detail.push_str(&format!(" · {summary}"));
            source = Some(row);
        } else if let Some(message) = t
            .job_progress
            .get(id)
            .and_then(|p| p.reported_milestone.as_deref())
        {
            detail.push_str(&format!(" · {}", label(message, 96)));
        }
        rows.push(Row {
            topic: Topic::Job(id.into()),
            title,
            detail,
            report: source,
        });
    }
    // A completed job disappears from OpenWork. Keep its typed outcome
    // reachable in the same transcript, including while the draft has focus.
    let mut recent: Vec<_> = t
        .job_progress
        .iter()
        .filter_map(|(id, progress)| progress.outcome_row.map(|row| (row, id)))
        .collect();
    recent.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    for (_, id) in recent.into_iter().take(8) {
        if jobs.iter().any(|j| j["id"] == id.as_str()) {
            continue;
        }
        if let Some((row, summary)) = report(id) {
            rows.push(Row {
                topic: Topic::Job(id.clone()),
                title: locale.text("research-report").to_owned(),
                detail: summary,
                report: Some(row),
            });
        }
    }
    for todo in todos {
        let Some(id) = todo["id"].as_i64() else {
            continue;
        };
        if linked.contains(&id) {
            continue;
        }
        let status = locale.text(match todo["state"].as_str() {
            Some("doing") => "research-working",
            Some("done") => "research-complete",
            _ if todo["waiting"] == true => "research-waiting",
            _ => "break-todo",
        });
        rows.push(Row {
            topic: Topic::Todo(id),
            title: label(todo["text"].as_str().unwrap_or_default(), 52),
            detail: format!("TODO · {status}"),
            report: None,
        });
    }
    rows
}

impl Client {
    pub(super) fn progress_toggle(&self, thread: &str, cx: &Context<Self>) -> AnyElement {
        let shown = self.drafts[thread].progress.is_some();
        let thread = thread.to_owned();
        let label = self.locale.text("break-peek");
        touch_button("chat-break")
            .ghost()
            .flex_none()
            .icon(Icon::default().data(include_bytes!("../../assets/icons/break.svg")))
            .tooltip(label)
            .accessibility_label(label)
            .when(shown, |b| b.bg(cx.theme().muted))
            .on_click(cx.listener(move |this, _, w, cx| {
                if this.selected.as_ref() != Some(&thread) || w.has_marked_text(cx) {
                    return;
                }
                let draft = this.drafts.get_mut(&thread).unwrap();
                draft.progress = draft.progress.is_none().then(Peek::default);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn peek_at_job(&mut self, job: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.as_ref() else {
            return;
        };
        if w.has_marked_text(cx) || !self.work_jobs().iter().any(|j| j["id"] == job.as_str()) {
            return;
        }
        self.drafts.get_mut(id).unwrap().progress = Some(Peek {
            selected: Some(Topic::Job(job)),
        });
        self.select_right_area(None, cx);
        cx.notify();
    }

    fn quote_progress(&mut self, thread: &str, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.selected.as_deref() != Some(thread) || w.has_marked_text(cx) {
            return;
        }
        let draft = &self.drafts[thread];
        if draft.progress.is_none()
            || draft.post.is_some()
            || self.pending_answer(draft).is_some()
            || self.stream_error.is_some()
            || draft.action_pending
        {
            return;
        }
        draft.input.update(cx, |field, cx| {
            let end = field.value().len();
            let separator = if end == 0 || field.value().ends_with('\n') { "" } else { "\n" };
            field.set_selected_range(end..end, cx);
            field.insert(format!("{separator}{text}\n"), w, cx);
            field.focus(w, cx);
        });
    }

    pub(super) fn inline_progress(
        &self,
        thread: &str,
        peek: &Peek,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let accent: gpui_kit::Hsla = gpui_kit::rgb(if cx.theme().is_dark() {
            0xf4c69c
        } else {
            0x884522
        })
        .into();
        let panel = v_flex()
            .id("chat-progress-peek")
            .w_full()
            .min_w_0()
            .flex_none()
            .rounded_lg()
            .bg(accent.opacity(0.065))
            .px_2()
            .text_sm();
        let Some(t) = self
            .transcript
            .as_ref()
            .filter(|_| self.stream_error.is_none() && self.open_work.is_object())
        else {
            return panel
                .child(
                    div()
                        .py_2()
                        .text_color(muted)
                        .child(l.text("fuzukue-client-progress-unavailable")),
                )
                .into_any_element();
        };
        let items = rows(l, self.work_todos(), self.work_jobs(), t);
        let selected = peek
            .selected
            .as_ref()
            .and_then(|key| items.iter().find(|i| &i.topic == key))
            .or_else(|| items.first());
        let Some(row) = selected else {
            return panel
                .child(
                    div()
                        .py_2()
                        .whitespace_normal()
                        .text_color(accent)
                        .child(l.text("break-chat-empty")),
                )
                .into_any_element();
        };
        let selected = row.topic.clone();
        let choices: Vec<_> = items
            .iter()
            .map(|i| (i.topic.clone(), format!("{} · {}", i.title, i.detail)))
            .collect();
        let view = cx.weak_entity();
        let chat = thread.to_owned();
        let picker = touch_button("chat-peek-work")
            .ghost()
            .w_full()
            .min_w_0()
            .tooltip(row.title.clone())
            .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
            .child(Icon::new(IconName::ChevronDown))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                for (topic, title) in &choices {
                    let topic = topic.clone();
                    let title = title.clone();
                    let view = view.clone();
                    let chat = chat.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .py_2()
                                .max_w(px(290.))
                                .whitespace_normal()
                                .child(title.clone())
                        })
                        .checked(topic == selected)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |v, cx| {
                                if v.selected.as_ref() == Some(&chat) {
                                    if let Some(peek) =
                                        v.drafts.get_mut(&chat).and_then(|d| d.progress.as_mut())
                                    {
                                        peek.selected = Some(topic.clone());
                                        cx.notify();
                                    }
                                }
                            });
                        }),
                    );
                }
                menu
            });
        let draft = &self.drafts[thread];
        let quote = row.quote();
        let topic = row.topic.clone();
        let chat = thread.to_owned();
        let details_label = l.text(if row.report.is_some() {
            "break-evidence"
        } else {
            "break-more"
        });
        let details = touch_button("chat-peek-details")
            .ghost()
            .icon(Icon::default().data(include_bytes!("../../assets/icons/file-text.svg")))
            .tooltip(details_label)
            .accessibility_label(details_label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.selected.as_ref() != Some(&chat) {
                    return;
                }
                let selection = if let Topic::Job(id) = &topic {
                    if let Some(index) = this
                        .transcript
                        .as_ref()
                        .and_then(|t| t.job_progress.get(id))
                        .and_then(|p| p.outcome_row)
                    {
                        this.scroll.scroll_to(gpui_kit::ListOffset {
                            item_ix: index,
                            offset_in_item: px(0.),
                        });
                        cx.notify();
                        return;
                    }
                    Some(WorkSelection::Jobs {
                        ids: vec![id.clone()],
                        todo_spec: None,
                    })
                } else {
                    None
                };
                this.show_work(selection, cx);
            }));
        let chat = thread.to_owned();
        let quote_button = touch_button("chat-peek-quote")
            .ghost()
            .label(l.text("break-quote"))
            .tooltip(l.text("break-quote-tip"))
            .disabled(
                draft.post.is_some()
                    || draft.action_pending
                    || self.pending_answer(draft).is_some()
                    || draft.input.read(cx).value().contains(quote.as_str()),
            )
            .on_click(cx.listener(move |this, _, w, cx| this.quote_progress(&chat, &quote, w, cx)));
        panel
            .child(
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_semibold()
                            .text_color(accent)
                            .child(l.text("break-title")),
                    )
                    .child(div().flex_1().min_w_0().overflow_hidden().child(picker))
                    .child(details),
            )
            .child(
                div()
                    .id("chat-peek-change")
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(row.detail.clone()),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!(
                                "{} {}",
                                l.text("break-to"),
                                self.research_destination(thread)
                            )),
                    )
                    .child(quote_button),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::{WorkerEvidence, WorkerReport};
    use serde_json::json;

    #[test]
    fn a_live_report_is_separate_from_a_frozen_quote_and_its_evidence() {
        let l = Locale::supported("en").unwrap();
        let mut transcript = Transcript::default();
        let job = json!({"id":"j","state":"running","todo_ids":[42],"text":"private instruction"});
        let todo = json!({"id":42,"state":"doing","text":"Yulang lookup","spec":"private spec"});
        let event = |cursor, report| Event {
            cursor,
            body: EventBody::Progress {
                text: "private activity".into(),
                worker_report: Some(report),
            },
        };
        transcript.apply(event(
            1,
            WorkerReport::Milestone {
                job_id: "j".into(),
                event_id: "e1".into(),
                message: "Checking scopes\nprivate log".into(),
                step: None,
                total: None,
            },
        ));
        let active = rows(l, &[todo], &[job], &transcript);
        assert_eq!(active.len(), 1);
        let copy = active[0].quote();
        assert_eq!(copy, "> Yulang lookup · Worker · Running · Checking scopes");
        transcript.apply(event(
            2,
            WorkerReport::Outcome {
                job_id: "j".into(),
                outcome: "succeeded".into(),
                summary: "Scopes verified".into(),
                reason: None,
                evidence: vec![WorkerEvidence {
                    kind: "file".into(),
                    id: "private path".into(),
                }],
            },
        ));
        let finished = rows(l, &[], &[], &transcript);
        let row = finished[0].report.unwrap();
        assert!(transcript.report_evidence[&row].labels[0].contains("private path"));
        assert!(finished[0].quote().contains("Scopes verified"));
        assert!(!finished[0].quote().contains("private"));
        assert!(copy.ends_with("Checking scopes"));
        assert!(rows(l, &[], &[], &Transcript::default()).is_empty());
    }

    #[test]
    fn raw_tool_activity_is_never_quoted_as_a_milestone() {
        let l = Locale::supported("en").unwrap();
        let mut t = Transcript::default();
        t.job_progress.entry("j".into()).or_default().milestone(
            Some("private tool".into()),
            None,
            None,
        );
        let entries = rows(
            l,
            &[],
            &[json!({"id":"j","state":"queued","text":"private instruction"})],
            &t,
        );
        assert!(!entries[0].quote().contains("private"));
    }
}
