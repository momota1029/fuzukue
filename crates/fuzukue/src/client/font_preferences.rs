use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub(super) const SIZES: [u8; 7] = [12, 14, 16, 18, 20, 22, 24];

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct FontChoice {
    pub(super) family: Option<String>,
    pub(super) size: Option<u8>,
}

#[derive(Default, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub(super) ui: FontChoice,
    pub(super) editing: FontChoice,
}

impl Preferences {
    pub(super) fn path(profile: &Path) -> PathBuf {
        profile.join("fonts.json")
    }

    pub(super) fn load(profile: &Path) -> Option<Self> {
        super::preferences::load(&Self::path(profile))
    }
}
