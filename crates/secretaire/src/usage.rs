//! エージェントの使用量（レート制限の枠）を集め、休むかどうかを決める。
//! cards/design/usage-awareness

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use fuzukue_proto::{AgentBackend, BackendUsageStatus, ServerEvent, UsageIssue, UsagePace, UsagePeriod, UsageWindow};
use fuzukue_view::usage::outlook;
use serde_json::Value;

use crate::hub::Hub;

pub(crate) mod pacing;

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn window_name(key: &str, minutes: Option<i64>) -> String {
    match (key, minutes) {
        ("five_hour", _) | (_, Some(300)) => UsagePeriod::FiveHours.wire_name().into(),
        ("seven_day", _) | (_, Some(10080)) => UsagePeriod::SevenDays.wire_name().into(),
        (_, Some(m)) if m % 1440 == 0 => format!("{}日", m / 1440),
        (_, Some(m)) if m % 60 == 0 => format!("{}時間", m / 60),
        (k, _) => k.into(),
    }
}

const HISTORY_SEC: i64 = 30 * 60;
const MIN_SAMPLE_SPAN_SEC: i64 = 5 * 60;
const MIN_CONSUMPTION: f64 = 0.01;
const SOON_RESET_SECS: i64 = 30 * 60;
const RUNWAY_MARGIN_SECS: i64 = 5 * 60;

struct UsageEntry {
    window: UsageWindow,
    // A drain snapshot preserves pause deadlines until a provider reports again.
    restored: bool,
    samples: VecDeque<(i64, f32)>,
    threshold_checks: Vec<ThresholdCheck>,
    /// When the window was last projected to run out before its reset.
    tight_at: Option<i64>,
}

struct ThresholdCheck {
    threshold: f32,
    paused: bool,
}

pub(crate) struct UsagePause {
    pub(crate) resets_at: Option<i64>,
    agent: String,
    name: String,
    used: f32,
    restored: bool,
}

impl UsageEntry {
    fn record(&mut self, mut window: UsageWindow, at: i64, measured: bool) {
        window.recent_pace = None;
        let same_reset = self.window.resets_at == window.resets_at;
        if self.restored || !same_reset {
            self.threshold_checks.clear();
            self.tight_at = None;
        }
        self.restored = false;
        self.window = window;
        self.record_sample(at, same_reset, measured);
        // Latch the first failing reading even if several updates reach a watcher together.
        if !self.threshold_checks.is_empty() && !self.has_runway(at) {
            for check in &mut self.threshold_checks {
                check.paused |= self.window.rejected || self.window.used >= check.threshold;
            }
        }
    }

    fn record_sample(&mut self, at: i64, same_reset: bool, measured: bool) {
        if !measured || self.window.resets_at.is_none_or(|reset| reset <= at)
            || self.window.rejected || !self.window.used.is_finite() || self.window.used < 0.0
        {
            self.samples.clear();
            return;
        }
        let used = self.window.used.min(1.0);

        // A reset, a break in observations, or a falling counter starts a new series.
        if !same_reset || self.samples.back().is_some_and(|&(last_at, last_used)| {
            !(0..=UsagePace::MAX_AGE_SECS).contains(&(at - last_at)) || used < last_used
        }) {
            self.samples.clear();
        }
        while self.samples.front().is_some_and(|&(first_at, _)| at - first_at > HISTORY_SEC) {
            self.samples.pop_front();
        }
        // Keep the latest reading in each minute so bursts cannot crowd out older readings.
        if self.samples.back().is_some_and(|&(last_at, _)| last_at / 60 == at / 60) {
            self.samples.pop_back();
        }
        self.samples.push_back((at, used));
    }

    fn recent_pace(&self, now: i64) -> Option<UsagePace> {
        let &(first_at, first_used) = self.samples.front()?;
        let &(_, last_used) = self.samples.back()?;
        let consumed = f64::from(last_used) - f64::from(first_used);
        if consumed < MIN_CONSUMPTION {
            return None;
        }

        // Require observed consumption in at least two intervals, rather than a lone jump.
        let mut increases = self.samples.iter().zip(self.samples.iter().skip(1))
            .filter(|(before, after)| after.1 > before.1)
            .rev();
        let observed_at = increases.next()?.1.0;
        let span = observed_at - first_at;
        if increases.next().is_none() || span < MIN_SAMPLE_SPAN_SEC
            || !(0..=UsagePace::MAX_AGE_SECS).contains(&now.saturating_sub(observed_at))
        {
            return None;
        }
        Some(UsagePace {
            observed_at,
            used_per_hour: consumed * 3600.0 / span as f64,
        })
    }

