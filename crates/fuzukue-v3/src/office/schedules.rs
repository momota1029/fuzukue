//! A desktop schedule repeats an explicitly approved reservation. Neither
//! trigger input nor a worker's response can supply a new prompt or tool grant.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    Interval {
        minutes: u32,
    },
    /// Server local time, 24-hour clock.
    Daily {
        hour: u8,
        minute: u8,
    },
    /// Monday = 1, Sunday = 7.
    Weekly {
        weekday: u8,
        hour: u8,
        minute: u8,
    },
    /// A file or a directory's direct entries in the approved workspace.
    Changed {
        path: String,
    },
    /// A single new reservation after another managed job succeeds.
    After {
        id: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleControl {
    Pause,
    Resume,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// Identity changes on deletion and re-creation, even for the same template.
    pub generation: String,
    /// Template job. There is at most one schedule per template.
    pub id: String,
    pub trigger: Trigger,
    pub limit: u32,
    pub issued: u32,
    pub paused: bool,
    /// Unix seconds. Zero for event triggers and inactive schedules.
    pub next_at: u64,
    pub last_job: String,
    pub detail: String,
}
