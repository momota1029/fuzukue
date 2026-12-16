use super::{missing_helper, McpApproval};
use anyhow::Result;
use fuzukue_server_protocol::turn_tasks::{
    public_task_label, DeskActivity, DeskTasks, PlanStep, MAX_PLAN_STEPS,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

const MAX_ACTIVE_ITEMS: usize = 32;

fn activity(item_type: &Value) -> Option<DeskActivity> {
    Some(match item_type.as_str()? {
        "commandExecution" => DeskActivity::Command,
        "fileChange" => DeskActivity::Edit,
        "webSearch" => DeskActivity::Search,
        _ => return None,
    })
}

/// Project progress before it enters the per-turn queue. Other public messages
/// below still serve the existing reply, steering, compaction and memory routes.
pub(super) fn public_frame(method: &str, params: &Value) -> Option<Value> {
    let thread = params["threadId"].as_str()?;
    if matches!(method, "turn/started" | "turn/completed") {
        return Some(json!({"method":method, "params":{
            "threadId":thread, "turn":turn_identity(&params["turn"]),
        }}));
    }
    let turn = params["turnId"].as_str()?;
    let item = &params["item"];
    let details = match method {
        "item/completed"
            if matches!(
                item["type"].as_str(),
                Some("commandExecution" | "fileChange" | "mcpToolCall" | "dynamicToolCall")
            ) && missing_helper(&item["error"]) =>
        {
            return Some(json!({"method":"error", "params":{
                "threadId":thread, "turnId":turn,
                "error":{"message":"codex-code-mode-host ENOENT"},
            }}));
        }
        "turn/plan/updated" => {
            let plan: Vec<_> = params["plan"]
                .as_array()?
                .iter()
                .take(MAX_PLAN_STEPS)
                .filter_map(|entry| {
                    Some(PlanStep {
                        step: public_task_label(entry["step"].as_str()?)?.to_owned(),
                        status: serde_json::from_value(entry["status"].clone()).ok()?,
                    })
                })
                .collect();
            json!({"plan":plan})
        }
        "item/completed" if item["type"] == "userMessage" => {
            json!({"item":{"type":"userMessage", "clientId":item["clientId"]}})
        }
        "item/completed" if item["type"] == "agentMessage" => {
            json!({"item":{"type":"agentMessage", "id":item["id"], "text":item["text"], "phase":item["phase"]}})
        }
        "item/completed" if item["type"] == "contextCompaction" => {
            json!({"item":{"type":"contextCompaction"}})
        }
        "item/completed"
            if item["type"] == "mcpToolCall" && item["server"] == super::super::memory::NAME =>
        {
            json!({"item":{"id":item["id"], "type":"mcpToolCall", "server":item["server"], "tool":item["tool"]}})
        }
        // Only the identity and lifecycle reach the desk. Tool arguments and
        // output remain behind the existing app-server trust boundary.
        "item/started" | "item/completed"
            if matches!(item["type"].as_str(), Some("mcpToolCall" | "dynamicToolCall")) => {
            let Some(id) = item["id"].as_str().filter(|id| !id.is_empty() && id.len() <= 128) else {
                return Some(json!({"method":"error", "params":{
                    "threadId":thread, "turnId":turn,
                    "error":{"message":"Untrackable Codex tool lifecycle"},
                }}));
            };
            json!({"item":{"id":id,"type":item["type"]}})
        }
        "item/started" | "item/completed" if activity(&item["type"]).is_some() => {
            let Some(id) = item["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 128) else {
                return Some(json!({"method":"error", "params":{
                    "threadId":thread, "turnId":turn,
                    "error":{"message":"Untrackable Codex tool lifecycle"},
                }}));
            };
            json!({"item":{"id":id, "type":item["type"]}})
        }
        _ => return None,
    };
    let mut details = details;
    details["threadId"] = thread.into();
    details["turnId"] = turn.into();
    Some(json!({"method":method, "params":details}))
}

pub(super) fn turn_identity(turn: &Value) -> Value {
    json!({"id":turn["id"], "status":turn["status"]})
}

pub(super) struct Progress<'a> {
    approval: &'a McpApproval<'a>,
    tasks: DeskTasks,
    active: HashMap<String, DeskActivity>,
}

impl<'a> Progress<'a> {
    pub(super) fn new(approval: &'a McpApproval<'a>) -> Self {
        Self {
            approval,
            tasks: DeskTasks::default(),
            active: HashMap::new(),
        }
    }

    pub(super) fn observe(&mut self, frame: &Value) -> Result<()> {
        let params = &frame["params"];
        let item = &params["item"];
        match frame["method"].as_str() {
            Some("turn/plan/updated") => {
                let Ok(plan) = serde_json::from_value::<Vec<PlanStep>>(params["plan"].clone())
                else {
                    return Ok(());
                };
                if self.tasks.plan == plan {
                    return Ok(());
                }
                self.tasks.plan = plan;
            }
            Some("item/started" | "item/completed") => {
                let (Some(id), Some(kind)) = (item["id"].as_str(), activity(&item["type"])) else {
                    return Ok(());
                };
                if frame["method"] == "item/started" {
                    if self.active.len() >= MAX_ACTIVE_ITEMS || self.active.contains_key(id) {
                        return Ok(());
                    }
                    self.active.insert(id.to_owned(), kind);
                } else if self.active.remove(id).is_none() {
                    return Ok(());
                }
                let mut counts = BTreeMap::new();
                for kind in self.active.values() {
                    *counts.entry(*kind).or_insert(0) += 1;
                }
                self.tasks.activities = counts.into_iter().collect();
            }
            _ => return Ok(()),
        }
        if self
            .approval
            .server
            .store
            .publish_desk_tasks(self.approval.turn, &self.tasks)?
        {
            self.approval.server.announce_work();
        }
        Ok(())
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        if self
            .approval
            .server
            .store
            .clear_desk_tasks(self.approval.turn)
        {
            self.approval.server.announce_work();
        }
    }
}
