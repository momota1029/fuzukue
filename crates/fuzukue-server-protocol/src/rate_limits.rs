//! Subscription headroom shared by the native adapters, desk, and client.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::ConversationBackend;

/// Below this level the client warns and automatic routing conserves quota.
pub const WARNING_PERCENT: u8 = 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimits {
    pub provider: ConversationBackend,
    pub windows: Vec<RateLimitWindow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitWindow {
    pub name: String,
    pub minutes: Option<u32>,
    pub scope: Option<String>,
    pub remaining_percent: u8,
    /// Unix seconds.
    pub resets_at: i64,
    /// Unix seconds.
    pub observed_at: i64,
}

impl RateLimits {
    pub fn current(&self, now: i64) -> impl Iterator<Item = &RateLimitWindow> {
        self.windows
            .iter()
            .filter(move |window| window.resets_at > now)
    }

    pub fn tightest(&self, now: i64) -> Option<&RateLimitWindow> {
        self.current(now)
            .min_by_key(|window| window.remaining_percent)
    }

    /// Providers can report just one of their windows in an update.
    pub fn merge(&mut self, update: Self) {
        debug_assert_eq!(self.provider, update.provider);
        for window in update.windows {
            let previous = self.windows.iter_mut().find(|previous| {
                previous.name == window.name
                    && previous.minutes == window.minutes
                    && previous.scope == window.scope
            });
            if let Some(previous) = previous {
                if window.observed_at >= previous.observed_at {
                    *previous = window;
                }
            } else {
                self.windows.push(window);
            }
        }
    }

    pub fn claude_event(frame: &Value, observed_at: i64) -> Self {
        let mut limits = Self::empty(ConversationBackend::Claude);
        if frame["type"] != "rate_limit_event" {
            return limits;
        }
        let info = &frame["rate_limit_info"];
        if let Some(windows) = info["unifiedWindows"].as_object() {
            for (name, window) in windows {
                limits.add_claude_event_window(name, window, observed_at);
            }
        }
        if let Some(name) = info["rateLimitType"].as_str() {
            limits.add_claude_event_window(name, info, observed_at);
        }
        limits
    }

    fn add_claude_event_window(&mut self, name: &str, window: &Value, observed_at: i64) {
        let used = if window["status"] == "rejected" {
            Some(100.0)
        } else {
            window["utilization"]
                .as_f64()
                .map(|fraction| fraction * 100.0)
        };
        self.add(
            name,
            claude_minutes(name),
            None,
            used,
            timestamp(&window["resetsAt"]),
            observed_at,
        );
    }

    pub fn claude_cache(cache: &Value) -> Self {
        let mut limits = Self::empty(ConversationBackend::Claude);
        if let Some(observed_at) = cache["fetchedAtMs"].as_i64().map(|ms| ms / 1000) {
            let utilization = &cache["utilization"];
            for (name, window) in utilization.as_object().into_iter().flatten() {
                if claude_minutes(name).is_some() {
                    limits.add(
                        name,
                        claude_minutes(name),
                        None,
                        window["utilization"].as_f64(),
                        timestamp(&window["resets_at"]),
                        observed_at,
                    );
                }
            }
            for window in utilization["limits"].as_array().into_iter().flatten() {
                let Some(scope) = window["scope"]["model"]["display_name"].as_str() else {
                    continue;
                };
                if window["kind"] == "weekly_scoped" {
                    limits.add(
                        "seven_day",
                        Some(10080),
                        Some(scope),
                        window["percent"].as_f64(),
                        timestamp(&window["resets_at"]),
                        observed_at,
                    );
                }
            }
        } else if let Some(observed_at) = timestamp(&cache["captured_at"]) {
            for name in ["five_hour", "seven_day"] {
                let window = &cache[name];
                limits.add(
                    name,
                    claude_minutes(name),
                    None,
                    window["used_percentage"].as_f64(),
                    timestamp(&window["resets_at"]),
                    observed_at,
                );
            }
        }
        limits
    }

    pub fn codex_account(frame: &Value, observed_at: i64) -> Self {
        let mut limits = Self::empty(ConversationBackend::Codex);
        let snapshots = match frame["method"].as_str() {
            Some("account/rateLimits/updated") => &frame["params"],
            None => frame,
            _ => return limits,
        };
        limits.add_codex_snapshot(&snapshots["rateLimits"], observed_at, None);
        for (name, snapshot) in snapshots["rateLimitsByLimitId"]
            .as_object()
            .into_iter()
            .flatten()
        {
            limits.add_codex_snapshot(snapshot, observed_at, Some(name));
        }
        limits
    }

    pub fn codex_session(frame: &Value) -> Self {
        let mut limits = Self::empty(ConversationBackend::Codex);
        if frame["type"] == "event_msg" && frame["payload"]["type"] == "token_count" {
            if let Some(observed_at) = timestamp(&frame["timestamp"]) {
                limits.add_codex_snapshot(&frame["payload"]["rate_limits"], observed_at, None);
            }
        }
        limits
    }

    fn add_codex_snapshot(&mut self, snapshot: &Value, observed_at: i64, id: Option<&str>) {
        let id = id
            .or_else(|| snapshot["limitId"].as_str())
            .or_else(|| snapshot["limit_id"].as_str());
        let scope = id.filter(|id| *id != "codex").map(|id| {
            snapshot["limitName"]
                .as_str()
                .or_else(|| snapshot["limit_name"].as_str())
                .unwrap_or(id)
        });
        for key in ["primary", "secondary"] {
            let window = &snapshot[key];
            let minutes = window["windowDurationMins"]
                .as_u64()
                .or_else(|| window["window_minutes"].as_u64())
                .and_then(|minutes| u32::try_from(minutes).ok())
                .filter(|&minutes| minutes != 0);
            let name = match minutes {
                Some(300) => "five_hour",
                Some(10080) => "seven_day",
                Some(_) => "duration",
                None => key,
            };
            self.add(
                name,
                minutes,
                scope,
                window["usedPercent"]
                    .as_f64()
                    .or_else(|| window["used_percent"].as_f64()),
                timestamp(&window["resetsAt"]).or_else(|| timestamp(&window["resets_at"])),
                observed_at,
            );
        }
    }

    pub fn empty(provider: ConversationBackend) -> Self {
        Self {
            provider,
            windows: Vec::new(),
        }
    }

    fn add(
        &mut self,
        name: &str,
        minutes: Option<u32>,
        scope: Option<&str>,
        used_percent: Option<f64>,
        resets_at: Option<i64>,
        observed_at: i64,
    ) {
        let (Some(used), Some(resets_at)) = (used_percent, resets_at) else {
            return;
        };
        if !used.is_finite() || used < 0.0 || observed_at <= 0 || resets_at <= observed_at {
            return;
        }
        let scope = scope.filter(|scope| !scope.is_empty()).map(short_label);
        let window = RateLimitWindow {
            name: short_label(name),
            minutes,
            scope,
            remaining_percent: (100.0 - used).clamp(0.0, 100.0).floor() as u8,
            resets_at,
            observed_at,
        };
        if !self.windows.contains(&window) {
            self.windows.push(window);
        }
    }
}

fn short_label(label: &str) -> String {
    label
        .chars()
        .filter(|ch| !ch.is_control())
        .take(64)
        .collect()
}

fn claude_minutes(name: &str) -> Option<u32> {
    match name {
        "five_hour" => Some(300),
        "seven_day" => Some(10080),
        name if name.starts_with("seven_day_") => Some(10080),
        _ => None,
    }
}

fn timestamp(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        chrono::DateTime::parse_from_rfc3339(value.as_str()?)
            .ok()
            .map(|date| date.timestamp())
    })
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}
