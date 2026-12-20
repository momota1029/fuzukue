//! The launcher waits for this local choice before starting any servers.
//! A connection to an existing server never passes through this window.
use anyhow::{bail, Result};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, Theme, ThemeMode,
    },
    div,
    prelude::*,
    px, rgb, size, Bounds, Context, Window, WindowBounds, WindowOptions,
};

pub(super) fn choose(availability: &str) -> Result<()> {
    // Do not start a WSL VM merely to show this screen. The launcher
    // checks its backend only after the user asks for that workspace.
    let (offer, availability) = if let Some(status) = availability.strip_prefix("offer-") {
        (Some(false), status)
    } else if let Some(status) = availability.strip_prefix("include-") {
        (Some(true), status)
    } else {
        (None, availability)
    };
    let available = match availability {
        "local" => Some(tr!("v3-start-local")),
        "windows" => Some(tr!("v3-start-windows")),
        "wsl" => Some(tr!("v3-start-wsl")),
        "both" => Some(tr!("v3-start-both")),
        "missing" => None,
        _ => bail!("unknown server availability"),
    };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_quit_mode(gpui_kit::QuitMode::LastWindowClosed);
            let bounds = Bounds::centered(
                None,
                size(px(536.), px(if offer.is_some() { 420. } else { 340. })),
                cx,
            );
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    is_resizable: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("Fuzukue v3");
                    Theme::change(ThemeMode::Light, Some(window), cx);
                    cx.new(|_| Choice { available, offer })
                },
            )
            .expect("open chat selection");
        });
    Ok(())
}

struct Choice {
    available: Option<&'static str>,
    offer: Option<bool>,
}

impl Render for Choice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let both = self.offer == Some(true);
        let mut places = h_flex().gap_2();
        if self.offer.is_some() {
            for (id, title, include) in [("win", "Windows", false), ("dual", "Windows + WSL", true)]
            {
                places = places.child(
                    Button::new(id)
                        .label(title)
                        .when(include == both, |b| b.primary())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.offer = Some(include);
                            cx.notify();
                        })),
                );
            }
        }
        v_flex()
            .size_full()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x223c38))
            .p_6()
            .gap_3()
            .child(
                div()
                    .text_size(px(13.))
                    .font_semibold()
                    .text_color(rgb(0x126759))
                    .child("Fuzukue v3"),
            )
            .child(
                div()
                    .text_size(px(21.))
                    .font_semibold()
                    .child(tr!("v3-start-heading")),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .whitespace_normal()
                    .child(tr!("v3-start-explain")),
            )
            .when(self.offer.is_some(), |d| d.child(places))
            .child(
                div()
                    .rounded_md()
                    .bg(rgb(0xeff6f4))
                    .p_3()
                    .text_size(px(13.))
                    .whitespace_normal()
                    .child(if both {
                        tr!("v3-start-paired")
                    } else {
                        self.available.unwrap_or_else(|| tr!("v3-start-missing"))
                    }),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("choose-demo")
                            .label(tr!("v3-start-demo"))
                            .on_click(move |_, _, cx| {
                                println!("FUZUKUE_CHAT=demo{}", if both { "+wsl" } else { "" });
                                cx.quit();
                            }),
                    )
                    .child(
                        Button::new("choose-codex")
                            .primary()
                            .label(tr!("v3-start-codex"))
                            .disabled(self.available.is_none() && !both)
                            .on_click(move |_, _, cx| {
                                println!("FUZUKUE_CHAT=codex{}", if both { "+wsl" } else { "" });
                                cx.quit();
                            }),
                    ),
            )
    }
}
