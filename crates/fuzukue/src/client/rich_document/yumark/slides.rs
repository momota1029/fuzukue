//! A slide is a contiguous range of already typeset pages. Navigation keeps
//! physical page indices for the source map, placement and deferred layout.
use std::sync::Arc;

use anyhow::{ensure, Result};
use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
struct Slide {
    title: String,
    #[serde(default)]
    insertions: Vec<usize>,
    first: usize,
    end: usize,
}

#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub(super) struct Slides(Arc<[Slide]>);

// A newer response can be waiting on the wire, or the most recent build
// could have failed. Follow the last displayed slide, not the worker's book.
#[derive(Default)]
pub(super) struct Anchor {
    page: usize,
    step: Option<(usize, usize)>,
}

impl Anchor {
    pub fn at(displayed: Option<&Slides>, page: usize) -> Self {
        let step = displayed.and_then(|slides| slides.step(page));
        Self { page, step }
    }

    pub fn resolve(self, slides: &Slides) -> usize {
        if let Some((index, step)) = self.step {
            if let Some(slide) = slides.0.get(index) {
                return slide.first + step.min(slide.end - slide.first - 1);
            }
        }
        self.page
    }
}

impl Slides {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn validate(&self, pages: usize) -> Result<()> {
        let mut next = 0;
        for slide in self.0.iter() {
            ensure!(
                slide.first == next && slide.first < slide.end && slide.end <= pages,
                "Invalid Yumark slide range"
            );
            next = slide.end;
        }
        ensure!(next == 0 || next == pages, "Incomplete Yumark slide list");
        Ok(())
    }

    pub fn index(&self, page: usize) -> usize {
        self.0.partition_point(|s| s.end <= page)
    }

    fn step(&self, page: usize) -> Option<(usize, usize)> {
        let index = self.index(page);
        Some((index, page - self.0.get(index)?.first))
    }

    pub(super) fn insertion(&self, page: usize) -> Option<usize> {
        let (index, step) = self.step(page)?;
        let slide = &self.0[index];
        (slide.insertions.len() == slide.end - slide.first).then(|| slide.insertions[step])
    }

    pub fn final_step(&self, page: usize) -> usize {
        self.0.get(self.index(page)).map_or(page, |s| s.end - 1)
    }

    pub fn counter(&self, page: usize, pages: usize) -> String {
        let Some((index, step)) = self.step(page) else {
            return format!("{} / {pages}", page + 1);
        };
        let slide = &self.0[index];
        format!(
            "{} / {} · {} / {}",
            index + 1,
            self.0.len(),
            step + 1,
            slide.end - slide.first
        )
    }
}

impl Viewer {
    pub(super) fn turn_yumark(&mut self, frame: Request, index: usize, cx: &mut Context<Self>) {
        let Some(preview) = self.yumark_mut() else {
            return;
        };
        if matches!(
            preview.turn_page(frame, index),
            Status::Applied | Status::Queued
        ) {
            cx.notify();
        }
    }

    pub(super) fn toggle_slide_list(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.yumark_mut() else {
            return;
        };
        if !preview.ready() {
            return;
        }
        let Some(page) = preview.page.as_ref().filter(|p| !p.slides.is_empty()) else {
            return;
        };
        preview.show_slides = !preview.show_slides;
        if preview.show_slides {
            preview
                .slide_scroll
                .scroll_to_item(page.slides.index(page.index));
        }
        cx.notify();
    }
}

impl Preview {
    pub(super) fn slide_list(
        &self,
        locale: Locale,
        cx: &Context<Viewer>,
    ) -> Option<impl IntoElement> {
        let page = self.page.as_ref()?;
        if !self.show_slides || page.slides.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let slides = &page.slides.0;
        let active = page.slides.index(page.index);
        let enabled = self.ready();
        let frame = self.requested;
        let row_height = crate::sizes::ROW_HEIGHT;
        let rows = slides.iter().enumerate().map(|(i, slide)| {
            let title = if slide.title.trim().is_empty() {
                locale.text("editor-yumark-untitled").to_owned()
            } else {
                slide.title.clone()
            };
            let number = (i + 1).to_string();
            let first = slide.first;
            let mut args = fuzukue_i18n::FluentArgs::new();
            args.set("count", slide.end - first);
            let steps = locale.format("editor-yumark-steps", &args);
            h_flex()
                .id(format!("yumark-slide-{i}"))
                .role(Role::Button)
                .aria_label(format!("{number} {title} {steps}"))
                .w_full()
                .h(row_height)
                .flex_none()
                .gap_2()
                .px_3()
                .text_sm()
                .text_color(theme.foreground)
                .when(i == active, |row| row.bg(theme.accent).font_semibold())
                .when(!enabled, |row| row.opacity(0.6))
                .when(enabled, |row| {
                    let hover = theme.muted;
                    row.cursor_pointer().hover(move |r| r.bg(hover)).on_click(
                        cx.listener(move |this, _, _, cx| this.turn_yumark(frame, first, cx)),
                    )
                })
                .child(div().min_w(px(22.)).text_color(theme.link).child(number))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(steps),
                )
        });
        Some(
            div()
                .id("yumark-slide-list")
                .relative()
                .w_full()
                .h(row_height * slides.len().min(5) as f32)
                .flex_none()
                .bg(theme.background)
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .id("yumark-slide-rows")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.slide_scroll)
                        .children(rows),
                )
                .child(
                    Scrollbar::new(&self.slide_scroll)
                        .id("yumark-slide-scrollbar")
                        .viewport_from_layout(),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn edits_preserve_slide_and_step_and_clamp_within_the_slide() {
        let before: Slides = serde_json::from_value(json!([
            {"title":"", "first":0, "end":1},
            {"title":"", "first":1, "end":4},
            {"title":"", "first":4, "end":5}
        ]))
        .unwrap();
        let after: Slides = serde_json::from_value(json!([
            {"title":"", "first":0, "end":3},
            {"title":"", "first":3, "end":5},
            {"title":"", "first":5, "end":6}
        ]))
        .unwrap();
        let targets = [0, 1, 2, 3, 4].map(|page| Anchor::at(Some(&before), page).resolve(&after));
        assert_eq!(targets, [0, 3, 4, 4, 5]);
        assert_eq!(Anchor::at(None, 2).resolve(&after), 2);
        assert_eq!(Anchor::at(Some(&before), 1).resolve(&Slides::default()), 1);
    }

    #[test]
    fn stages_follow_page_boundaries_without_affecting_articles() {
        let slides: Slides = serde_json::from_value(json!([
            {"title":"One", "first":0, "end":2},
            {"title":"Two", "first":2, "end":3}
        ]))
        .unwrap();
        slides.validate(3).unwrap();
        assert_eq!(slides.counter(0, 3), "1 / 2 · 1 / 2");
        assert_eq!(slides.counter(1, 3), "1 / 2 · 2 / 2");
        assert_eq!(slides.counter(2, 3), "2 / 2 · 1 / 1");
        assert_eq!(Slides::default().counter(1, 3), "2 / 3");
        assert!(slides.validate(2).is_err());
        assert!(slides.validate(4).is_err());
        for first in [0, 2, 3] {
            let slides: Slides = serde_json::from_value(json!([
                {"title":"", "first":0, "end":1},
                {"title":"", "first":first, "end":3}
            ]))
            .unwrap();
            assert!(slides.validate(3).is_err());
        }
    }
}
