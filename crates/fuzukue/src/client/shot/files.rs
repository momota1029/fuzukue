use anyhow::{ensure, Context as _, Result};
use gpui_kit::{component::WindowExt as _, px, AppContext as _, AsyncApp};

use super::Runner;

impl Runner {
    pub(super) async fn verify_files(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "client startup", |view| {
            !view.fetching && !view.tab_busy
        })
        .await?;
        self.capture_font_settings(cx)?;
        let folder =
            std::env::var("FUZUKUE_SHOT_FILES_DIR").context("Missing Files fixture directory")?;
        let main_folder = format!("files-main-row-{folder}");
        let right_folder = format!("files-right-row-{folder}");
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-files-main")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        self.wait_visible(cx, &main_folder).await?;
        self.click(cx, &main_folder)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-row-field-notes10.txt")
            .await?;

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id| {
                window
                    .shot_element_bounds(id)
                    .with_context(|| format!("Missing {id}"))
            };
            let first = bounds("files-main-row-Archive")?;
            let second = bounds("files-main-row-field-notes2.txt")?;
            let third = bounds("files-main-row-field-notes10.txt")?;
            ensure!(
                first.top() < second.top() && second.top() < third.top(),
                "Expected folders first and natural name order"
            );
            for target in [
                first,
                second,
                third,
                bounds("files-main-refresh")?,
                bounds("files-main-columns")?,
                bounds("files-main-path")?,
            ] {
                ensure!(
                    target.size.height >= px(44.) && target.size.width >= px(44.),
                    "Expected a 44 px touch target"
                );
            }
            Ok::<_, anyhow::Error>(())
        })??;

        self.click(cx, "files-main-row-field-notes2.txt")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.click(cx, "files-main-refresh")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.capture(cx, "files-main.png")?;

        self.click(cx, "files-main-preview-other")?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.wait_visible(cx, "files-right-root-0").await?;
        self.click(cx, "files-right-root-0")?;
        self.wait_visible(cx, &right_folder).await?;
        self.tap(cx, &right_folder)?;
        self.wait_visible(cx, "files-right-row-field-notes2.txt")
            .await?;
        self.tap(cx, "files-right-row-field-notes2.txt")?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.assert_visible(cx, "files-main-preview-text", true)?;
        self.capture(cx, "files-right.png")?;

        self.click(cx, "files-right-close")?;
        self.tap(cx, "files-main-columns")?;
        self.wait_visible(cx, "files-main-font").await?;
        self.tap(cx, "files-main-font")?;
        self.tap(cx, "font-pane-family")?;
        self.tap(cx, "font-pane-family-option-1")?;
        self.tap(cx, "font-pane-size")?;
        self.tap(cx, "font-pane-size-option-5")?;
        ensure!(self.update(cx, |view, _, cx| {
            view.files_panes
                .main()
                .and_then(|pane| pane.read(cx).font().size())
                == Some(px(20.))
        })?);
        self.update(cx, |_, window, cx| window.close_dialog(cx))?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.capture(cx, "files-font-override.png")
    }

    fn capture_font_settings(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "title-settings")?;
        let controls = [
            "font-ui-family",
            "font-ui-size",
            "font-editing-family",
            "font-editing-size",
        ];
        self.scroll_settings_to(cx, &controls)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            for id in controls {
                let size = window
                    .shot_element_bounds(id)
                    .with_context(|| format!("Missing {id}"))?
                    .size;
                ensure!(size.width >= px(44.) && size.height >= px(44.));
            }
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "global-font-settings.png")?;
        self.update(cx, |_, window, cx| window.close_dialog(cx))
    }
}
