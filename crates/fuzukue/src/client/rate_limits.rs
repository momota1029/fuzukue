use std::{net::SocketAddr, time::Duration};

use fuzukue_i18n::{FluentArgs, Locale};
use fuzukue_server_protocol::{
    rate_limits::{self, RateLimitWindow},
    ConversationBackend, Request, Response,
};
use gpui_kit::{
    base::StyledExt as _,
    component::{button::ButtonVariants as _, h_flex, popover::Popover, v_flex, ActiveTheme as _},
    div,
    prelude::*,
    px, Anchor, Context, Task, Window,
};

use super::{sizes::touch_button, wire, Client};

const WARNING_PERCENT: u8 = 20;
const REFRESH: Duration = Duration::from_secs(15);

pub(super) fn watch(address: SocketAddr, cx: &mut Context<Client>) -> Task<()> {
    cx.spawn(async move |view, cx| loop {
        if let Ok(Response::RateLimits { providers }) =
            wire::command(address, &Request::GetRateLimits).await
        {
            if view
                .update(cx, |this, cx| {
                    let changed = this.rate_limits != providers;
                    if changed {
                        this.rate_limits = providers;
                        this.schedule_rate_limit_reset(cx);
                    }
                    if changed || !this.rate_limits.is_empty() {
                        cx.notify();
                    }
                })
                .is_err()
            {
                return;
            }
        }
        smol::Timer::after(REFRESH).await;
    })
}

impl Client {
    fn schedule_rate_limit_reset(&mut self, cx: &mut Context<Self>) {
        let now = rate_limits::now();
        let next = self
            .rate_limits
            .iter()
            .flat_map(|limits| limits.current(now))
            .map(|window| window.resets_at)
            .min();
        self.rate_limit_reset = next.map(|reset| {
            let milliseconds = reset
                .saturating_mul(1000)
                .saturating_sub(chrono::Utc::now().timestamp_millis());
            cx.spawn(async move |view, cx| {
                smol::Timer::after(Duration::from_millis(milliseconds.max(0) as u64)).await;
                let _ = view.update(cx, |this, cx| {
                    this.schedule_rate_limit_reset(cx);
                    cx.notify();
                });
            })
        });
    }

