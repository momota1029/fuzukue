//! Two client processes, one disposable profile. The server and all files are synthetic.
use super::super::{posted_messages, sidebar_resize::mouse_drag};
use super::*;
use serde_json::Value;

const LEMMA: &str = r"Lemma 3. $V_n \leq 2/n$.
Proof. Let $X_1,\ldots,X_n$ be independent with variance at most 2.
For the variance of their mean, independence gives
$V_n = n^{-2} \sum_{i=1}^n \mathrm{Var}(X_i) \leq 2/n$.";

// Page two has only a short example near the top.
pub(super) const EXAMPLE: gpui_pdf::ReadingPosition = gpui_pdf::ReadingPosition {
    y: 0.04,
    ..PAPER_POSITION
};

impl Runner {
    fn drag_card(&self, cx: &mut AsyncApp, from: &str, to: &str) -> Result<()> {
        cx.update_window(self.handle, |_, w, cx| {
            w.draw(cx).clear(cx);
            let center = |key: &str| {
                w.shot_element_bounds(key)
                    .with_context(|| format!("Missing drag target {key}"))
                    .map(|b| b.center())
            };
            let (start, end) = (center(from)?, center(to)?);
            mouse_drag(w, cx, start, end, |_, cx| {
                ensure!(cx.has_active_drag(), "No drag from {from}");
                Ok(())
            })
        })?
    }

    pub(super) fn desk_layout(&self, cx: &mut AsyncApp) -> Result<Value> {
        self.update(cx, |v, _, _| v.research.layout_snapshot())
    }

    pub(super) async fn choose_move(
        &self,
        cx: &mut AsyncApp,
        trigger: &str,
        option: &str,
    ) -> Result<()> {
        self.scroll_area_to(cx, "desk-home", &[trigger])?;
        self.tap(cx, trigger)?;
        self.wait_visible(cx, option).await?;
        self.tap(cx, option)
    }

    pub(super) async fn drag_file(
        &self,
        cx: &mut AsyncApp,
        name: &str,
        count: usize,
    ) -> Result<()> {
        let key = format!("files-main-row-{name}");
        self.wait_visible(cx, &key).await?;
        self.drag_card(cx, &key, "workspace-home")?;
        self.wait(cx, "Files drag adds one shortcut", |v| {
            v.research.resources().len() == count
        })
        .await
    }

    pub(in crate::shot) fn group_source(
        &self,
        cx: &mut AsyncApp,
        root: &Path,
        paper: bool,
    ) -> Result<(
        crate::document_content::DocumentFile,
        std::ops::Range<usize>,
    )> {
        let (path, quote) = if paper {
            (PAPER, LEMMA)
        } else {
            (SPEC, "A nested scope adds one level.")
        };
        let path = root.join(path);
        let file = self
            .update(cx, |v, _, _| {
                v.research.resources().iter().find_map(|pin| match pin {
                    Resource::File { file } if Path::new(&file.locator.relative_path) == path => {
                        Some(file.clone())
                    }
                    _ => None,
                })
            })?
            .context("missing pinned source")?;
        let text = fs::read_to_string(path)?;
        let start = text.find(quote).context("missing example passage")?;
        Ok((file, start..start + quote.len()))
    }

