//! 数式プレビューとエディターの連携。

pub(crate) mod editor;
mod render;

use gpui_kit::App;
use render::MathHost;

pub(super) use render::{
    chat_extensions, extensions, extensions_with_macros, manuscript_extensions, MathScale,
};

pub(super) fn init(cx: &mut App) {
    if !cx.has_global::<MathHost>() {
        cx.set_global(MathHost {
            ui_font: crate::appearance::ui_font,
            code_font: crate::appearance::code_font,
            unknown_macros: |names| tr!("paper-math-unknown-macros", names = names.join(", ")),
        });
    }
    render::init(cx);
}

#[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
mod selection_tests;
