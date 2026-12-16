use std::collections::HashSet;

use anyhow::{ensure, Context, Result};
use fuzukue_reading::deck::{Deck, Editor, MAX_ITEMS};
use serde::{Deserialize, Deserializer};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    version: u32,
    edits: Vec<Edit>,
}

// Omission means "leave unchanged". Reject explicit null just like a wrong type.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    slide: String,
    item: String,
    #[serde(default, deserialize_with = "present")]
    x: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    y: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    w: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    h: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    rotate: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    crop: Option<[f64; 4]>,
    #[serde(default, deserialize_with = "present")]
    group: Option<String>,
    #[serde(default, deserialize_with = "present")]
    text: Option<String>,
}

pub(super) fn apply(deck: Deck, json: &str) -> Result<Deck> {
    let patch: Patch = serde_json::from_str(json).context("invalid slide patch")?;
    ensure!(patch.version == 1, "expected patch version 1");
    ensure!(
        (1..=MAX_ITEMS).contains(&patch.edits.len()),
        "expected 1–{MAX_ITEMS} edits"
    );

    let mut editor = Editor::new(deck)?;
    editor.change(|next| {
        let mut seen = HashSet::new();
        for (index, edit) in patch.edits.into_iter().enumerate() {
            edit.apply(next, &mut seen)
                .with_context(|| format!("edit {}", index + 1))?;
        }
        Ok(())
    })?;
    Ok(editor.into_deck())
}

impl Edit {
    fn apply(self, deck: &mut Deck, seen: &mut HashSet<(String, String)>) -> Result<()> {
        let slide = deck
            .slides
            .iter_mut()
            .find(|s| s.id == self.slide)
            .context("unknown slide id")?;
        let item = slide
            .items
            .iter_mut()
            .find(|i| i.id == self.item)
            .context("unknown item id")?;
        ensure!(seen.insert((self.slide, self.item)), "repeated target");
        ensure!(
            self.x.is_some()
                || self.y.is_some()
                || self.w.is_some()
                || self.h.is_some()
                || self.rotate.is_some()
                || self.crop.is_some()
                || self.group.is_some()
                || self.text.is_some(),
            "empty edit"
        );
        item.x = self.x.unwrap_or(item.x);
        item.y = self.y.unwrap_or(item.y);
        item.w = self.w.unwrap_or(item.w);
        item.h = self.h.unwrap_or(item.h);
        item.rotate = self.rotate.unwrap_or(item.rotate);
        if let Some(group) = self.group {
            item.group = group;
        }
        if let Some(crop) = self.crop {
            item.crop = Some(crop);
        }
        if let Some(text) = self.text {
            ensure!(
                matches!(item.kind.as_str(), "text" | "note" | "math"),
                "text requires a text, note or math item"
            );
            ensure!(
                !slide.extra.contains_key("study")
                    || !matches!(item.id.as_str(), "source" | "rights" | "locator"),
                "cannot rewrite study attribution or rights"
            );
            item.text = text;
        }
        Ok(())
    }
}