    pub(super) async fn create_desk_group(
        &self,
        cx: &mut AsyncApp,
        name: &str,
        index: usize,
    ) -> Result<()> {
        self.scroll_area_to(cx, "desk-home", &["desk-new-group"])?;
        self.click(cx, "desk-new-group")?;
        self.wait_visible(cx, "desk-group-name").await?;
        self.paste_editor(cx, name)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, &format!("desk-group-{index}"))
            .await?;
        ensure!(self.desk_layout(cx)?["groups"][index]["name"] == name);
        Ok(())
    }

    pub(in crate::shot) async fn start_groups(&self, cx: &mut AsyncApp) -> Result<()> {
        self.focus_editor_window(cx).await?;
        ensure!(self.update(cx, |v, _, _| v.threads.is_empty()
            && v.tabs.is_empty()
            && v.research.resources().is_empty())?);
        ensure!(self.desk_layout(cx)?["groups"] == serde_json::json!([]));
        self.capture(cx, "groups-empty.png")?;
        self.desk_memo(cx).await?;
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        prepare_projects(&root)?;
        fs::write(root.join(SUITE), "use scope_example::resolve;\n\n#[test]\nfn nested_scopes() {\n    for depth in 0..18 {\n        assert_eq!(resolve(depth), depth + 1);\n    }\n}\n")?;
        // The PDF is a separate reference. The working manuscript has another lemma.
        let paper = root.join(PAPER);
        let draft =
            fs::read_to_string(&paper)?.replace(r"\newpage", &format!("{LEMMA}\n\\newpage"));
        fs::write(&paper, draft)?;
        self.pin_projects(cx, true).await?;
        self.resize_scenario(cx, 1280., 1560.).await?;
        for (i, name) in ["Yulang", "mm-CLT"].iter().enumerate() {
            self.create_desk_group(cx, name, i).await?;
        }
        self.drag_card(cx, "desk-open-pin-0", "desk-group-0")?;
        ensure!(self.desk_layout(cx)?["groups"][0]["cards"][0]["resource"]["kind"] == "folder");
        // Place the proof before the source, then move the source up via keyboard.
        for index in [2, 2, 3, 4] {
            self.choose_move(cx, &format!("desk-move-pin-{index}"), "desk-to-0")
                .await?;
        }
        self.click(cx, "desk-move-pin-2")?;
        self.wait_visible(cx, "desk-up").await?;
        self.leave_desk_controls(cx)?;
        self.key(cx, "down")?;
        self.key(cx, "enter")?;
        for index in 5..8 {
            self.choose_move(cx, &format!("desk-move-pin-{index}"), "desk-to-1")
                .await?;
        }
        self.drag_card(cx, "desk-open-pin-7", "desk-open-pin-5")?;
        self.check_order(
            cx,
            &root,
            &[REPO, SOURCE, PROOF, SPEC, SUITE, PAPER, NOTES, PDF],
        )?;
        self.choose_move(cx, "desk-move-writing-0", "desk-to-1")
            .await?;
        let layout = self.desk_layout(cx)?;
        ensure!(layout["groups"][1]["cards"][3]["resource"]["kind"] == "memo");
        ensure!(layout["loose"] == serde_json::json!([]));
        // A phone-sized view can move an item to the other named group without
        // scrolling past both lists. Moving the last item back restores the order.
        self.resize_scenario(cx, 420., 960.).await?;
        self.scroll_area_to(cx, "desk-home", &["desk-switch-1"])?;
        self.tap(cx, "desk-switch-1")?;
        self.drag_card(cx, "desk-open-pin-4", "desk-switch-2")?;
        ensure!(self.desk_layout(cx)?["groups"][1]["cards"][4] == layout["groups"][0]["cards"][4]);
        self.tap(cx, "desk-switch-2")?;
        self.drag_card(cx, "desk-open-pin-8", "desk-switch-1")?;
        ensure!(self.desk_layout(cx)? == layout);
        self.tap(cx, "desk-switch-0")?;
        self.switch_projects(cx, &root, true).await?;
        ensure!(self.desk_layout(cx)? == layout);
        self.scroll_area_to(cx, "desk-home", &["desk-questions"])?;
        ensure!(self.update(cx, |v, _, _| v.threads.is_empty())?);
        Ok(())
    }

    // Interleave the two workflows. Closing each tab makes the second process
    // recover the saved location, independently of any live editor state.
    async fn switch_projects(&self, cx: &mut AsyncApp, root: &Path, day: bool) -> Result<()> {
        self.resize_scenario(cx, 1280., 960.).await?;
        let stage = if day { "day" } else { "return" };
        for (index, path) in [
            (1, SOURCE),
            (5, PAPER),
            (2, PROOF),
            (6, NOTES),
            (3, SPEC),
            (7, PDF),
            (4, SUITE),
        ] {
            let file = root.join(path);
            if path == PDF {
                self.desk_open(cx, index).await?;
                if day {
                    self.wait_editor(cx, "synthetic PDF", |viewer, cx| {
                        viewer
                            .remote_pdf()
                            .is_some_and(|pdf| pdf.read(cx).page_ready(0))
                    })
                    .await?;
                    self.set_pdf_anchor(cx, EXAMPLE).await?;
                } else {
                    self.check_pdf_anchor(cx, EXAMPLE).await?;
                }
                self.capture(
                    cx,
                    if day {
                        "groups-page-day.png"
                    } else {
                        "groups-page.png"
                    },
                )?;
            } else {
                self.desk_text(cx, index, &file).await?;
                if path == PAPER {
                    // The first projection is read-only while includes are loading.
                    // Place the caret only in the final, editable manuscript.
                    self.wait_editor(cx, "complete manuscript projection", |v, _| {
                        v.shot_tex_segments().is_some()
                    })
                    .await?;
                    self.wait_visible(cx, "sudare").await?;
                    if day {
                        self.click(cx, "sudare")?;
                        self.key(cx, "ctrl-end")?;
                    }
                    self.check_paper_caret(cx).await?;
                } else {
                    self.check_project_line(cx, root, path, day).await?;
                }
                self.capture(
                    cx,
                    &format!(
                        "groups-{stage}-{}.png",
                        file.file_name().unwrap().to_string_lossy()
                    ),
                )?;
            }
            self.click(cx, "workspace-home")?;
            self.close_project_tab(cx, &file).await?;
        }
        Ok(())
    }

    async fn place_active_questions(&self, cx: &mut AsyncApp, chats: &[String]) -> Result<()> {
        self.resize_scenario(cx, 1280., 1560.).await?;
        self.scroll_area_to(cx, "desk-home", &["overview-active"])?;
        self.click(cx, "overview-active")?;
        for (index, chat) in chats.iter().enumerate() {
            let i = self
                .update(cx, |v, _, _| {
                    v.research
                        .overview_rows()
                        .iter()
                        .filter(|r| r.activity.running > 0)
                        .position(|r| &r.thread_id == chat)
                })?
                .context("missing active question")?;
            if index == 0 {
                let source = format!("overview-open-{i}");
                self.scroll_area_to(cx, "desk-home", &[&source, "desk-group-0"])?;
                self.drag_card(cx, &source, "desk-group-0")?;
            } else {
                self.choose_move(cx, &format!("overview-move-{i}"), "desk-to-1")
                    .await?;
            }
            let state = self.desk_layout(cx)?;
            let last = state["groups"][index]["cards"]
                .as_array()
                .unwrap()
                .last()
                .unwrap();
            ensure!(
                last["type"] == "question" && last["thread"] == *chat,
                "wrong group after question move"
            );
        }
        Ok(())
    }

    pub(in crate::shot) async fn pin_working_questions(
        &self,
        cx: &mut AsyncApp,
        chats: &[String],
    ) -> Result<()> {
        self.place_active_questions(cx, chats).await?;
        let before = self.desk_layout(cx)?;
        fs::write(
            self.output.join("active-layout.json"),
            serde_json::to_vec(&before)?,
        )?;
        self.capture_groups(cx, "active", 6, 5).await?;
        self.scroll_area_to(cx, "desk-home", &["desk-questions"])?;
        Ok(())
    }

    pub(in crate::shot) async fn arrange_groups(
        &self,
        cx: &mut AsyncApp,
        chats: &[String],
    ) -> Result<()> {
        let before: Value =
            serde_json::from_slice(&fs::read(self.output.join("active-layout.json"))?)?;
        ensure!(
            self.desk_layout(cx)? == before,
            "new messages or worker results reordered the desk"
        );
        self.capture_groups(cx, "updated", 6, 5).await?;
        self.place_active_questions(cx, chats).await?;
        self.scroll_area_to(cx, "desk-home", &["overview-results"])?;
        self.click(cx, "overview-results")?;
        let i = self
            .update(cx, |v, _, _| {
                v.research
                    .overview_rows()
                    .iter()
                    .filter(|r| r.activity.results > 0)
                    .position(|r| r.thread_id == chats[1])
            })?
            .context("missing manuscript result")?;
        let result = format!("overview-result-{i}");
        self.scroll_area_to(cx, "desk-home", &[&result, "desk-group-1"])?;
        self.drag_card(cx, &result, "desk-group-1")?;
        let layout = self.desk_layout(cx)?;
        let artifact = &layout["groups"][1]["cards"][6];
        ensure!(
            artifact["type"] == "result"
                && artifact["thread"] == chats[1]
                && artifact["id"] == before["groups"][1]["cards"][4]["id"],
            "result drag {artifact}"
        );
        for i in 0..2 {
            let saved = before["groups"][i]["cards"].as_array().unwrap();
            let cards = layout["groups"][i]["cards"].as_array().unwrap();
            ensure!(cards.len() == 7 && cards.starts_with(saved));
        }
        ensure!(layout["loose"].as_array().unwrap().is_empty());
        self.capture_groups(cx, "day", 7, 7).await?;
        ensure!(self.desk_layout(cx)? == layout);
        fs::write(
            self.output.join("day-layout.json"),
            serde_json::to_vec(&layout)?,
        )?;
        Ok(())
    }

    async fn capture_groups(
        &self,
        cx: &mut AsyncApp,
        stage: &str,
        left: usize,
        right: usize,
    ) -> Result<()> {
        for (width, suffix, focus) in [
            (1280., "", 0),
            (420., "-narrow", 1),
            (420., "-narrow-research", 2),
        ] {
            self.resize_scenario(cx, width, 960.).await?;
            self.scroll_area_to(cx, "desk-home", &["desk-questions"])?;
            if focus != 0 {
                self.tap(cx, &format!("desk-switch-{focus}"))?;
                self.wait_visible(cx, &format!("desk-group-{}", focus - 1))
                    .await?;
                self.assert_visible(cx, &format!("desk-group-{}", 2 - focus), false)?;
            }
            self.leave_desk_controls(cx)?;
            for (theme, label) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("desk-{stage}{suffix}-{label}.png"))?;
                self.update(cx, |_, w, _| {
                    let bounds = |name: &str| {
                        w.shot_element_bounds(name)
                            .with_context(|| format!("Missing {name} in {stage}{suffix}"))
                    };
                    for id in [
                        "desk-add",
                        "desk-new-group",
                        "desk-questions",
                        "desk-resume",
                    ] {
                        let b = bounds(id)?;
                        ensure!(
                            b.left() >= px(0.)
                                && b.right() <= w.viewport_size().width
                                && b.size.height >= px(44.),
                            "{id} at {b:?}"
                        );
                    }
                    if focus == 0 {
                        let a = bounds("desk-group-0")?;
                        let b = bounds("desk-group-1")?;
                        ensure!(
                            a.top() == b.top()
                                && a.right() < b.left()
                                && (a.size.width - b.size.width).abs() <= px(1.),
                            "uneven groups {a:?} {b:?}"
                        );
                    } else {
                        for i in 0..=2 {
                            let b = bounds(&format!("desk-switch-{i}"))?;
                            ensure!(
                                b.size.width >= px(44.)
                                    && b.size.height >= px(44.)
                                    && b.right() <= w.viewport_size().width
                            );
                        }
                    }
                    for (g, start, count) in [(0, 0, left), (1, left, right)] {
                        if focus != 0 && focus != g + 1 {
                            continue;
                        }
                        let header = bounds(&format!("desk-group-{g}"))?;
                        let mut bottom = header.bottom();
                        for i in start..start + count {
                            let row = bounds(&format!("desk-slot-{i}"))?;
                            ensure!(
                                row.left() == header.left()
                                    && row.right() == header.right()
                                    && row.top() >= bottom
                                    && row.size.height >= px(58.)
                                    && row.bottom() <= w.viewport_size().height,
                                "Misaligned slot {i} at {row:?} under {header:?}"
                            );
                            bottom = row.bottom();
                            let resource = if g == 0 {
                                (i < 5).then_some(i)
                            } else {
                                (i - start < 4).then_some(i - start + 5)
                            };
                            let (open, menu, remove) = if let Some(j) = resource {
                                (
                                    format!("desk-open-pin-{j}"),
                                    format!("desk-move-pin-{j}"),
                                    format!("desk-remove-{j}"),
                                )
                            } else {
                                (
                                    format!("desk-link-{i}"),
                                    format!("desk-move-link-{i}"),
                                    format!("desk-unpin-{i}"),
                                )
                            };
                            ensure!(
                                bounds(&open)?.right() <= bounds(&menu)?.left()
                                    && bounds(&menu)?.right() <= bounds(&remove)?.left()
                                    && bounds(&remove)?.right() <= row.right()
                                    && bounds(&menu)?.size.height >= px(44.),
                                "Clipped controls for {open}"
                            );
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                })??;
            }
        }
        self.tap(cx, "desk-switch-0")?;
        self.wait_visible(cx, "desk-group-0").await?;
        self.resize_scenario(cx, 1280., 960.).await?;
        self.update(cx, |_, w, cx| select(Appearance::Light, w, cx))?;
        Ok(())
    }

    pub(in crate::shot) async fn return_to_groups(
        &self,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "overview after restart", |v| {
            v.research.overview_ready() && v.research.overview_rows().len() == 4
        })
        .await?;
        let day: Value = serde_json::from_slice(&fs::read(self.output.join("day-layout.json"))?)?;
        ensure!(day == self.desk_layout(cx)?, "changed placement at restart");
        self.capture_groups(cx, "return", 7, 7).await?;
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        self.switch_projects(cx, &root, false).await?;
        let q = &day["groups"][0]["cards"][5];
        let artifact = &day["groups"][1]["cards"][6];
        let thread = artifact["thread"].as_str().unwrap().to_owned();
        let result = artifact["result"].as_str().unwrap().to_owned();
        let original = q["thread"].as_str().unwrap();
        ensure!(original != thread);
        self.resize_scenario(cx, 420., 960.).await?;
        for (switch, slot, chat, question, evidence) in [
            (1, 5, original, q, "resolver-suite"),
            (
                2,
                11,
                thread.as_str(),
                &day["groups"][1]["cards"][4],
                "lemma-3-bound",
            ),
        ] {
            self.tap(cx, &format!("desk-switch-{switch}"))?;
            let id = format!("desk-link-{slot}");
            self.scroll_area_to(cx, "desk-home", &[&id])?;
            self.click(cx, &id)?;
            self.wait(cx, "question in the original chat", |v| {
                v.research.ready()
                    && v.research
                        .shown_evidence(chat, question["id"].as_str().unwrap())
                        .is_some_and(|(_, name)| name == evidence)
            })
            .await?;
            self.click(cx, "desk-back")?;
            self.wait_visible(cx, &id).await?;
            self.assert_visible(cx, &format!("desk-group-{}", 2 - switch), false)?;
        }
        self.tap(cx, "desk-switch-0")?;
        self.resize_scenario(cx, 1280., 960.).await?;
        self.scroll_area_to(cx, "desk-home", &["desk-link-13"])?;
        self.click(cx, "desk-link-13")?;
        self.wait(cx, "same artifact and chat after restart", |v| {
            v.selected.as_ref() == Some(&thread)
                && v.research.jump.is_none()
                && v.results
                    .get(&(thread.clone(), result.clone()))
                    .is_some_and(|s| s.contains('3'))
        })
        .await?;
        self.wait_visible(cx, "work-result").await?;
        self.capture(cx, "groups-result.png")?;
        self.click(cx, "workspace-home")?;
        ensure!(
            day == self.desk_layout(cx)?,
            "opening a pin changed the layout"
        );
        self.choose_move(cx, "desk-group-menu-1", "desk-dissolve")
            .await?;
        let layout = self.desk_layout(cx)?;
        ensure!(
            layout["groups"].as_array().unwrap().len() == 1
                && layout["loose"] == day["groups"][1]["cards"]
        );
        self.scroll_area_to(cx, "desk-home", &["desk-unpin-13"])?;
        self.tap(cx, "desk-unpin-13")?;
        ensure!(self.desk_layout(cx)?["loose"].as_array().unwrap().len() == 6);
        ensure!(fs::read(root.join(PDF))? == MANUSCRIPT_PDF && root.join(REPO).is_dir());
        for path in [SOURCE, PROOF, SPEC, SUITE, NOTES, PAPER] {
            ensure!(root.join(path).is_file(), "lost {path}");
        }
        let Response::Result { result: stored } = wire::command(
            address,
            &Request::GetResult {
                thread_id: thread.clone(),
                result_id: result.clone(),
            },
        )
        .await?
        else {
            bail!("Unpinning lost the original artifact")
        };
        let expected = serde_json::to_string_pretty(&stored)?;
        ensure!(
            self.update(cx, |v, _, _| v
                .results
                .get(&(thread.clone(), result.clone()))
                == Some(&expected))?,
            "Artifact changed after unpinning"
        );
        for chat in [original, thread.as_str()] {
            ensure!(posted_messages(address, chat).await?.len() == 2);
        }
        self.desk_open(cx, 8).await?;
        self.wait(cx, "original memo after dissolve", |v| {
            v.tabs.iter().any(|tab| {
                tab.memo
                    .as_ref()
                    .is_some_and(|m| m.saved_text() == "Morning notes\nA private memo body")
            })
        })
        .await
    }
}
