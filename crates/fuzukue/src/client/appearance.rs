use std::path::Path;

use gpui_kit::{
    component::{Theme, ThemeMode},
    App, Window,
};
use serde::{Deserialize, Serialize};

use super::{fonts, preferences};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    fn load(path: &Path) -> Option<Self> {
        preferences::load(path)
    }

    fn save(self, path: &Path) -> anyhow::Result<()> {
        preferences::save(path, &self)
    }

    fn mode(self) -> ThemeMode {
        match self {
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
        }
    }
}

pub(super) fn restore(window: &mut Window, cx: &mut App) {
    if let Some(appearance) = Appearance::load(&super::client_state_dir().join("appearance.json")) {
        Theme::change(appearance.mode(), Some(window), cx);
        fonts::theme_changed(cx);
    }
    fonts::restore(cx);
}

pub(super) fn select(appearance: Appearance, window: &mut Window, cx: &mut App) {
    if let Err(error) = appearance.save(&super::client_state_dir().join("appearance.json")) {
        eprintln!("Could not save appearance: {error:#}");
    }
    Theme::change(appearance.mode(), Some(window), cx);
    fonts::theme_changed(cx);
}

#[cfg(test)]
#[test]
fn saved_appearance_round_trips() -> anyhow::Result<()> {
    let profile = tempfile::tempdir()?;
    let path = profile.path().join("client/appearance.json");
    assert_eq!(Appearance::load(&path), None);
    for appearance in [Appearance::Dark, Appearance::Light] {
        appearance.save(&path)?;
        assert_eq!(Appearance::load(&path), Some(appearance));
    }
    Ok(())
}
