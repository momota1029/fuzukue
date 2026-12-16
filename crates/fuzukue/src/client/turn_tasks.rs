use super::transcript::Transcript;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    turn_tasks::{public_task_label, DeskActivity, DeskTasks, PlanStatus},
    PromptKind,
};
use gpui_kit::{
    component::{h_flex, v_flex},
    div,
    prelude::*,
    px, Div, Hsla, Stateful,
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum State {
    Approval,
    Running,
    Paused,
    Pending,
    Completed,
}

impl State {
    fn label(self, locale: Locale) -> &'static str {
        locale.text(match self {
            Self::Approval => "turn-tasks-approval",
            Self::Running => "turn-tasks-running",
            Self::Paused => "turn-tasks-paused",
            Self::Pending => "turn-tasks-pending",
            Self::Completed => "turn-tasks-completed",
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Row {
    title: String,
    state: State,
}

fn matching_request(transcript: &Transcript, desk: &Value) -> bool {
    let request = desk["request_id"].as_str();
    match transcript.turn_request.as_deref() {
        Some(expected) => request == Some(expected),
        None => request.is_some_and(|id| id.starts_with("worker:")),
    }
}

pub(super) fn rows(transcript: &Transcript, work: &Value, locale: Locale) -> Vec<Row> {
    let Some((cursor, _)) = transcript.thinking_since() else {
        return Vec::new();
    };
    let desk = &work["desk"];
    if desk["cursor"].as_u64() != Some(cursor)
        || desk["cancelling"] == true
        || (!desk["tasks"].is_null() && !matching_request(transcript, desk))
    {
        return Vec::new();
    }
    let mut rows = Vec::new();
    let approval = transcript
        .pending
        .as_ref()
        .is_some_and(|p| p.kind == PromptKind::Approval);
    if approval {
        rows.push(Row {
            title: locale.text("turn-tasks-desk").into(),
            state: State::Approval,
        });
    }
    let tasks: DeskTasks = serde_json::from_value(desk["tasks"].clone()).unwrap_or_default();
    for step in tasks.plan {
        let Some(title) = public_task_label(&step.step) else {
            continue;
        };
        let state = match step.status {
            PlanStatus::InProgress if transcript.pending.is_some() => State::Paused,
            PlanStatus::InProgress => State::Running,
            PlanStatus::Pending => State::Pending,
            PlanStatus::Completed => State::Completed,
        };
        let row = Row {
            title: title.into(),
            state,
        };
        if !rows.contains(&row) {
            rows.push(row);
        }
    }
    if transcript.pending.is_none() {
        for (kind, count) in tasks.activities {
            let key = match kind {
                DeskActivity::Command => "turn-tasks-command",
                DeskActivity::Edit => "turn-tasks-edit",
                DeskActivity::Search => "turn-tasks-search",
            };
            let title = locale.text(key);
            let title = if count > 1 {
                format!("{title} ×{count}")
            } else {
                title.into()
            };
            rows.push(Row {
                title,
                state: State::Running,
            });
        }
    }
    let worker = |id: &str, task_title: Option<&str>, state: State| {
        let job = transcript.job_progress.get(id);
        let title = job
            .and_then(|job| job.title.as_deref())
            .and_then(public_task_label)
            .or_else(|| task_title.and_then(public_task_label))
            .unwrap_or_else(|| locale.text("turn-tasks-worker"));
        let milestone = job.and_then(|job| job.public_milestone.as_deref());
        let title = match milestone.filter(|m| *m != title) {
            Some(milestone) => format!("{title} · {milestone}"),
            None => title.into(),
        };
        Row { title, state }
    };
    for job in work["jobs"].as_array().into_iter().flatten() {
        let (Some(id), Some(state)) = (job["id"].as_str(), job["state"].as_str()) else {
            continue;
        };
        let state = match state {
            "queued" => State::Pending,
            "running" => State::Running,
            "approval" => State::Approval,
            _ => continue,
        };
        rows.push(worker(id, job["task_title"].as_str(), state));
    }
    rows.extend(
        transcript
            .completed_workers
            .iter()
            .map(|id| worker(id, None, State::Completed)),
    );
    rows.sort_by_key(|row| row.state);
    rows
}

pub(super) fn render(rows: Vec<Row>, locale: Locale, muted: Hsla) -> Option<Stateful<Div>> {
    if rows.is_empty() {
        return None;
    }
    Some(
        v_flex()
            .id("turn-tasks")
            .overflow_y_scroll()
            .flex_none()
            .w_full()
            .min_w_0()
            .max_h(px(108.))
            .text_sm()
            .pb_1()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                h_flex()
                    .id(format!("turn-task-{index}"))
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().child(row.title))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(muted)
                            .child(row.state.label(locale)),
                    )
            })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::{Event, EventBody, Steering, WorkerReport};
    use serde_json::json;

    fn post(cursor: u64, request: &str, steering: Option<Steering>) -> Event {
        Event {
            cursor,
            body: EventBody::UserMessage {
                text: "Synthetic prompt".into(),
                client_request_id: request.into(),
                attachments: vec![],
                regenerates: None,
                steering,
            },
        }
    }

    #[test]
    fn concurrent_desk_and_worker_tasks_stay_visible_while_steering() {
        let mut t = Transcript::default();
        t.apply(post(1, "original", None));
        t.apply(Event {
            cursor: 2,
            body: EventBody::WorkerStatus {
                job_id: "review".into(),
                workspace: "synthetic".into(),
                status: "running".into(),
                title: Some("Review examples".into()),
                model: None,
            },
        });
        t.apply(Event {
            cursor: 3,
            body: EventBody::Progress {
                text: "PRIVATE REPORT TEXT".into(),
                worker_report: Some(WorkerReport::Milestone {
                    job_id: "review".into(),
                    message: "Checked examples".into(),
                    step: Some(1),
                    total: Some(2),
                    event_id: "report".into(),
                }),
            },
        });
        let mut work = json!({
            "desk":{"cursor":1, "request_id":"original", "tasks":{
                "plan":[{"step":"Draft changes", "status":"inProgress"},
                        {"step":"Read notes", "status":"completed"},
                        {"step":"Verify changes", "status":"pending"}],
                "activities":[["search", 1]]
            }},
            "jobs":[{"id":"review","state":"approval","text":"PRIVATE INSTRUCTION"}],
        });
        let expected = rows(&t, &work, Locale::supported("en").unwrap());
        assert_eq!(
            expected
                .iter()
                .map(|r| (r.title.as_str(), r.state))
                .collect::<Vec<_>>(),
            [
                ("Review examples · Checked examples", State::Approval),
                ("Draft changes", State::Running),
                ("Search the web", State::Running),
                ("Verify changes", State::Pending),
                ("Read notes", State::Completed),
            ]
        );
        t.apply(post(
            4,
            "correction",
            Some(Steering {
                turn_cursor: 1,
                confirmed: true,
            }),
        ));
        assert_eq!(rows(&t, &work, Locale::supported("en").unwrap()), expected);
        assert!(matches!(
            t.stop_request("thread"),
            Some(fuzukue_server_protocol::Request::Cancel {
                expected_cursor: Some(1),
                ..
            })
        ));
        work["desk"]["cancelling"] = true.into();
        assert!(rows(&t, &work, Locale::supported("en").unwrap()).is_empty());
        work["desk"]["cancelling"] = false.into();
        t.apply(Event {
            cursor: 5,
            body: EventBody::WorkerStatus {
                job_id: "review".into(),
                workspace: "synthetic".into(),
                status: "completed".into(),
                title: None,
                model: None,
            },
        });
        work["jobs"] = json!([]);
        assert_eq!(
            rows(&t, &work, Locale::supported("en").unwrap())
                .last()
                .unwrap()
                .state,
            State::Completed
        );
        t.apply(Event {
            cursor: 6,
            body: EventBody::TurnFinished {
                outcome: "completed".into(),
            },
        });
        assert!(rows(&t, &work, Locale::supported("en").unwrap()).is_empty());
        t.apply(post(7, "next", None));
        assert!(rows(&t, &work, Locale::supported("en").unwrap()).is_empty());
    }

    #[test]
    fn progress_requires_the_request_and_uses_only_public_labels() {
        let mut t = Transcript::default();
        t.apply(post(3, "current", None));
        let mut work = json!({"desk":{"cursor":3,"request_id":"other","tasks":{
            "activities":[["command",2]],
            "plan":[{"step":"C:\\Private\\note.txt","status":"inProgress"},
                    {"step":"Check examples","status":"inProgress"}]
        }}});
        assert!(rows(&t, &work, Locale::JAPANESE).is_empty());
        work["desk"]["request_id"] = "current".into();
        let rows_ja = rows(&t, &work, Locale::JAPANESE);
        assert_eq!(rows_ja.len(), 2);
        assert_eq!(rows_ja[1].title, "コマンドを実行 ×2");
        assert_eq!(rows_ja[1].state.label(Locale::JAPANESE), "作業中");
        work["jobs"] =
            json!([{"id":"earlier-worker","state":"queued","task_title":"Check references"}]);
        assert_eq!(
            rows(&t, &work, Locale::JAPANESE).last().unwrap().title,
            "Check references"
        );
        work["jobs"] = json!([]);

        t.apply(Event {
            cursor: 4,
            body: EventBody::Approval {
                prompt_id: "approval".into(),
                text: "PRIVATE APPROVAL PAYLOAD".into(),
            },
        });
        let paused = rows(&t, &work, Locale::supported("en").unwrap());
        assert_eq!(
            paused
                .iter()
                .map(|r| (r.title.as_str(), r.state))
                .collect::<Vec<_>>(),
            [
                ("Reply", State::Approval),
                ("Check examples", State::Paused)
            ]
        );
    }
}
