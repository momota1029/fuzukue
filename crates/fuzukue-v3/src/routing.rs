//! Version-independent routing settings, separate from literal CLI model IDs.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    #[default]
    Fixed,
    Auto,
    Astra,
    Sol,
    Luna,
    Terra,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Crew {
    #[default]
    Auto,
    Solo,
    Lead,
    Direct,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Improve {
    #[default]
    Off,
    Observe,
    Repair,
    Active,
    Astra,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pace {
    #[default]
    Balanced,
    Interactive,
    Save,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Routing {
    pub family: Family,
    pub effort: String,
    pub crew: Crew,
    pub improve: Improve,
    pub pace: Pace,
    pub quota: bool,
    pub adaptive: bool,
    pub ultrafast: bool,
}
impl Default for Routing {
    fn default() -> Self {
        Self {
            family: Family::Fixed,
            effort: String::new(),
            crew: Crew::Auto,
            improve: Improve::Off,
            pace: Pace::Balanced,
            quota: true,
            adaptive: true,
            ultrafast: false,
        }
    }
}

pub const LEVELS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
pub fn effort(value: &str) -> bool {
    LEVELS.contains(&value) || matches!(value, "ultra" | "persistent")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trace {
    pub task: String,
    pub rating: i8,
    pub reason: String,
    pub team: String,
    pub improve: Improve,
    pub ultra: bool,
    pub first_ms: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub checks: Vec<String>,
}
