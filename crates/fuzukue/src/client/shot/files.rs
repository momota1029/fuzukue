use anyhow::{Context as _, Result, ensure};
use gpui_kit::{
    AppContext as _, AsyncApp,
    component::{ActiveTheme as _, WindowExt as _},
    point, px,
};

use super::{Runner, click_at};
use crate::{fonts, sizes::TOUCH_TARGET};

impl Runner {
    pub(super) async fn verify_folder_actions(&self, cx: &mut AsyncApp) -> Result<()> {
        let notes = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?).join("Notes");
        let archive = notes.join("Archive");
        self.wait(cx, "folder menu startup", |client| client.tabs_available()).await?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.wait_visible(cx, "new-workspace-file").await?;
        self.capture(cx, "dev-folder-menu.png")?;
        self.click(cx, "open-folder")?;
        self.wait_document_button(cx, "folder-root-1").await?;
        self.hover(cx, "folder-root-1")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.assert_visible(cx, "folder-row-1-source.md", false)?;
        self.hover(cx, "folder-row-1-Notes")?;
        self.wait_visible(cx, "folder-row-2-Notes/Archive").await?;
        self.capture(cx, "dev-folder-open.png")?;
        self.click(cx, "folder-here-2")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.wait(cx, "saved folder overview", |client| client.files_panes.main_active).await?;
        self.wait_visible(cx, "files-main-row-existing.md").await?;
        self.verify_open_file(cx).await?;
        self.click(cx, "sidebar-folder-menu")?;
        self.wait_visible(cx, "new-workspace-file").await?;
        self.capture(cx, "dev-folder-sidebar.png")?;
        self.click(cx, "new-workspace-file")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.assert_visible(cx, "folder-root-2", false)?;
        self.assert_visible(cx, "folder-here-0", false)?;
        self.assert_visible(cx, "folder-picker-1", false)?;
        self.capture(cx, "dev-folder-root.png")?;
        self.hover(cx, "folder-root-0")?;
        self.wait_visible(cx, "folder-row-1-Notes/Archive").await?;
        self.assert_visible(cx, "folder-row-1-Notes/existing.md", false)?;
        self.hover(cx, "folder-row-1-Notes/Archive")?;
        self.wait_visible(cx, "folder-row-2-Notes/Archive/Drafts").await?;
        cx.update_window(self.handle, |_, window, _| {
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            let root = bounds("folder-picker-0")?;
            let child = bounds("folder-picker-1")?;
            let grandchild = bounds("folder-picker-2")?;
            let anchor = bounds("sidebar-folder-menu")?;
            ensure!(root.left() == anchor.right() && root.top() == anchor.top());
            ensure!(root.right() == child.left() && child.right() == grandchild.left());
            ensure!(grandchild.right() <= window.viewport_size().width - gpui_kit::component::window_paddings(window).right);
            ensure!(child.top() == bounds("folder-root-0")?.top());
            ensure!(grandchild.top() == bounds("folder-row-1-Notes/Archive")?.top());
            ensure!(bounds("folder-here-1")?.bottom() == bounds("folder-row-1-Notes/Archive")?.top());
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dev-folder-new.png")?;
        self.click(cx, "folder-here-2")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.wait_visible(cx, "file-create-name").await?;
        self.paste_editor(cx, "existing.md")?;
        self.capture(cx, "dev-folder-name.png")?;
        self.click(cx, "file-create-submit")?;
        self.wait_visible(cx, "file-create-error").await?;
        self.capture(cx, "dev-folder-error.png")?;
        ensure!(std::fs::read_to_string(archive.join("existing.md"))? == "untouched");
        self.click(cx, "file-create-name")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "résumé.rs")?;
        self.key(cx, "enter")?;
        self.wait(cx, "new source tab", |client| !client.tab_busy && client.tabs.iter().any(|tab| {
            tab.document.as_ref().is_some_and(|doc| doc.locator.relative_path == "Notes/Archive/résumé.rs")
        })).await?;
        ensure!(std::fs::read(archive.join("résumé.rs"))?.is_empty());
        self.wait_visible(cx, "dismiss-file-notice").await?;
        self.wait_visible(cx, "document-source-editor").await?;
        self.capture(cx, "dev-folder-created.png")?;
        self.click(cx, "dismiss-file-notice")?;
        self.click(cx, "document-source-editor")?;
        self.paste_editor(cx, "fn main() {}")?;
        self.click(cx, "save-document-source")?;
        self.wait(cx, "source saved through Toryo", |_| {
            std::fs::read_to_string(archive.join("résumé.rs")).is_ok_and(|text| text.trim() == "fn main() {}")
        }).await?;
        self.click(cx, "sidebar-folder-menu")?;
        self.wait_visible(cx, "open-folder").await?;
        self.click(cx, "open-folder")?;
        self.wait_document_button(cx, "folder-root-1").await?;
        self.tap(cx, "folder-root-1")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        // Reach the workspace itself by keyboard from the main menu.
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "new-workspace-file")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.key(cx, "up")?;
        self.key(cx, "right")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.key(cx, "left")?;
        self.assert_visible(cx, "folder-picker-1", false)?;
        self.key(cx, "right")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "file-create-name").await?;
        self.paste_editor(cx, "image.png")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "dismiss-file-notice").await?;
        self.wait(cx, "new image tab", |client| !client.tab_busy && client.tabs.iter().any(|tab| {
            tab.document.as_ref().is_some_and(|doc| doc.locator.relative_path == "image.png")
        })).await?;
        ensure!(std::fs::read(notes.parent().unwrap().join("image.png"))?.is_empty());
        self.capture(cx, "dev-folder-uneditable.png")?;
        Ok(())
    }

    async fn verify_open_file(&self, cx: &mut AsyncApp) -> Result<()> {
        // Fit the registered roots and three directory listings side by side.
        let previous = self.update(cx, |_, window, _| {
            let previous = window.viewport_size();
            window.resize(gpui_kit::size(px(1320.), px(800.)));
            previous
        })?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-file")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.assert_visible(cx, "folder-picker-1", false)?;
        self.capture(cx, "dev-file-roots.png")?;
        // The saved Notes folder sorts after the fixture-toryo project.
        self.hover(cx, "folder-root-1")?;
        self.wait_visible(cx, "folder-row-1-Notes/Archive").await?;
        self.assert_visible(cx, "folder-here-1", false)?;
        self.hover(cx, "folder-row-1-Notes/Archive")?;
        let drafts = "folder-row-2-Notes/Archive/Drafts";
        self.wait_visible(cx, drafts).await?;
        for hidden in [".lake", "target", "node_modules", "output"] {
            self.assert_visible(cx, &format!("folder-row-2-Notes/Archive/{hidden}"), false)?;
        }
        cx.update_window(self.handle, |_, window, _| {
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            ensure!(bounds("folder-picker-0")?.right() == bounds("folder-picker-1")?.left());
            ensure!(bounds("folder-picker-1")?.right() == bounds("folder-picker-2")?.left());
            ensure!(bounds("folder-picker-2")?.top() == bounds("folder-row-1-Notes/Archive")?.top());
            let existing = bounds("folder-row-2-Notes/Archive/existing.md")?;
            ensure!(bounds(drafts)?.bottom() == existing.top());
            ensure!(existing.bottom() == bounds("folder-row-2-Notes/Archive/summary.md")?.top());
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dev-file-open.png")?;
        self.hover(cx, drafts)?;
        let file = "folder-row-3-Notes/Archive/Drafts/main.tex";
        self.wait_visible(cx, file).await?;
        self.assert_visible(cx, "folder-picker-3-more", true)?;
        self.capture(cx, "dev-file-deep.png")?;
        self.click(cx, file)?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.wait(cx, "nested TeX tab", |client| !client.tab_busy && client.active_tab
            .and_then(|index| client.tabs.get(index))
            .is_some_and(|tab| tab.viewer.is_some() && tab.document.as_ref()
                .is_some_and(|doc| doc.locator.relative_path == "Notes/Archive/Drafts/main.tex"))).await?;
        self.wait_visible(cx, "document-tex-preview").await?;
        self.capture(cx, "dev-file-opened.png")?;
        self.update(cx, |_, window, _| window.resize(previous))?;

        self.search(cx, "").await?;
        let focus = self.update(cx, |_, window, cx| window.focused(cx))?.context("Missing search focus")?;
        self.key(cx, "ctrl-o")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.key(cx, "up")?;
        self.key(cx, "right")?;
        self.wait_visible(cx, "folder-row-1-Notes/Archive").await?;
        self.key(cx, "right")?;
        self.wait_visible(cx, drafts).await?;
        self.key(cx, "right")?;
        self.wait_visible(cx, file).await?;
        let last = "folder-row-3-Notes/Archive/Drafts/note63.md";
        self.assert_visible(cx, last, false)?;
        self.key(cx, "up")?;
        self.wait_visible(cx, last).await?;
        self.assert_visible(cx, file, false)?;
        self.assert_visible(cx, "folder-picker-3-up", true)?;
        self.key(cx, "right")?;
        self.assert_visible(cx, "folder-picker-3", true)?;
        self.assert_visible(cx, "folder-picker-4", false)?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        ensure!(self.update(cx, |_, window, _| focus.is_focused(window))?, "Escape lost search focus");
        self.click(cx, "open-document")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.tap(cx, "folder-root-1")?;
        self.wait_visible(cx, "folder-row-1-Notes/existing.md").await?;
        self.key(cx, "up")?;
        self.key(cx, "enter")?;
        self.wait(cx, "saved folder file opened from search", |client| !client.sidebar_search.visible
            && client.active_tab.and_then(|index| client.tabs.get(index)).and_then(|tab| tab.document.as_ref())
                .is_some_and(|doc| doc.locator.relative_path == "Notes/existing.md")).await?;
        Ok(())
    }

    pub(super) async fn verify_files(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "client startup", |view| {
            !view.fetching && !view.tab_busy
        })
        .await?;
        // Leave room for the listing and preview in both panes, including
        // the column headers after changing the fonts below.
        self.resize_scenario(cx, 1280., 900.).await?;
        self.capture_font_settings(cx)?;
        let folder =
            std::env::var("FUZUKUE_SHOT_FILES_DIR").context("Missing Files fixture directory")?;
        let main_folder = format!("files-main-row-{folder}");
        let right_folder = format!("files-right-row-{folder}");
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-files-main")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let root = window
                .shot_element_bounds("files-main-root-0")
                .context("Missing Files root")?;
            let grip = window
                .shot_element_bounds("sidebar-divider")
                .context("Missing sidebar grip")?;
            let edge = point(root.left() + px(2.), root.center().y);
            ensure!(edge.x > grip.center().x && edge.x < grip.right());
            click_at(window, cx, edge);
            Ok::<_, anyhow::Error>(())
        })??;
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
            let row = bounds("files-sidebar-row")?;
            let close = bounds("files-sidebar-close")?;
            ensure!(row.right() == bounds("sidebar-divider-line")?.right());
            ensure!(close.right() == bounds("sidebar-divider")?.left());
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
                bounds("files-sidebar-tab")?,
                close,
            ] {
                ensure!(
                    target.size.height >= TOUCH_TARGET && target.size.width >= TOUCH_TARGET,
                    "Expected a 44 px touch target"
                );
            }
            Ok::<_, anyhow::Error>(())
        })??;

        // Starting at the first file, Up selects the folder. Down must
        // return to the file before Enter opens its text preview.
        self.click(cx, "files-main-row-field-notes2.txt")?;
        self.key(cx, "up")?;
        self.key(cx, "down")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.click(cx, "files-main-refresh")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.capture(cx, "files-main.png")?;

        self.click(cx, "files-main-preview-other")?;
        self.wait_visible(cx, "files-right-preview-text")
            .await
            .context("Opening the main preview in the right Files pane")?;
        self.wait_visible(cx, "files-right-root-0").await?;
        self.click(cx, "files-right-root-0")?;
        self.wait_visible(cx, &right_folder).await?;
        self.tap(cx, &right_folder)?;
        // Open a different file so the two panes must keep separate previews.
        let right_file = "files-right-row-field-notes10.txt";
        self.wait_visible(cx, right_file).await?;
        self.capture(cx, "files-right-listing.png")?;
        // GPUI delivers a synthetic tap as a mouse click on X11. Open the
        // selection explicitly instead of relying on a double tap across lists.
        self.tap(cx, right_file)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-right-preview-text")
            .await
            .context("Opening a file from the right Files pane listing")?;
        self.assert_visible(cx, "files-main-preview-text", true)?;
        self.capture(cx, "files-right.png")?;

        self.tap(cx, "files-right-columns")?;
        self.wait_visible(cx, "files-right-font").await?;
        self.tap(cx, "files-right-font")?;
        self.tap(cx, "font-pane-size")?;
        self.tap(cx, "font-pane-size-option-1")?;
        self.update(cx, |_, window, cx| window.close_dialog(cx))?;
        self.tap(cx, "files-main-columns")?;
        self.wait_visible(cx, "files-main-font").await?;
        self.tap(cx, "files-main-font")?;
        self.tap(cx, "font-pane-family")?;
        self.tap(cx, "font-pane-family-option-1")?;
        self.tap(cx, "font-pane-size")?;
        self.tap(cx, "font-pane-size-option-5")?;
        ensure!(
            self.update(cx, |view, _, cx| {
                let panes = &view.files_panes;
                panes.main().and_then(|pane| pane.read(cx).font().size()) == Some(px(20.))
                    && panes.right().and_then(|pane| pane.read(cx).font().size()) == Some(px(12.))
                    && cx.theme().font_size == px(14.)
                    && fonts::editing(cx).size() == Some(px(18.))
            })?,
            "File pane fonts must be independent of each other and the global fonts"
        );
        self.update(cx, |_, window, cx| window.close_dialog(cx))?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.capture(cx, "files-font-override.png")?;
        self.click(cx, "files-right-close")?;
        self.click(cx, "files-main-preview-close")?;
        self.verify_files_reading(cx).await
    }

    async fn verify_files_reading(&self, cx: &mut AsyncApp) -> Result<()> {
        use crate::reading::{Anchor, Color, Notebook};
        use super::sidebar_resize::mouse_drag;

        self.resize_scenario(cx, 1440., 900.).await?;
        let open = |cx: &mut AsyncApp| -> Result<()> {
            self.click(cx, "files-main-row-main.pdf")?;
            self.key(cx, "enter")
        };
        self.wait_visible(cx, "files-main-row-main.pdf").await?;
        open(cx)?;
        self.wait_visible(cx, "pdf-page-image-0").await?;
        self.wait_visible(cx, "reading-term-0").await?;
        self.click(cx, "reading-term-0")?;
        self.wait_visible(cx, "reading-definition").await?;
        self.capture(cx, "files-reading-glossary.png")?;

        self.click(cx, "reading-section-2")?;
        self.wait_visible(cx, "reading-paragraph-2").await?;
        self.wait_visible(cx, "pdf-page-image-1").await?;
        self.capture(cx, "files-reading-section.png")?;
        self.click(cx, "pdf-prev")?;
        self.wait_visible(cx, "reading-paragraph-0").await?;
        self.click(cx, "pdf-next")?;
        self.wait_visible(cx, "reading-paragraph-1").await?;
        self.click(cx, "reading-prev")?;
        self.wait_visible(cx, "pdf-page-image-0").await?;

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let page = window.shot_element_bounds("pdf-page-image-0").context("first page")?;
            // The opening line of the synthetic letter-size note.
            let at = |x| point(page.left() + page.size.width * (x / 612.0),
                page.top() + page.size.width * (99.0 / 612.0));
            mouse_drag(window, cx, at(94_f32), at(210_f32), |_, _| Ok(()))
        })??;
        self.wait_visible(cx, "reading-color-2").await?;
        self.click(cx, "reading-color-2")?;
        self.wait_visible(cx, "reading-remove").await?;
        self.wait_visible(cx, "reading-mark-note").await?;
        self.click(cx, "reading-mark-note")?;
        self.click(cx, "reading-editor")?;
        let note = include_str!("../../../../../tests/fixtures/reading-companion/synthetic/note/local-note.txt").trim();
        self.paste_editor(cx, note)?;
        self.click(cx, "reading-save")?;
        self.assert_visible(cx, "reading-editor", false)?;
        self.click(cx, "files-main-preview-close")?;
        self.wait_visible(cx, "files-main-row-main.pdf").await?;
        let path = std::fs::read_dir(crate::client_state_dir().join("reading"))?
            .filter_map(Result::ok).map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .context("local reading notebook")?;
        let book: Notebook = serde_json::from_slice(&std::fs::read(path)?)?;
        let mark = book.entries.first().context("saved highlight")?;
        ensure!(matches!(&mark.anchor, Anchor::Quote { page: 1, quote, .. } if quote.contains("input")));
        ensure!(mark.note == note && mark.color == Color::Blue);
        open(cx)?;
        let restored = format!("pdf-hl-0-{}-0", mark.id);
        self.wait_visible(cx, &restored).await?;
        self.wait_visible(cx, "pdf-page-image-0").await?;
        self.click(cx, &restored)?;
        self.wait_visible(cx, "reading-selected").await?;
        self.capture(cx, "files-reading-restored.png")?;
        self.click(cx, "files-main-slides")?;
        self.wait_visible(cx, "slides-quote").await?;
        self.capture(cx, "files-slides-select.png")?;
        self.click(cx, "slides-quote")?;
        self.wait_visible(cx, "slides-change").await?;
        self.click(cx, "slides-box")?;
        self.click(cx, "slides-right")?;
        self.click(cx, "slides-fill")?;
        self.click(cx, "slides-undo")?;
        use crate::reading::slides::{Content, Deck, Origin};
        let saved = Deck::load(&crate::client_state_dir(), &book.source)?;
        ensure!(saved.slides.len() == 1);
        let first = &saved.slides[0];
        ensure!(matches!(&first.origin, Origin::Selection {
            anchor, annotation_id: Some(id)
        } if anchor == &mark.anchor && *id == mark.id));
        ensure!(matches!(first.items[2].content, Content::Box { filled: false }));
        ensure!(first.items[2].rect.x == 84);
        ensure!(!serde_json::to_string(&saved)?.contains(note));
        self.capture(cx, "files-slides-edit.png")?;
        self.click(cx, "slides-text")?;
        self.click(cx, "slides-input")?;
        self.paste_editor(cx, "Example overlay")?;
        self.click(cx, "slides-apply")?;
        let edited = Deck::load(&crate::client_state_dir(), &book.source)?;
        ensure!(edited.slides[0].items.last().and_then(|e| e.text()) == Some("Example overlay"));
        self.click(cx, "slides-undo")?;
        self.click(cx, "slides-add")?;
        self.click(cx, "slides-page")?;
        self.wait_visible(cx, "slides-export").await?;
        self.click(cx, "slides-export")?;
        self.wait_visible(cx, "slides-excluded").await?;
        self.capture(cx, "files-slides-review.png")?;
        self.assert_visible(cx, "slides-page-image", false)?;
        self.click(cx, "slides-included")?;
        self.wait_visible(cx, "slides-page-image").await?;
        self.capture(cx, "files-slides-background.png")?;
        self.click(cx, "slides-edit")?;
        self.click(cx, "slides-export")?;
        self.wait_visible(cx, "slides-excluded").await?;
        self.assert_visible(cx, "slides-page-image", false)?;
        self.click(cx, "slides-back")?;
        self.wait_visible(cx, "reading-selected").await?;

        self.click(cx, "files-main-preview-close")?;
        self.wait_visible(cx, "files-main-row-text-averages.txt").await?;
        self.click(cx, "files-main-row-text-averages.txt")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "reading-source-paragraph-1").await?;
        self.click(cx, "reading-source-paragraph-1")?;
        self.wait_visible(cx, "reading-paragraph-1").await?;
        self.click(cx, "reading-paragraph-note")?;
        self.click(cx, "reading-editor")?;
        self.paste_editor(cx, "a = b = 3")?;
        self.click(cx, "reading-save")?;
        self.assert_visible(cx, "reading-editor", false)?;
        self.capture(cx, "files-reading-text.png")?;
        self.resize_scenario(cx, 900., 950.).await?;
        self.wait_visible(cx, "reading-source-paragraph-1").await?;
        self.capture(cx, "files-reading-narrow.png")?;
        self.click(cx, "files-main-slides")?;
        self.wait_visible(cx, "slides-translation").await?;
        self.click(cx, "slides-translation")?;
        self.wait_visible(cx, "slides-change").await?;
        self.capture(cx, "files-slides-narrow.png")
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
        self.tap(cx, "font-ui-family")?;
        self.tap(cx, "font-ui-family-option-1")?;
        self.tap(cx, "font-ui-size")?;
        self.tap(cx, "font-ui-size-option-2")?;
        let ui_family = self.update(cx, |_, _, cx| cx.theme().font_family.clone())?;
        ensure!(
            self.update(cx, |_, _, cx| {
                cx.theme().font_size == px(14.)
                    && *fonts::editing(cx) == fonts::FontChoice::default()
            })?,
            "Changing the UI font changed the editor font"
        );
        self.scroll_settings_to(cx, &controls)?;
        self.tap(cx, "font-editing-family")?;
        self.tap(cx, "font-editing-family-option-2")?;
        self.tap(cx, "font-editing-size")?;
        self.tap(cx, "font-editing-size-option-4")?;
        ensure!(
            self.update(cx, |_, _, cx| {
                cx.theme().font_family == ui_family
                    && cx.theme().font_size == px(14.)
                    && fonts::editing(cx).size() == Some(px(18.))
            })?,
            "Changing the editor font changed the UI font"
        );
        self.capture(cx, "global-font-settings.png")?;
        self.update(cx, |_, window, cx| window.close_dialog(cx))
    }
}
