//! Tool lifetimes are live display state. Keep them out of durable conversation
//! history, and discard them on every exit from the provider loop.
use super::{Server, Turn};
use crate::jobs::overview::Overview;
use fuzukue_server_protocol::WorkActivity;
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Mutex};

#[derive(Default)]
pub(crate) struct Activities(Mutex<HashMap<String, (i64, WorkActivity)>>);

impl Activities {
    pub(crate) fn current(&self, thread: &str, cursor: Option<i64>) -> Option<WorkActivity> {
        let entries = self.0.lock().unwrap();
        let (active, activity) = entries.get(thread)?;
        (*active == cursor?).then(|| activity.clone())
    }
}

pub(crate) struct Tracking<'a> {
    server: &'a Server,
    turn: &'a Turn,
    overview: Overview,
}

impl<'a> Tracking<'a> {
    pub(crate) fn new(server: &'a Server, turn: &'a Turn) -> Self {
        Self { server, turn, overview: Overview::default() }
    }

    pub(crate) fn observe(&mut self, method: &str, details: &Value) {
        let before = self.overview.current().cloned();
        self.overview.update_details(Some(method), details);
        if before.as_ref() != self.overview.current() {
            self.publish(self.overview.current());
        }
    }

    pub(super) fn claude(&mut self, frame: &Value) {
        for block in frame["message"]["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") => {
                    let Some(name) = block["name"].as_str() else { continue };
                    let name = name.strip_prefix("mcp__fuzukue_memory__").unwrap_or(name);
                    self.observe("claude/stream", &json!({"type":"tool_started","id":block["id"],"name":name}));
                }
                Some("tool_result") => {
                    self.observe("claude/stream", &json!({"type":"tool_completed","id":block["tool_use_id"]}));
                }
                _ => {}
            }
        }
    }

    fn publish(&self, activity: Option<&WorkActivity>) {
        let mut entries = self.server.desk.activity.0.lock().unwrap();
        if let Some(activity) = activity {
            entries.insert(self.turn.thread_id.clone(), (self.turn.cursor, activity.clone()));
        } else {
            entries.remove(&self.turn.thread_id);
        }
        drop(entries);
        self.server.activity_changed();
    }
}

impl Drop for Tracking<'_> {
    fn drop(&mut self) {
        if self.overview.current().is_some() {
            self.publish(None);
        }
    }
}