    fn has_runway(&self, now: i64) -> bool {
        if self.window.rejected || self.window.used >= 1.0 {
            return false;
        }
        self.window.resets_at.is_some_and(|reset| {
            let seconds = reset.saturating_sub(now);
            (1..=SOON_RESET_SECS).contains(&seconds) && self.recent_pace(now)
                .and_then(|pace| pace.runway_seconds(self.window.used, now))
                .is_some_and(|runway| runway >= (seconds + RUNWAY_MARGIN_SECS) as f64)
        })
    }

    fn should_pause(&mut self, now: i64, threshold: f32, allow_projection: bool) -> bool {
        if self.window.resets_at.is_some_and(|reset| reset <= now) {
            return false;
        }
        if !(self.window.rejected || self.window.used >= threshold) {
            return false;
        }
        let check = self.threshold_checks.iter()
            .position(|check| check.threshold.to_bits() == threshold.to_bits());
        if check.is_some_and(|index| self.threshold_checks[index].paused) {
            return true;
        }
        let paused = !allow_projection || !self.has_runway(now);
        // A pause stays in effect for this reset, even if a later projection improves.
        if self.window.resets_at.is_some() {
            if let Some(index) = check {
                self.threshold_checks[index].paused = paused;
            } else {
                self.threshold_checks.push(ThresholdCheck { threshold, paused });
            }
        }
        paused
    }
}

type Windows = BTreeMap<(String, String), UsageEntry>;

struct Access {
    present: bool,
    issue: Option<UsageIssue>,
}

impl Access {
    fn detect(backend: AgentBackend) -> Self {
        // Unit and integration tests must establish availability with fixtures.
        let present = if cfg!(test) {
            false
        } else {
            let path = std::env::var_os("PATH");
            let dirs = path.as_deref().into_iter().flat_map(std::env::split_paths).collect::<Vec<_>>();
            crate::app_help::executable(&dirs, backend.usage_key()).is_some()
        };
        Self { present, issue: None }
    }

    fn issue(&self) -> Option<UsageIssue> {
        self.issue.or((!self.present).then_some(UsageIssue::CliMissing))
    }
}

pub(crate) fn login_required(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    ["not logged in", "not signed in", "not authenticated", "login required", "requires login",
        "please log in", "please login", "authentication required", "requires authentication",
        "authentication_failed", "401 unauthorized", "401: unauthorized", "status code: 401"]
        .iter().any(|phrase| message.contains(phrase))
}

/// One Codex account per server. Every workspace observes the same samples and pacing latches.
pub(crate) struct CodexUsage {
    windows: Mutex<Windows>,
    access: Mutex<Access>,
    subscribers: Mutex<Vec<Weak<Usage>>>,
}

impl Default for CodexUsage {
    fn default() -> Self {
        Self {
            windows: Default::default(),
            access: Mutex::new(Access::detect(AgentBackend::Codex)),
            subscribers: Default::default(),
        }
    }
}

impl CodexUsage {
    fn publish(&self) {
        self.subscribers.lock().unwrap().retain(|weak| {
            let Some(usage) = weak.upgrade() else { return false };
            usage.publish();
            true
        });
    }
}

pub struct Usage {
    windows: Mutex<Windows>,
    claude_access: Mutex<Access>,
    pub(crate) codex: Arc<CodexUsage>,
    hub: Arc<Hub>,
    changed: tokio::sync::watch::Sender<()>,
    /// 休むかを判定する閾値（0.0〜1.0）。FUZUKUE_PAUSE_AT で変えられる。
    pub pause_at: f32,
}

impl Usage {
    #[cfg(test)]
    pub fn new(hub: Arc<Hub>) -> Self {
        Self::new_local(hub, Arc::default())
    }

