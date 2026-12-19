use super::*;

impl Runner {
    pub(super) async fn verify_split_tex(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        let folder = dir.join("原稿");
        fs::create_dir_all(folder.join("章"))?;
        let master = "\\documentclass{ltjsarticle}\n\\begin{document}\n\
                      \\input{章/概要} % \\input{除外}\n\\end{document}\n";
        let body = "観測地点の水温を記録した。\n\\input{未着}\n\\input{測定}\n\\input{付録}\n\
                    平均を $x+1$ とする。\n";
        let child = folder.join("章/測定.tex");
        fs::write(&child, body)?;
        // A listed file that cannot be read as text must block fallback.
        let unreadable = folder.join("付録.tex");
        fs::write(&unreadable, [0xff])?;
        let unreadable_time = fs::metadata(&unreadable)?.modified()?;
        let mut untouched = Vec::new();
        for (name, text) in [
            ("main.tex", master),
            (
                "章/概要.tex",
                "\\input% 観測記録\n{測定}\n\\input 共通.tex\n",
            ),
            ("共通.tex", "比較対象は $y=3$ である。\n"),
            ("章/共通.tex", "別の章の資料。\n"),
            ("章/付録.tex", "同名の別原稿。\n"),
            ("除外.tex", "コメント内の指示。\n"),
        ] {
            let path = folder.join(name);
            fs::write(&path, text)?;
            let time = fs::metadata(&path)?.modified()?;
            untouched.push((path, text, time));
        }

        // Files uses absolute environment locators. Keep that identity
        // when opening the file for editing through a desk pin.
        self.resize_scenario(cx, 1200., 860.).await?;
        self.focus_editor_window(cx).await?;
        self.click(cx, "title-add")?;
        self.click(cx, "open-files-main")?;
        for id in [
            "files-main-root-0",
            "files-main-row-原稿",
            "files-main-row-main.tex",
        ] {
            self.wait_visible(cx, id).await?;
            self.click(cx, id)?;
        }
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.capture(cx, "paper-input-files.png")?;
        self.desk_pin_file(cx, "main.tex").await?;
        self.click(cx, "workspace-home")?;
        self.desk_open(cx, 0).await?;
        self.wait_editor(cx, "environment manuscript", |v, cx| {
            v.is_editable_text()
                && v.shot_working_source(cx) == master
                && v.shot_tex_segments()
                    .is_some_and(|segments| segments.iter().any(|s| s.3 == child.to_str()))
        })
        .await?;
        self.capture(cx, "paper-input-preview.png")?;
        let manuscript = self
            .update(cx, |v, _, cx| {
                v.active_document()?.ok()?.read(cx).shot_manuscript()
            })?
            .context("Missing environment manuscript")?;
        ensure!(
            self.update(cx, |_, _, cx| {
                let source = manuscript.read(cx).source();
                source.contains("比較対象")
                    && !source.contains("別の章")
                    && !source.contains("同名の別原稿")
                    && !source.contains("コメント内の指示")
            })?,
            "Selected the wrong sibling"
        );
        let start = self.wait_tex_fragment(cx, "観").await?;
        cx.update_window(self.handle, |_, window, cx| {
            crate::shot::click_at(window, cx, start.center())
        })?;
        self.key(cx, "ctrl-home")?;
        self.paste_editor(cx, "朝の")?;
        self.wait_editor(cx, "insert at the start of the child", |v, cx| {
            v.has_unsaved_changes(cx)
                && v.shot_working_source(cx) == master
                && v.shot_manuscript()
                    .is_some_and(|m| m.read(cx).source().contains("朝の観測"))
        })
        .await?;
        let bounds = self.wait_tex_fragment(cx, "$x+1$").await?;
        let left = point(bounds.left() + bounds.size.width / 4., bounds.center().y);
        cx.update_window(self.handle, |_, window, cx| {
            crate::shot::click_at(window, cx, left)
        })?;
        self.wait_editor(cx, "edit nested math", |v, cx| {
            v.shot_tex_state(cx) == Some((Some("$x+1$"), ""))
        })
        .await?;
        self.wait_tex_fragment(cx, "$y=3$").await?;
        self.capture(cx, "paper-input-math.png")?;
        self.paste_editor(cx, "2")?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "undo nested math", |v, cx| {
            v.shot_tex_state(cx) == Some((Some("$x+1$"), ""))
        })
        .await?;
        self.key(cx, "ctrl-y")?;
        self.key(cx, "ctrl-home")?;
        self.wait_tex_fragment(cx, "$2x+1$").await?;
        ensure!(fs::read_to_string(&child)? == body);
        self.key(cx, "ctrl-s")?;
        self.wait_editor(cx, "save only nested child", |v, cx| {
            !v.saving() && !v.has_unsaved_changes(cx) && v.shot_working_source(cx) == master
        })
        .await?;
        ensure!(fs::read_to_string(&child)? == format!("朝の{}", body.replace("$x", "$2x")));
        ensure!(
            fs::read(&unreadable)? == [0xff]
                && fs::metadata(&unreadable)?.modified()? == unreadable_time
        );
        for (path, text, time) in untouched {
            ensure!(
                fs::read_to_string(&path)? == text && fs::metadata(&path)?.modified()? == time,
                "Unexpected change to {}",
                path.display()
            );
        }
        self.capture(cx, "paper-input-saved.png")
    }
}
