use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use fuzukue_i18n::{FluentArgs, Locale};
use gpui_kit::{
    App, Context, ElementId, Entity, FontFeatures, Hsla, Subscription, Task, Window, div,
    prelude::*,
};

use super::sizes::{
    STATUS_DOT_SIZE, STATUS_PULSE_FRAME, STATUS_PULSE_PERIOD, THINKING_ELAPSED_DELAY,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ServerClock {
    server_ms: i64,
    received: Instant,
}

impl ServerClock {
    pub(super) fn sample(server_ms: i64) -> Self {
        Self {
            server_ms,
            received: Instant::now(),
        }
    }

    pub(super) fn elapsed(self, started_ms: i64) -> Duration {
        // The sample defines the server clock's offset from our monotonic clock.
        // Wall-clock adjustments on the client cannot change a displayed duration.
        let now = self
            .server_ms
            .saturating_add(self.received.elapsed().as_millis() as i64);
        Duration::from_millis(now.saturating_sub(started_ms).max(0) as u64)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    Server { clock: ServerClock, timestamp: i64 },
    Local(Instant),
}

impl Start {
    fn elapsed(self) -> Duration {
        match self {
            Self::Server { clock, timestamp } => clock.elapsed(timestamp),
            Self::Local(started) => started.elapsed(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ElapsedKind {
    Working,
    Approval,
    Thinking,
    Completed(Duration),
}

fn localized(locale: Locale, key: &str, values: &[(&str, String)]) -> String {
    let mut args = FluentArgs::new();
    for (name, value) in values {
        args.set(*name, value.clone());
    }
    locale.format(key, &args)
}

fn elapsed_text(locale: Locale, elapsed: Duration, kind: ElapsedKind) -> String {
    let seconds = elapsed.as_secs();
    if matches!(kind, ElapsedKind::Thinking) {
        return if seconds < THINKING_ELAPSED_DELAY {
            String::new()
        } else if seconds < 60 {
            localized(
                locale,
                "fuzukue-client-elapsed-seconds",
                &[("seconds", seconds.to_string())],
            )
        } else {
            localized(
                locale,
                "fuzukue-client-elapsed-minutes-seconds",
                &[
                    ("minutes", (seconds / 60).to_string()),
                    ("seconds", (seconds % 60).to_string()),
                ],
            )
        };
    }
    let minutes = seconds / 60;
    let duration = if minutes < 60 {
        localized(
            locale,
            "fuzukue-client-elapsed-minutes",
            &[("minutes", minutes.to_string())],
        )
    } else {
        localized(
            locale,
            "fuzukue-client-elapsed-hours-minutes",
            &[
                ("hours", (minutes / 60).to_string()),
                ("minutes", (minutes % 60).to_string()),
            ],
        )
    };
    match kind {
        ElapsedKind::Completed(_) => localized(
            locale,
            "fuzukue-client-elapsed-completed",
            &[("duration", duration)],
        ),
        ElapsedKind::Approval => localized(
            locale,
            "fuzukue-client-elapsed-approval",
            &[("duration", duration)],
        ),
        _ => duration,
    }
}

fn window_running(window: &Window) -> bool {
    window.is_window_active() && window.visibility().is_visible()
}

fn observe_window<T: 'static>(
    window: &mut Window,
    cx: &Context<T>,
    update: fn(&mut T, &Window, &mut Context<T>),
) -> [Subscription; 2] {
    [
        cx.observe_window_activation(window, move |view, window, cx| update(view, window, cx)),
        cx.observe_window_visibility(window, move |view, _, window, cx| update(view, window, cx)),
    ]
}

// Keep the leaf while its card is visible without observing it from the card.
fn visible_leaf<T: 'static>(
    key: ElementId,
    window: &mut Window,
    cx: &mut App,
    init: impl FnOnce(&mut Window, &mut Context<T>) -> T,
) -> Entity<T> {
    window.with_global_id(key, |id, window| {
        window.with_element_state(id, |previous: Option<Entity<T>>, window| {
            let entity = previous.unwrap_or_else(|| cx.new(|cx| init(window, cx)));
            (entity.clone(), entity)
        })
    })
}

pub(super) struct Elapsed {
    locale: Locale,
    start: Option<Start>,
    kind: ElapsedKind,
    value: Duration,
    task: Option<Task<()>>,
    _window: Option<[Subscription; 2]>,
}

impl Elapsed {
    pub(super) fn new(
        key: impl Into<ElementId>,
        locale: Locale,
        start: Option<Start>,
        kind: ElapsedKind,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let entity = visible_leaf(key.into(), window, cx, |window, cx| {
            let mut view = Self {
                locale,
                start,
                kind,
                value: Duration::ZERO,
                task: None,
                _window: start.map(|_| observe_window(window, cx, Self::window_changed)),
            };
            view.update_window(window, cx);
            view
        });
        entity.update(cx, |view, cx| {
            if view.start != start || view.kind != kind || view.locale != locale {
                view.start = start;
                view.kind = kind;
                view.locale = locale;
                view.task = None;
                view._window = start.map(|_| observe_window(window, cx, Self::window_changed));
                view.update_window(window, cx);
            }
        });
        entity
    }

    fn window_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.update_window(window, cx);
        cx.notify();
    }

    fn update_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let ElapsedKind::Completed(duration) = self.kind {
            self.value = duration;
        }
        let Some(start) = self.start else { return };
        self.value = start.elapsed();
        if !window_running(window) {
            self.task = None;
            return;
        }
        if self.task.is_some() {
            return;
        }
        let interval = if matches!(self.kind, ElapsedKind::Thinking) {
            1_000
        } else {
            60_000
        };
        self.task = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                let elapsed_ms = start.elapsed().as_millis() as u64;
                let delay = interval - elapsed_ms % interval;
                smol::Timer::after(Duration::from_millis(delay)).await;
                if view
                    .update_in(cx, |view, _, cx| {
                        view.value = start.elapsed();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}

impl Render for Elapsed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        static TABULAR: LazyLock<FontFeatures> =
            LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
        div()
            .flex_none()
            .font_features(TABULAR.clone())
            .child(elapsed_text(self.locale, self.value, self.kind))
    }
}

#[cfg(windows)]
fn animation_effects() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut enabled = windows::core::BOOL::default();
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut windows::core::BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    result.is_ok() && enabled.as_bool()
}

#[cfg(not(windows))]
fn animation_effects() -> bool {
    true
}

#[derive(Clone, Copy)]
pub(super) enum Dots {
    Work(Hsla),
    Thinking,
}

pub(super) struct Pulse {
    dots: Dots,
    opacity: f32,
    task: Option<Task<()>>,
    _window: [Subscription; 2],
}

impl Pulse {
    pub(super) fn new(
        key: impl Into<ElementId>,
        dots: Dots,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let entity = visible_leaf(key.into(), window, cx, |window, cx| {
            let mut view = Self {
                dots,
                opacity: 1.,
                task: None,
                _window: observe_window(window, cx, Self::update_window),
            };
            view.update_window(window, cx);
            view
        });
        entity.update(cx, |view, _| view.dots = dots);
        entity
    }

    fn update_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !window_running(window) || !animation_effects() {
            if self.task.take().is_some() {
                self.opacity = 1.;
                cx.notify();
            }
            return;
        }
        if self.task.is_some() {
            return;
        }
        self.task = Some(cx.spawn_in(window, async move |view, cx| {
            let start = Instant::now();
            loop {
                smol::Timer::after(STATUS_PULSE_FRAME).await;
                let angle = start.elapsed().as_secs_f32() / STATUS_PULSE_PERIOD.as_secs_f32()
                    * std::f32::consts::TAU;
                if view
                    .update_in(cx, |view, _, cx| {
                        view.opacity = 0.68 + 0.32 * angle.cos();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}

impl Render for Pulse {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let dots = div().flex_none().opacity(self.opacity);
        match self.dots {
            Dots::Work(color) => dots.size(STATUS_DOT_SIZE).rounded_full().bg(color),
            Dots::Thinking => dots.child("…"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_labels_use_the_granularity_of_their_state() {
        let ja = Locale::JAPANESE;
        let elapsed = |seconds, kind| elapsed_text(ja, Duration::from_secs(seconds), kind);
        assert_eq!(elapsed(3, ElapsedKind::Thinking), "");
        assert_eq!(elapsed(12, ElapsedKind::Thinking), "12秒");
        assert_eq!(elapsed(72, ElapsedKind::Thinking), "1分12秒");
        assert_eq!(elapsed(3_959, ElapsedKind::Working), "1時間5分");
        assert_eq!(elapsed(779, ElapsedKind::Approval), "承認待ち · 12分");
        assert_eq!(
            elapsed(779, ElapsedKind::Completed(Duration::from_secs(779))),
            "12分で完了"
        );
    }

    #[test]
    fn server_clock_clamps_future_timestamps() {
        let clock = ServerClock::sample(1_000);
        assert_eq!(clock.elapsed(i64::MAX), Duration::ZERO);
        assert!(clock.elapsed(0) >= Duration::from_secs(1));
    }
}
