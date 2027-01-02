//! Server preference and explicit per-conversation speed controls.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FastMode {
    #[default]
    Auto,
    On,
    Off,
}

impl FastMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自動",
            Self::On => "Fast 固定",
            Self::Off => "通常固定",
        }
    }

    // Exact standalone messages only. Never interpret discussion of Fast,
    // quoted material, previous turns or delegated assignments as commands.
    pub fn command(message: &str) -> Option<Self> {
        let s = normalize(message);
        match s.as_str() {
            "/fast auto" | "fastを自動に戻して" | "fast を自動に戻して" | "自動に戻して" => {
                Some(Self::Auto)
            }
            "/fast on"
            | "ここから fast"
            | "ここからfast"
            | "ここからfastにして"
            | "ここから fast にして" => Some(Self::On),
            "/fast off" | "通常に戻して" | "通常速度に戻して" | "ここから通常" => {
                Some(Self::Off)
            }
            _ => None,
        }
    }

    pub fn once(message: &str) -> bool {
        matches!(
            normalize(message).as_str(),
            "/fast once"
                | "次の一回だけ fast"
                | "次の一回だけfast"
                | "次の1回だけfast"
                | "次の1回だけ fast"
        )
    }

    pub fn status(message: &str) -> bool {
        matches!(normalize(message).as_str(), "/fast" | "/fast status")
    }

    pub fn reset(message: &str) -> bool {
        normalize(message) == "/fast default"
    }

    pub fn control(message: &str) -> bool {
        Self::command(message).is_some()
            || Self::once(message)
            || Self::status(message)
            || Self::reset(message)
    }

    pub fn choose(self, auto: bool) -> bool {
        self == Self::On || self == Self::Auto && auto
    }
}

fn normalize(message: &str) -> String {
    message
        .trim()
        .trim_end_matches(['。', '.', '！', '!'])
        .trim_end()
        .to_ascii_lowercase()
}
