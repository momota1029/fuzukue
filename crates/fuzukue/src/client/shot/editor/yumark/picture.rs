//! Exercise native file-drop, persistent workspace copy and normal editor history.
use anyhow::{ensure, Context as _, Result};
use gpui_kit::{point, AppContext as _, AsyncApp, ExternalPaths, FileDropEvent, PlatformInput};

use super::Runner;

impl Runner {
    pub(super) async fn verify_picture(&self, cx: &mut AsyncApp, slides: &str) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("図.png");
        let image = image::RgbImage::from_fn(320, 240, |x, y| {
            let t = x as f32 / 320.;
            let y = y as f32 / 240.;
            let line = 0.76 - 2.25 * t * (1. - t);
            image::Rgb(if (line - y).abs() < 0.012 {
                [202, 85, 59]
            } else if y > line {
                [32, 108, 118]
            } else {
                [230, 245, 245]
            })
        });
        image.save(&path)?;
        self.click(cx, "yumark-edit-slides")?;
        let original = self.yumark_page(cx, 0, false).await?;
        let bounds = self
            .editor_bounds(cx, "yumark-sheet")?
            .context("Missing slide")?;
        let position = point(
            bounds.left() + bounds.size.width * (540. / 720.),
            bounds.top() + bounds.size.width * (180. / 720.),
        );
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let paths = ExternalPaths([path].into_iter().collect());
            for event in [
                FileDropEvent::Entered { position, paths },
                FileDropEvent::Pending { position },
                FileDropEvent::Submit { position },
            ] {
                window.dispatch_event(PlatformInput::FileDrop(event), cx);
            }
        })?;
        let mut placed = slides.to_string();
        let at = slides
            .find("\n}\n\n\\slide")
            .context("Missing end of slide")?
            + 1;
        placed.insert_str(
            at,
            "\n\n\\place(x=420, y=90, width=240, height=180, wrap=false){\\image(\"図.png\")}\n\n",
        );
        self.wait_editor(cx, "image inserted on slide", |v, cx| {
            v.shot_working_source(cx).contains("\\image(")
        })
        .await?;
        let source = self
            .update(cx, |client, _, cx| {
                Some(
                    client.tabs[client.active_tab?]
                        .viewer
                        .as_ref()?
                        .read(cx)
                        .shot_working_source(cx),
                )
            })?
            .unwrap();
        ensure!(
            source == placed,
            "Wrong placement: {:?}",
            source.lines().find(|s| s.contains("\\image("))
        );
        drop(dir);
        let painted = self.yumark_page(cx, 0, false).await?;
        ensure!(
            painted.as_bytes(0) != original.as_bytes(0),
            "No image on slide"
        );
        self.capture(cx, "yumark-picture.png")?;
        let end = self.drag_curve(cx, (420, 90), (455, 118)).await?;
        self.release_panel(cx, end)?;
        let moved = placed.replace(
            "x=420, y=90, width=240, height=180, wrap=false",
            "x=455, y=118, width=240, height=180, wrap=false",
        );
        self.wait_editor(cx, "moving imported image", |v, cx| {
            v.shot_working_source(cx) == moved
        })
        .await?;
        ensure!(
            self.yumark_page(cx, 0, false).await?.as_bytes(0) != painted.as_bytes(0),
            "Image did not move"
        );
        for (key, text, page) in [
            ("ctrl-z", placed.as_str(), &painted),
            ("ctrl-z", slides, &original),
            ("ctrl-y", &placed, &painted),
            ("ctrl-z", slides, &original),
        ] {
            self.key(cx, key)?;
            self.wait_editor(cx, "image history", |v, cx| {
                v.shot_working_source(cx) == text
            })
            .await?;
            ensure!(
                self.yumark_page(cx, 0, false).await?.as_bytes(0) == page.as_bytes(0),
                "Image history failed at {key}"
            );
        }
        self.click(cx, "yumark-show-source")?;
        Ok(())
    }
}
