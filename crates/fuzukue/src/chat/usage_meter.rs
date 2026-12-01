use chrono::{DateTime, Datelike as _, Local, Utc, Weekday};
use fuzukue_proto::{UsagePeriod, UsageWindow};
use gpui_kit::{
    base::StyledExt as _, component::{h_flex, v_flex, ActiveTheme as _},
    div, prelude::*, px, relative, rgb, App, Hsla, Pixels,
};

use super::ContextUsage;

const CALM: (u32, u32) = (0x245d96, 0x85b6e0);
const CAUTION: (u32, u32) = (0x815800, 0xe8c36b);
const CRITICAL: (u32, u32) = (0xa02842, 0xf5a0a5);

fn usage_color((light, dark): (u32, u32), cx: &App) -> Hsla {
    rgb(if cx.theme().is_dark() { dark } else { light }).into()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Forecast {
    OnTrack,
    NoPace,
    RunsOut { seconds: f64, critical: bool },
    AtLimit,
}

impl Forecast {
    fn for_window(window: &UsageWindow, now: i64, pause_at: f32) -> Self {
        if window.resets_at.is_some_and(|at| at <= now) {
            return Self::NoPace;
        }
        if window.rejected || window.used >= pause_at {
            return Self::AtLimit;
        }
        let Some((reset, (seconds, _))) = window.resets_at.zip(
            fuzukue_view::usage::display_runway(window, now),
        ) else {
            return Self::NoPace;
        };
        let remaining = reset.saturating_sub(now) as f64;
        if seconds >= remaining {
            Self::OnTrack
        } else {
            Self::RunsOut { seconds, critical: seconds < remaining / 2. }
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::OnTrack => 0,
            Self::NoPace => 1,
            Self::RunsOut { critical: false, .. } => 2,
            Self::RunsOut { critical: true, .. } => 3,
            Self::AtLimit => 4,
        }
    }

    fn runway(self) -> f64 {
        match self {
            Self::RunsOut { seconds, .. } => seconds,
            _ => f64::INFINITY,
        }
    }

    fn color(self, cx: &App) -> Hsla {
        let tone = match self {
            Self::OnTrack => CALM,
            Self::NoPace => return cx.theme().muted_foreground,
            Self::RunsOut { critical: false, .. } => CAUTION,
            Self::RunsOut { critical: true, .. } | Self::AtLimit => CRITICAL,
        };
        usage_color(tone, cx)
    }
}

pub(super) struct Quota {
    name: String,
    used: f32,
    reset_clock: Option<String>,
    reset_at: Option<i64>,
    forecast: Forecast,
    approximate: bool,
}

impl Quota {
    pub(super) fn new(window: &UsageWindow, now: i64, pause_at: f32) -> Self {
        let agent = match window.agent.as_str() {
            "claude" => "Claude",
            "codex" => "Codex",
            name => name,
        };
        let period = match UsagePeriod::from_name(&window.name) {
            Some(UsagePeriod::FiveHours) => tr!("chat-quota-five-hours"),
            Some(UsagePeriod::SevenDays) => tr!("chat-quota-seven-days"),
            None => window.name.as_str(),
        };
        let reset_clock = window.resets_at.and_then(clock_at).map(|reset| {
            let time = reset.format("%H:%M").to_string();
            if clock_at(now).is_some_and(|now| now.date_naive() == reset.date_naive()) {
                time
            } else {
                let weekday = match reset.weekday() {
                    Weekday::Mon => tr!("chat-quota-monday"),
                    Weekday::Tue => tr!("chat-quota-tuesday"),
                    Weekday::Wed => tr!("chat-quota-wednesday"),
                    Weekday::Thu => tr!("chat-quota-thursday"),
                    Weekday::Fri => tr!("chat-quota-friday"),
                    Weekday::Sat => tr!("chat-quota-saturday"),
                    Weekday::Sun => tr!("chat-quota-sunday"),
                };
                tr!("chat-quota-time-weekday", time = time, weekday = weekday)
            }
        });
        let used = if window.resets_at.is_some_and(|at| at <= now) || !window.used.is_finite() {
            0.
        } else {
            window.used.max(0.)
        };
        Self {
            name: format!("{agent} {period}"),
            used,
            reset_clock,
            reset_at: window.resets_at,
            forecast: Forecast::for_window(window, now, pause_at),
            approximate: fuzukue_view::usage::display_runway(window, now)
                .is_some_and(|(_, approximate)| approximate),
        }
    }

    fn headline(&self) -> String {
        let headline = match self.forecast {
            Forecast::OnTrack => tr!("chat-quota-on-track", time = self.reset_clock.as_deref().unwrap_or("—")),
            Forecast::NoPace => tr!("chat-quota-no-pace-headline", quota = self.name.as_str()),
            Forecast::AtLimit => tr!("chat-quota-at-limit", quota = self.name.as_str()),
            Forecast::RunsOut { seconds, critical } => {
                let time = crate::remaining_time_text((seconds / 60.).round().max(1.) as i64);
                if critical {
                    tr!("chat-quota-critical", quota = self.name.as_str(), time = time)
                } else {
                    tr!("chat-quota-caution", quota = self.name.as_str(), time = time)
                }
            }
        };
        if self.approximate && matches!(self.forecast, Forecast::OnTrack | Forecast::RunsOut { .. }) {
            tr!("chat-quota-approximate", headline = headline)
        } else {
            headline
        }
    }

    fn reset_label(&self) -> String {
        self.reset_clock.as_deref().map_or_else(
            || tr!("chat-quota-no-reset").to_owned(),
            |time| tr!("chat-quota-resets-at", time = time),
        )
    }
}

fn clock_at(seconds: i64) -> Option<DateTime<Local>> {
    DateTime::<Utc>::from_timestamp(seconds, 0).map(|time| time.with_timezone(&Local))
}

pub(super) fn grouped_number(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn meter_bar(id: impl Into<gpui_kit::ElementId>, ratio: f32, color: Hsla, cx: &App) -> impl IntoElement {
    div().id(id).flex_1().min_w(px(14.)).h(px(5.)).rounded_full().overflow_hidden()
        .bg(cx.theme().foreground.opacity(0.18))
        .child(div().h_full().w(relative(ratio.clamp(0., 1.))).rounded_full().bg(color))
}

pub(super) fn quota_rows(quotas: &[Quota], width: Pixels, cx: &App) -> Option<impl IntoElement> {
    let highest = quotas.iter().max_by(|a, b| {
        a.forecast.priority().cmp(&b.forecast.priority())
            .then_with(|| b.forecast.runway().total_cmp(&a.forecast.runway()))
            .then_with(|| b.reset_at.cmp(&a.reset_at))
    })?;
    let headline = highest.headline();
    let theme = cx.theme();
    Some(v_flex().id("context-plan-quota").gap_2().text_sm().min_w_0()
        .child(div().id("quota-headline").font_semibold()
            .text_color(highest.forecast.color(cx)).aria_label(headline.clone()).child(headline))
        .child(div().h(px(1.)).flex_none().bg(theme.border.opacity(0.55)))
        .children(quotas.iter().enumerate().map(|(index, quota)| {
            h_flex().id(("context-quota-row", index)).w_full().min_w_0().gap_3()
                .child(v_flex().w((width * 0.38).min(px(184.))).flex_none().min_w_0()
                    .child(div().text_color(theme.foreground).child(quota.name.clone()))
                    .child(div().text_color(theme.muted_foreground).child(quota.reset_label()))
                    .children((quota.forecast == Forecast::NoPace).then(|| {
                        div().text_color(theme.muted_foreground).child(tr!("chat-quota-no-pace"))
                    })))
                .child(meter_bar(("context-quota-bar", index), quota.used, quota.forecast.color(cx), cx))
                .child(div().flex_none().w((theme.font_size * 6.7).min(width * 0.36))
                    .whitespace_nowrap().truncate().text_right().text_color(theme.muted_foreground)
                    .child(tr!("chat-quota-percent", percent = format!("{:.0}", quota.used * 100.))))
        })))
}

pub(super) fn backend_status(
    statuses: &[fuzukue_proto::BackendUsageStatus], measured: &[String], cx: &App,
) -> Option<impl IntoElement> {
    use fuzukue_proto::UsageIssue;

    (!statuses.is_empty()).then(|| {
        v_flex().id("quota-backend-status").gap_1().text_sm().text_color(cx.theme().muted_foreground)
            .children(statuses.iter().map(|status| {
                let backend = status.backend.label();
                let unknown = !measured.iter().any(|agent| agent == status.backend.usage_key());
                let text = match status.issue {
                    None => tr!("chat-quota-status-unknown", backend = backend),
                    Some(UsageIssue::CliMissing) => tr!("chat-quota-status-cli-missing", backend = backend),
                    Some(UsageIssue::StartupFailed) => tr!("chat-quota-status-startup-failed", backend = backend),
                    Some(UsageIssue::LoginRequired) => tr!("chat-quota-status-login-required", backend = backend),
                    Some(UsageIssue::ReadFailed) if unknown => tr!("chat-quota-status-unknown-read-failed", backend = backend),
                    Some(UsageIssue::ReadFailed) => tr!("chat-quota-status-read-failed", backend = backend),
                };
                div().child(text)
            }))
    })
}

pub(super) fn session_groups(groups: &[(String, Vec<String>, ContextUsage)], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex().id("composer-context-details").gap_2().text_sm().text_color(theme.foreground)
        .children(groups.iter().enumerate().map(|(index, (label, lines, context))| {
            let percent = context.percent().unwrap_or_default();
            let tone = if percent >= 90. {
                CRITICAL
            } else if percent >= 75. {
                CAUTION
            } else {
                CALM
            };
            v_flex().gap_0p5()
                .child(div().font_semibold().child(label.replace(fuzukue_i18n::STATUS_SEPARATOR, " \u{b7} ")))
                .children(lines.iter().map(|line| div().whitespace_normal().child(line.replace(fuzukue_i18n::STATUS_SEPARATOR, " \u{b7} "))))
                .child(div().pt_2().font_semibold().child(tr!("chat-context-usage")))
                .child(div().child(context.label()))
                .children(context.percent().map(|_| {
                    h_flex().w_full().py_1().child(meter_bar(("session-context-bar", index), percent as f32 / 100., usage_color(tone, cx), cx))
                }))
        }))
        .children(groups.is_empty().then(|| div().text_color(theme.muted_foreground).child(tr!("chat-no-usage-data-yet"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_proto::UsagePace;

    #[test]
    fn forecast_uses_reset_halfway_and_pause_boundaries() {
        let now = 1_000;
        let mut window = UsageWindow {
            agent: "claude".into(), name: "5h".into(), used: 0.5,
            resets_at: Some(now + 3_600), rejected: false, recent_pace: None,
        };
        let forecast = |window: &UsageWindow| Forecast::for_window(window, now, 0.95);
        assert_eq!(forecast(&window), Forecast::OnTrack);
        window.recent_pace = Some(UsagePace { observed_at: now, used_per_hour: 0.5 });
        assert_eq!(forecast(&window), Forecast::OnTrack);
        window.recent_pace.as_mut().unwrap().used_per_hour = 1.;
        assert_eq!(forecast(&window), Forecast::RunsOut { seconds: 1_800., critical: false });
        window.recent_pace.as_mut().unwrap().used_per_hour = 2.;
        assert_eq!(forecast(&window), Forecast::RunsOut { seconds: 900., critical: true });
        window.recent_pace.as_mut().unwrap().observed_at = now - UsagePace::MAX_AGE_SECS - 1;
        assert_eq!(forecast(&window), Forecast::OnTrack);
        window.used = 0.95;
        assert_eq!(forecast(&window), Forecast::AtLimit);
        window.resets_at = Some(now);
        assert_eq!(forecast(&window), Forecast::NoPace);
        assert_eq!(Quota::new(&window, now, 0.95).used, 0.);
    }

    #[test]
    fn approximate_forecast_uses_existing_thresholds_and_pause_takes_priority() {
        let now = 100_000;
        let mut window = UsageWindow {
            agent: "claude".into(), name: "5h".into(), used: 0.5,
            resets_at: Some(now + 9_000), rejected: false, recent_pace: None,
        };
        let forecast = |w: &UsageWindow| Forecast::for_window(w, now, 0.95);
        assert_eq!(forecast(&window), Forecast::OnTrack);
        window.used = 0.75;
        assert_eq!(forecast(&window), Forecast::RunsOut { seconds: 3_000., critical: true });
        window.used = 0.625;
        assert_eq!(forecast(&window), Forecast::RunsOut { seconds: 5_400., critical: false });
        window.resets_at = None;
        assert_eq!(forecast(&window), Forecast::NoPace);
        window.used = 0.95;
        assert_eq!(forecast(&window), Forecast::AtLimit);
        window.resets_at = Some(now + 17_999);
        assert_eq!(forecast(&window), Forecast::AtLimit);
    }

    #[test]
    fn quota_localizes_server_period_names_and_short_aliases() {
        let previous = crate::i18n::current();
        crate::i18n::set_test_locale(fuzukue_i18n::Locale::supported("en").unwrap());
        for (period, alias, label) in [
            (UsagePeriod::FiveHours, "5h", "Claude 5 hours"),
            (UsagePeriod::SevenDays, "7d", "Claude 7 days"),
        ] {
            for name in [period.wire_name(), alias] {
                let window = UsageWindow {
                    agent: "claude".into(), name: name.into(), used: 0.5,
                    resets_at: Some(100_000 + period.seconds() / 2),
                    rejected: false, recent_pace: None,
                };
                let quota = Quota::new(&window, 100_000, 0.95);
                assert_eq!(quota.name, label);
                assert!(quota.approximate);
            }
        }
        crate::i18n::set_test_locale(previous);
    }

    #[test]
    fn counts_use_thousands_separators() {
        assert_eq!(grouped_number(0), "0");
        assert_eq!(grouped_number(999), "999");
        assert_eq!(grouped_number(1_000), "1,000");
        assert_eq!(grouped_number(813_577), "813,577");
        assert_eq!(grouped_number(u64::MAX), "18,446,744,073,709,551,615");
    }
}