    pub(super) fn rate_limit_indicator(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Popover> {
        let now = rate_limits::now();
        let locale = self.locale;
        let compact = window.viewport_size().width < px(620.);
        let muted = cx.theme().muted_foreground;
        let warning = cx.theme().warning;
        let summaries: Vec<_> = self
            .rate_limits
            .iter()
            .filter_map(|limits| {
                let percent = limits.tightest(now)?.remaining_percent;
                let mut args = FluentArgs::new();
                args.set("provider", provider_name(limits.provider));
                args.set("percent", i64::from(percent));
                Some(
                    div()
                        .id(format!("rate-limit-{}", limits.provider.as_str()))
                        .text_color(if percent < WARNING_PERCENT {
                            warning
                        } else {
                            muted
                        })
                        .child(locale.format("fuzukue-client-rate-limit-summary", &args)),
                )
            })
            .collect();
        if summaries.is_empty() {
            return None;
        }

        let label = locale.text("fuzukue-client-rate-limits");
        let mut trigger = touch_button("title-rate-limits")
            .ghost()
            .flex_none()
            .accessibility_label(label)
            .tooltip(label);
        if compact {
            trigger = trigger.child(v_flex().text_xs().children(summaries));
        } else {
            let mut row = h_flex().gap_1().text_xs();
            for (index, summary) in summaries.into_iter().enumerate() {
                if index != 0 {
                    row = row.child(div().text_color(muted).child("·"));
                }
                row = row.child(summary);
            }
            trigger = trigger.child(row);
        }
        let view = cx.weak_entity();
        Some(
            Popover::new("title-rate-limits-popover")
                .anchor(Anchor::TopRight)
                .flex_none()
                .trigger(trigger)
                .content(move |_, window, cx| {
                    let now = rate_limits::now();
                    let providers = view
                        .upgrade()
                        .map(|view| view.read(cx).rate_limits.as_slice())
                        .unwrap_or_default();
                    v_flex()
                        .id("rate-limit-details")
                        .w(px(315.))
                        .max_w(window.viewport_size().width - px(24.))
                        .max_h(window.viewport_size().height - px(60.))
                        .overflow_y_scroll()
                        .gap_3()
                        .p_2()
                        .child(div().text_sm().font_semibold().child(label))
                        .children(providers.iter().filter_map(|limits| {
                            limits.tightest(now)?;
                            Some(
                                v_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .child(provider_name(limits.provider)),
                                    )
                                    .children(limits.current(now).map(|window| {
                                        let mut args = FluentArgs::new();
                                        args.set("percent", i64::from(window.remaining_percent));
                                        args.set("window", window_name(window, locale));
                                        let headline = locale
                                            .format("fuzukue-client-rate-limit-window", &args);
                                        args.set("when", local_time(window.resets_at));
                                        args.set(
                                            "relative",
                                            relative_time(window.resets_at - now, locale),
                                        );
                                        let reset =
                                            locale.format("fuzukue-client-rate-limit-reset", &args);
                                        args.set("when", local_time(window.observed_at));
                                        let observed = locale
                                            .format("fuzukue-client-rate-limit-observed", &args);
                                        v_flex()
                                            .text_xs()
                                            .child(
                                                div()
                                                    .font_semibold()
                                                    .text_color(
                                                        if window.remaining_percent
                                                            < WARNING_PERCENT
                                                        {
                                                            warning
                                                        } else {
                                                            cx.theme().foreground
                                                        },
                                                    )
                                                    .child(headline),
                                            )
                                            .child(div().text_color(muted).child(reset))
                                            .child(div().text_color(muted).child(observed))
                                    })),
                            )
                        }))
                }),
        )
    }
}

fn provider_name(provider: ConversationBackend) -> &'static str {
    match provider {
        ConversationBackend::Claude => "Claude",
        ConversationBackend::Codex => "Codex",
    }
}

fn window_name(window: &RateLimitWindow, locale: Locale) -> String {
    let mut args = FluentArgs::new();
    let name = match (window.name.as_str(), window.minutes) {
        ("five_hour", _) => locale
            .text("fuzukue-client-rate-limit-five-hour")
            .to_owned(),
        ("seven_day", _) => locale.text("fuzukue-client-rate-limit-weekly").to_owned(),
        ("primary", None) => locale.text("fuzukue-client-rate-limit-primary").to_owned(),
        ("secondary", None) => locale
            .text("fuzukue-client-rate-limit-secondary")
            .to_owned(),
        (name, _) if name.starts_with("seven_day_") => {
            args.set("window", locale.text("fuzukue-client-rate-limit-weekly"));
            args.set(
                "scope",
                name.trim_start_matches("seven_day_").replace('_', " "),
            );
            locale.format("fuzukue-client-rate-limit-scope", &args)
        }
        (_, Some(minutes)) => {
            args.set("minutes", i64::from(minutes));
            locale.format("fuzukue-client-rate-limit-duration", &args)
        }
        (name, None) => name.replace('_', " "),
    };
    if let Some(scope) = &window.scope {
        args.set("window", name);
        args.set("scope", scope.as_str());
        locale.format("fuzukue-client-rate-limit-scope", &args)
    } else {
        name
    }
}

fn local_time(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0).map_or_else(String::new, |date| {
        date.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
}

fn relative_time(seconds: i64, locale: Locale) -> String {
    let minutes = (seconds + 59) / 60;
    let mut args = FluentArgs::new();
    args.set("hours", minutes / 60);
    args.set("minutes", minutes % 60);
    locale.format(
        if minutes >= 60 {
            "fuzukue-client-rate-limit-in-hours"
        } else {
            "fuzukue-client-rate-limit-in-minutes"
        },
        &args,
    )
}