    fn new_local(hub: Arc<Hub>, codex: Arc<CodexUsage>) -> Self {
        let pause_at = fuzukue_proto::compat::env("FUZUKUE_PAUSE_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(0.95);
        Self {
            windows: Default::default(), claude_access: Mutex::new(Access::detect(AgentBackend::Claude)),
            codex, hub, changed: tokio::sync::watch::channel(()).0, pause_at,
        }
    }

    pub(crate) fn with_codex(hub: Arc<Hub>, codex: Arc<CodexUsage>) -> Arc<Self> {
        let usage = Arc::new(Self::new_local(hub, codex));
        let mut subscribers = usage.codex.subscribers.lock().unwrap();
        subscribers.retain(|weak| weak.strong_count() > 0);
        subscribers.push(Arc::downgrade(&usage));
        drop(subscribers);
        usage
    }

    fn access(&self, backend: AgentBackend) -> &Mutex<Access> {
        match backend {
            AgentBackend::Claude => &self.claude_access,
            AgentBackend::Codex => &self.codex.access,
        }
    }

    pub(crate) fn available(&self, backend: AgentBackend) -> bool {
        matches!(self.access(backend).lock().unwrap().issue(), None | Some(UsageIssue::ReadFailed))
    }

    pub(crate) fn needs_codex_probe(&self) -> bool {
        !self.known("codex") && self.codex.access.lock().unwrap().issue().is_none()
    }

    pub(crate) fn started(&self, backend: AgentBackend) {
        self.update_access(backend, |access| {
            access.present = true;
            if access.issue == Some(UsageIssue::StartupFailed) {
                access.issue = None;
            }
        });
    }

    pub(crate) fn authenticated(&self, backend: AgentBackend) {
        self.update_access(backend, |access| {
            access.present = true;
            if matches!(access.issue, Some(UsageIssue::LoginRequired | UsageIssue::StartupFailed)) {
                access.issue = None;
            }
        });
    }

    pub(crate) fn issue(&self, backend: AgentBackend, issue: UsageIssue) {
        self.update_access(backend, |access| {
            if access.issue != Some(UsageIssue::LoginRequired) {
                access.issue = Some(issue);
            }
        });
    }

    fn update_access(&self, backend: AgentBackend, update: impl FnOnce(&mut Access)) {
        let changed = {
            let mut access = self.access(backend).lock().unwrap();
            let previous = access.issue();
            update(&mut access);
            access.issue() != previous
        };
        if changed {
            match backend {
                AgentBackend::Claude => self.publish(),
                AgentBackend::Codex => self.publish_codex(),
            }
        }
    }

    pub(crate) fn restore(&self, windows: Vec<UsageWindow>) {
        let t = now();
        let mut codex_restored = false;
        {
            let mut local = self.windows.lock().unwrap();
            let mut shared = self.codex.windows.lock().unwrap();
            for mut window in windows.into_iter().filter(|w| w.resets_at.is_some_and(|until| until > t)) {
                let key = (window.agent.clone(), window.name.clone());
                let is_codex = key.0 == "codex";
                let target = if is_codex { &mut shared } else { &mut local };
                // A workspace may open after another one has already read the Codex account.
                if let std::collections::btree_map::Entry::Vacant(slot) = target.entry(key) {
                    window.recent_pace = None;
                    slot.insert(Self::entry(window, true));
                    codex_restored |= is_codex;
                }
            }
        }
        if codex_restored {
            self.publish_codex();
        } else {
            self.publish();
        }
    }

    fn entry(window: UsageWindow, restored: bool) -> UsageEntry {
        UsageEntry { window, restored, samples: VecDeque::new(), threshold_checks: Vec::new(), tight_at: None }
    }

    #[cfg(test)]
    fn record_windows(&self, at: i64, readings: impl IntoIterator<Item = (UsageWindow, bool)>) {
        for (window, measured) in readings {
            let mut windows = self.windows_for(&window.agent).lock().unwrap();
            Self::record_reading(&mut windows, at, window, measured);
        }
    }

    fn windows_for(&self, agent: &str) -> &Mutex<Windows> {
        if agent == "codex" { &self.codex.windows } else { &self.windows }
    }

    pub(crate) fn known(&self, agent: &str) -> bool {
        self.windows_for(agent).lock().unwrap().values()
            .any(|entry| entry.window.agent == agent && !entry.restored)
    }

    fn record_reading(windows: &mut Windows, at: i64, window: UsageWindow, measured: bool) {
        windows.entry((window.agent.clone(), window.name.clone()))
            .or_insert_with(|| Self::entry(window.clone(), false))
            .record(window, at, measured);
    }

    /// Claude の `rate_limit_event.rate_limit_info`
    pub fn update_claude(&self, info: &Value) {
        if let Some(map) = info["unifiedWindows"].as_object() {
            let at = now();
            let mut windows = self.windows.lock().unwrap();
            for (key, w) in map {
                let used = w["utilization"].as_f64();
                let status = w["status"].as_str();
                let rejected = status.is_some_and(|s| s != "allowed" && s != "allowed_warning");
                let name = window_name(key, None);
                if used.is_none() && !rejected {
                    // An explicit allowance releases any earlier rejection without inventing a percentage.
                    if status.is_some() {
                        windows.remove(&("claude".into(), name));
                    }
                    continue;
                }
                let window = UsageWindow {
                    agent: "claude".into(), name, used: used.unwrap_or(0.0) as f32,
                    resets_at: w["resetsAt"].as_i64(), rejected, recent_pace: None,
                };
                Self::record_reading(&mut windows, at, window, used.is_some());
            }
            drop(windows);
            if !map.is_empty() {
                self.authenticated(AgentBackend::Claude);
            }
        }
        self.publish();
    }

    /// Codex の `rateLimits`（`account/rateLimits/updated` / `account/rateLimits/read`）
    pub fn update_codex(&self, rl: &Value) {
        let readings: Vec<_> = ["primary", "secondary"].into_iter().filter_map(|key| {
            let w = &rl[key];
            let used = w["usedPercent"].as_f64()?;
            let window = UsageWindow {
                agent: "codex".into(),
                name: window_name(key, w["windowDurationMins"].as_i64()),
                used: (used / 100.0) as f32,
                resets_at: w["resetsAt"].as_i64(),
                rejected: false,
                recent_pace: None,
            };
            Some(window)
        }).collect();
        if readings.is_empty() {
            self.issue(AgentBackend::Codex, UsageIssue::ReadFailed);
            return;
        }
        {
            let at = now();
            let mut windows = self.codex.windows.lock().unwrap();
            for window in readings {
                Self::record_reading(&mut windows, at, window, true);
            }
        }
        {
            let mut access = self.codex.access.lock().unwrap();
            access.present = true;
            access.issue = None;
        }
        self.publish_codex();
    }

    fn publish_codex(&self) {
        self.codex.publish();
        // Standalone usage fixtures have no workspace subscription.
        #[cfg(test)]
        if self.codex.subscribers.lock().unwrap().is_empty() {
            self.publish();
        }
    }

    /// リセット時刻を過ぎた枠は 0 に戻した、今の値。
    pub fn current(&self) -> Vec<UsageWindow> {
        self.windows_at(now(), false)
    }

    pub(crate) fn reaches_threshold(
        &self, t: i64, threshold: f32, matches: impl Fn(&UsageWindow) -> bool,
    ) -> bool {
        let local = self.windows.lock().unwrap();
        let codex = self.codex.windows.lock().unwrap();
        local.values().chain(codex.values()).any(|entry| {
            let window = &entry.window;
            matches(window) && window.used >= threshold && window.resets_at.is_none_or(|reset| reset > t)
        })
    }

    pub(crate) fn drain_windows(&self) -> Vec<UsageWindow> {
        let t = now();
        let local = self.windows.lock().unwrap();
        let codex = self.codex.windows.lock().unwrap();
        local.values().chain(codex.values())
            .filter(|entry| entry.window.resets_at.is_some_and(|reset| reset > t))
            .map(|entry| entry.window.clone())
            .collect()
    }

    fn windows_at(&self, t: i64, display: bool) -> Vec<UsageWindow> {
        let local = self.windows.lock().unwrap();
        let codex = self.codex.windows.lock().unwrap();
        local.values().chain(codex.values()).filter(|entry| !entry.restored).map(|entry| {
                let mut w = entry.window.clone();
                if w.resets_at.is_some_and(|r| r <= t) {
                    w.used = 0.0;
                    w.rejected = false;
                    w.resets_at = None;
                } else if display {
                    w.recent_pace = entry.recent_pace(t);
                }
                w
            })
            .collect()
    }

    pub fn snapshot(&self) -> ServerEvent {
        let windows = self.windows_at(now(), true);
        let status = AgentBackend::ALL.into_iter()
            .filter_map(|backend| {
                let issue = self.access(backend).lock().unwrap().issue();
                (issue.is_some() || !windows.iter().any(|window| window.agent == backend.usage_key()))
                    .then_some(BackendUsageStatus { backend, issue })
            })
            .collect();
        ServerEvent::Usage { windows, pause_at: self.pause_at, status }
    }

    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn publish(&self) {
        self.changed.send_replace(());
        self.hub.publish_snapshot(self.snapshot());
    }

    /// その agent が休むべきなら、再開してよい時刻と理由。閾値を超えた枠のうち、
    /// 一番遅くリセットされるものまで待つ。
    pub fn blocked(&self, agent: &str) -> Option<(i64, String)> {
        self.blocked_at(agent, now(), true)
    }

    pub(crate) fn provider_limit(&self, agent: &str) -> Option<(i64, String)> {
        self.blocked_at(agent, now(), false)
    }

    fn blocked_at(&self, agent: &str, t: i64, allow_projection: bool) -> Option<(i64, String)> {
        let paused = self.pause_windows(t, self.pause_at, allow_projection, |w| w.agent == agent);
        let restored = paused.iter().filter(|w| w.restored).filter_map(|w| {
            w.resets_at.map(|r| (r, format!("{} / {} (restored pause)", w.agent, w.name)))
        });
        paused.iter().filter(|w| !w.restored)
        .filter_map(|w| w.resets_at.map(|r| (r, format!("{} の {} 枠が {:.0}%", w.agent, w.name, w.used * 100.0))))
        .chain(restored)
        .max_by_key(|(r, _)| *r)
    }

    pub(crate) fn pause_windows(
        &self, t: i64, threshold: f32, allow_projection: bool,
        matches: impl Fn(&UsageWindow) -> bool,
    ) -> Vec<UsagePause> {
        let mut local = self.windows.lock().unwrap();
        let mut codex = self.codex.windows.lock().unwrap();
        // A window without a reset cannot qualify. Retain any known pause deadlines
        // when that window is also over the threshold.
        let allow_projection = allow_projection && !local.values().chain(codex.values()).any(|entry| {
            let window = &entry.window;
            matches(window) && window.resets_at.is_none()
                && (window.rejected || window.used >= threshold)
        });
        local.values_mut().chain(codex.values_mut())
            .filter_map(|entry| {
                (matches(&entry.window) && entry.should_pause(t, threshold, allow_projection))
                    .then(|| UsagePause {
                        resets_at: entry.window.resets_at,
                        agent: entry.window.agent.clone(),
                        name: entry.window.name.clone(),
                        used: entry.window.used,
                        restored: entry.restored,
                    })
            })
            .collect()
    }

    /// エージェントに渡す、画面には出さない使用量の 1 行。
    pub fn context_line(&self) -> String {
        self.context_line_at(now())
    }

    fn context_line_at(&self, t: i64) -> String {
        let parts: Vec<String> = self
            .windows_at(t, true)
            .iter()
            .map(|w| {
                let mut line = harness_format!("{} {} window {:.0}%", "{} {}枠 {:.0}%", w.agent, w.name, w.used * 100.0);
                if let Some(look) = outlook(w, t) {
                    if let Some(minutes) = look.reset_minutes {
                        line.push_str(&harness_format!(", resets in about {minutes} min", "、リセットまで約{minutes}分"));
                    } else {
                        line.push_str(harness_text!(", resets in <1 min", "、リセットまで1分未満"));
                    }
                    if let Some(rate) = look.percent_per_hour {
                        line.push_str(&harness_format!(", {rate}%/h available until reset", "、リセットまで毎時{rate}%使える"));
                    }
                    if let Some(estimate) = look.estimate {
                        let minutes = estimate.minutes;
                        line.push_str(&if estimate.reaches_reset {
                            harness_format!(", about {minutes} min left at recent pace (enough until reset)", "、最近のペースなら残り約{minutes}分（リセットまで持つ）")
                        } else {
                            harness_format!(", about {minutes} min left at recent pace (runs out before reset)", "、最近のペースなら残り約{minutes}分（リセット前に使い切る）")
                        });
                    }
                }
                line
            })
            .collect();
        if parts.is_empty() {
            harness_text!("[secretaire usage note] No data yet.", "[secretaire の使用量メモ] まだ値がない。").into()
        } else {
            harness_format!(
                "[secretaire usage note, hidden from the user] {}. From {:.0}%, work pauses until reset. A window can stay open if it resets within {} min and recent use leaves at least {} min to spare.",
                "[secretaire の使用量メモ（ユーザーには見えない）] {}。{:.0}% に達すると、リセットまで{}分以内で、最近のペースで残量に{}分以上の余裕がある場合を除き、リセットまで休む。",
                parts.join(" / "),
                self.pause_at * 100.0,
                SOON_RESET_SECS / 60,
                RUNWAY_MARGIN_SECS / 60
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: i64 = 100_000;

    fn usage() -> Usage {
        let mut usage = Usage::new(Arc::new(Hub::new()));
        usage.pause_at = 0.95;
        usage
    }

    #[test]
    fn codex_account_readings_and_failures_reach_other_workspaces() {
        let account = Arc::default();
        let first = Usage::with_codex(Arc::new(Hub::new()), Arc::clone(&account));
        let other = Usage::with_codex(Arc::new(Hub::new()), account);
        let mut changed = other.subscribe();
        first.started(AgentBackend::Codex);
        assert!(changed.has_changed().unwrap());
        changed.borrow_and_update();
        let ServerEvent::Usage { windows, status, .. } = other.snapshot() else { unreachable!() };
        assert!(windows.is_empty());
        assert!(status.contains(&BackendUsageStatus { backend: AgentBackend::Codex, issue: None }));

        first.update_codex(&serde_json::json!({"primary": {"windowDurationMins": 300}}));
        assert!(other.available(AgentBackend::Codex));
        assert!(!other.known("codex"));
        let ServerEvent::Usage { status, .. } = other.snapshot() else { unreachable!() };
        assert!(status.contains(&BackendUsageStatus { backend: AgentBackend::Codex, issue: Some(UsageIssue::ReadFailed) }));

        let reset = now() + 600;
        first.update_codex(&serde_json::json!({
            "primary": {"usedPercent": 96, "windowDurationMins": 300, "resetsAt": reset},
        }));
        assert!(changed.has_changed().unwrap());
        assert_eq!(other.blocked("codex").map(|(until, _)| until), Some(reset));
        first.update_claude(&serde_json::json!({
            "unifiedWindows": {"five_hour": {"status": "allowed", "resetsAt": reset}},
        }));
        assert!(!first.known("claude"));
        first.update_claude(&serde_json::json!({
            "unifiedWindows": {"five_hour": {"utilization": 0.96, "resetsAt": reset}},
        }));
        assert!(!other.known("claude"));
        let ServerEvent::Usage { status, .. } = other.snapshot() else { unreachable!() };
        assert!(!status.iter().any(|status| status.backend == AgentBackend::Codex));
    }

    #[test]
    fn tier_usage_regression_hides_restored_windows_until_each_provider_reports() {
        let account = Arc::default();
        let first = Usage::with_codex(Arc::new(Hub::new()), Arc::clone(&account));
        let other = Usage::with_codex(Arc::new(Hub::new()), account);
        let reset = now() + 3600;
        let name = UsagePeriod::SevenDays.wire_name();
        let claude = window(name, 0.6, Some(reset));
        let codex = UsageWindow { agent: "codex".into(), ..claude.clone() };
        first.started(AgentBackend::Codex);
        first.restore(vec![claude.clone(), codex.clone()]);
        assert!(other.needs_codex_probe());
        assert_eq!(first.drain_windows(), [claude.clone(), codex.clone()]);

        for usage in [&first, &other] {
            let ServerEvent::Usage { windows, .. } = usage.snapshot() else { unreachable!() };
            assert!(windows.is_empty());
            assert!(usage.current().is_empty());
            assert!(!usage.context_line().contains("60%"));
            assert!(!usage.known("codex"));
            assert!(!usage.known("claude"));
        }

        first.update_codex(&serde_json::json!({
            "secondary": {"usedPercent": 90, "windowDurationMins": 10080, "resetsAt": reset},
        }));
        other.restore(vec![codex]);
        for usage in [&first, &other] {
            let ServerEvent::Usage { windows, .. } = usage.snapshot() else { unreachable!() };
            assert_eq!(windows.len(), 1);
            assert_eq!(windows[0].used, 0.9);
            assert!(usage.context_line().contains("90%"));
            assert!(!usage.context_line().contains("60%"));
        }

        first.update_claude(&serde_json::json!({
            "unifiedWindows": {"seven_day": {"utilization": 0.92, "resetsAt": reset}},
        }));
        first.restore(vec![claude]);
        assert!(first.context_line().contains("92%"));
        assert!(!first.context_line().contains("60%"));
    }

    fn window(name: &str, used: f32, reset: Option<i64>) -> UsageWindow {
        UsageWindow {
            agent: "claude".into(), name: name.into(), used, resets_at: reset,
            rejected: false, recent_pace: None,
        }
    }

    fn readings(usage: &Usage, name: &str, reset: i64, samples: &[(i64, f32)]) {
        for &(at, used) in samples {
            usage.record_windows(at, [(window(name, used, Some(reset)), true)]);
        }
    }

    #[test]
    fn provider_payloads_reach_client_approximate_forecast() {
        let usage = usage();
        let at = now();
        usage.update_claude(&serde_json::json!({
            "unifiedWindows": {
                "five_hour": {"status": "allowed", "utilization": 0.5, "resetsAt": at + 9000},
                "seven_day": {"status": "allowed", "utilization": 0.5, "resetsAt": at + 302400}
            }
        }));
        usage.update_codex(&serde_json::json!({
            "primary": {"usedPercent": 50, "windowDurationMins": 300, "resetsAt": at + 9000},
            "secondary": {"usedPercent": 50, "windowDurationMins": 10080, "resetsAt": at + 302400}
        }));
        // Include the wire serialization between server ingestion and client forecast.
        let wire = serde_json::to_string(&usage.snapshot()).unwrap();
        let ServerEvent::Usage { windows, .. } = serde_json::from_str(&wire).unwrap() else {
            panic!("expected usage event");
        };
        assert_eq!(windows.len(), 4);
        for agent in ["claude", "codex"] {
            assert!(windows.iter().any(|w| w.agent == agent && w.name == "5時間"));
            assert!(windows.iter().any(|w| w.agent == agent && w.name == "7日"));
        }
        for window in &windows {
            assert_eq!(window.recent_pace, None);
            let (seconds, approximate) = fuzukue_view::usage::display_runway(window, at).unwrap();
            assert!(approximate);
            let expected = match UsagePeriod::from_name(&window.name).unwrap() {
                UsagePeriod::FiveHours => 9000.0,
                UsagePeriod::SevenDays => 302400.0,
            };
            assert_eq!(seconds, expected);
        }
        assert_eq!(window_name("primary", Some(1440)), "1日");
        assert_eq!(window_name("primary", Some(120)), "2時間");
        assert_eq!(window_name("primary", Some(45)), "primary");
        assert_eq!(window_name("other", None), "other");
        assert_eq!(UsagePeriod::from_name("5h"), Some(UsagePeriod::FiveHours));
        assert_eq!(UsagePeriod::from_name("7d"), Some(UsagePeriod::SevenDays));
        assert_eq!(UsagePeriod::from_name("1日"), None);
    }

    fn steady(usage: &Usage, reset: i64) {
        readings(usage, "5h", reset, &[(AT - 1200, 0.941), (AT - 600, 0.949), (AT, 0.96)]);
    }

    fn blocked(usage: &Usage, at: i64) -> Option<i64> {
        usage.blocked_at("claude", at, true).map(|(until, _)| until)
    }

    #[test]
    fn exception_requires_a_reset_within_thirty_minutes_and_five_minutes_to_spare() {
        let enough = usage();
        steady(&enough, AT + SOON_RESET_SECS);
        assert_eq!(blocked(&enough, AT), None);

        let too_far = usage();
        steady(&too_far, AT + SOON_RESET_SECS + 1);
        assert_eq!(blocked(&too_far, AT), Some(AT + SOON_RESET_SECS + 1));

        // These readings imply exactly 30 minutes of runway.
        for (reset_in, expected) in [(25 * 60, None), (25 * 60 + 1, Some(AT + 25 * 60 + 1))] {
            let usage = usage();
            readings(&usage, "5h", AT + reset_in, &[
                (AT - 900, 0.953125), (AT - 450, 0.9609375), (AT, 0.96875),
            ]);
            assert_eq!(blocked(&usage, AT), expected);
        }
    }

    #[test]
    fn sparse_stale_or_reset_crossing_history_cannot_grant_an_exception() {
        let reset = AT + 1800;
        let sparse = usage();
        readings(&sparse, "5h", reset, &[(AT - 1800, 0.943), (AT - 300, 0.949), (AT, 0.96)]);
        assert_eq!(blocked(&sparse, AT), Some(reset));

        let stale = usage();
        readings(&stale, "5h", reset, &[
            (AT - 600, 0.94), (AT - 300, 0.949), (AT, 0.96),
            (AT + 300, 0.96), (AT + 800, 0.96),
        ]);
        // A repeated reading is fresh quota data, but does not make an old increase recent.
        assert!(stale.windows_at(AT + 800, true)[0].recent_pace.is_some());
        assert!(stale.windows_at(AT + UsagePace::MAX_AGE_SECS + 1, true)[0].recent_pace.is_none());
        assert_eq!(blocked(&stale, AT + UsagePace::MAX_AGE_SECS + 1), Some(reset));

        let rollover = usage();
        readings(&rollover, "5h", AT, &[(AT - 1200, 0.943), (AT - 600, 0.949)]);
        readings(&rollover, "5h", reset, &[(AT, 0.96)]);
        assert_eq!(blocked(&rollover, AT), Some(reset));

        let unknown = usage();
        unknown.record_windows(AT, [(window("7d", 0.96, None), true)]);
        assert_eq!(unknown.pause_windows(AT, 0.95, true, |_| true).len(), 1);
        steady(&unknown, reset);
        assert_eq!(blocked(&unknown, AT), Some(reset));
    }

    #[test]
    fn every_over_threshold_window_must_qualify_and_provider_limits_take_priority() {
        let shared = usage();
        let reset = AT + 1800;
        steady(&shared, reset);
        readings(&shared, "7d", AT + 900, &[(AT, 0.96)]);
        assert_eq!(blocked(&shared, AT), Some(AT + 900));

        let mut rejected = window("5h", 0.96, Some(reset));
        rejected.rejected = true;
        shared.record_windows(AT + 60, [(rejected, true)]);
        assert_eq!(blocked(&shared, AT + 60), Some(reset));

        let exhausted = usage();
        steady(&exhausted, reset);
        readings(&exhausted, "5h", reset, &[(AT + 60, 1.0)]);
        assert_eq!(blocked(&exhausted, AT + 60), Some(reset));
    }

    #[test]
    fn provider_error_overrides_a_safe_projection() {
        let usage = usage();
        let reset = AT + 1800;
        steady(&usage, reset);
        assert_eq!(blocked(&usage, AT), None);
        assert_eq!(usage.blocked_at("claude", AT, false).map(|(until, _)| until), Some(reset));
        assert_eq!(blocked(&usage, AT), Some(reset));
    }

    #[test]
    fn note_displays_budget_and_only_supported_runway() {
        let usage = usage();
        let reset = AT + 900;
        readings(&usage, "5h", reset, &[(AT, 0.89)]);
        let note = usage.context_line_at(AT);
        assert!(note.contains(harness_text!("44%/h available", "毎時44%使える")));
        assert!(!note.contains(harness_text!("left at recent pace", "最近のペースなら")));

        let steady_usage = self::usage();
        steady(&steady_usage, reset);
        assert!(steady_usage.context_line_at(AT)
            .contains(harness_text!("enough until reset", "リセットまで持つ")));
    }

    #[test]
    fn worsening_pace_pauses_and_improving_readings_do_not_restart_before_reset() {
        let usage = usage();
        let reset = AT + 1800;
        steady(&usage, reset);
        assert_eq!(blocked(&usage, AT), None);

        // The watcher can see both readings at once. The first failure must still pause.
        readings(&usage, "5h", reset, &[
            (AT + 60, 0.99), (AT + 120, 0.96), (AT + 420, 0.961), (AT + 720, 0.971),
        ]);
        assert!(usage.windows.lock().unwrap().values().next().unwrap().has_runway(AT + 720));
        assert_eq!(blocked(&usage, AT + 720), Some(reset));

        // Honor a provider correction below the threshold as before.
        readings(&usage, "5h", reset, &[(AT + 780, 0.5)]);
        assert_eq!(blocked(&usage, AT + 780), None);
        assert_eq!(blocked(&usage, reset), None);
        readings(&usage, "5h", reset + 18_000, &[(reset + 60, 0.30)]);
        assert_eq!(blocked(&usage, reset + 60), None);
    }
}

/// エージェントのシステムプロンプトに足す、使用量の扱い方。
pub fn policy() -> &'static str {
    harness_text!(
        "secretaire may prepend a usage note to the user’s message. Use it only to plan work. Mention usage only when it changes the plan, such as splitting work, pausing at a checkpoint, or sending work to Codex. secretaire pauses work near a limit and asks you to resume after the window resets. Save progress at checkpoints during long tasks and continue from where you stopped when asked to resume.",
        "\
ユーザーのメッセージの前に、secretaire が「使用量メモ」を付けることがある。これは作業の計画にだけ使う。\
使用量を話題にするのは、計画を変えるとき（作業を分ける、区切りで止める、Codex に回す）だけにする。\
使用量の枠が上限に近づくと、secretaire が作業を自動で中断し、枠がリセットされたら「続きから再開して」と伝える。\
長い作業は区切りのよいところで成果を保存しながら進め、再開の指示が来たら中断したところから続ける。",
    )
}
