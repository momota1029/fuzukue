use serde::{Deserialize, Serialize};

pub const MAX_PLAN_STEPS: usize = 16;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct DeskTasks {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<PlanStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activities: Vec<(DeskActivity, u8)>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlanStep {
    pub step: String,
    pub status: PlanStatus,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeskActivity {
    Command,
    Edit,
    Search,
}

/// Accept short labels from public plan steps, task titles and milestones only.
/// Omit path-like or multiline labels before they reach the activity display.
pub fn public_task_label(text: &str) -> Option<&str> {
    let text = text.trim_matches(' ');
    (!text.is_empty()
        && text.len() <= 320
        && text.chars().count() <= 100
        && !text.chars().any(|ch| {
            ch.is_control()
                || matches!(ch,
                    '/' | '\\' | '`' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        }))
    .then_some(text)
}
