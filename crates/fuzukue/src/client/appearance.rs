use std::{fs, path::Path};

use gpui_kit::{
    component::{Theme, ThemeMode},
    App, Window,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }

    fn save(self, path: &Path) -> anyhow::Result<()> {
        let directory = path.parent().expect("appearance settings directory");
        fs::create_dir_all(directory)?;
        let file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(file.as_file(), &self)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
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
    }
}

pub(super) fn select(appearance: Appearance, window: &mut Window, cx: &mut App) {
    if let Err(error) = appearance.save(&super::client_state_dir().join("appearance.json")) {
        eprintln!("Could not save appearance: {error:#}");
    }
    Theme::change(appearance.mode(), Some(window), cx);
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
