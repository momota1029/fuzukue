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
            let bounds = Bounds::centered(None, size(px(536.), px(340.)), cx);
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
                    cx.new(|_| Choice(available))
                },
            )
            .expect("open chat selection");
        });
    Ok(())
}

struct Choice(Option<&'static str>);

impl Render for Choice {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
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
            .child(
                div()
                    .rounded_md()
                    .bg(rgb(0xeff6f4))
                    .p_3()
                    .text_size(px(13.))
                    .whitespace_normal()
                    .child(self.0.unwrap_or_else(|| tr!("v3-start-missing"))),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("choose-demo")
                            .label(tr!("v3-start-demo"))
                            .on_click(|_, _, cx| {
                                println!("FUZUKUE_CHAT=demo");
                                cx.quit();
                            }),
                    )
                    .child(
                        Button::new("choose-codex")
                            .primary()
                            .label(tr!("v3-start-codex"))
                            .disabled(self.0.is_none())
                            .on_click(|_, _, cx| {
                                println!("FUZUKUE_CHAT=codex");
                                cx.quit();
                            }),
                    ),
            )
    }
}
