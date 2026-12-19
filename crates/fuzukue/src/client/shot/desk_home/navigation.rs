//! Same seven destinations and live editors for each route. The two workers are
//! the loopback peer's outstanding verification questions, never a provider.
mod day;
use super::book::{BOOK, FIRST, SECOND};
use super::*;
use crate::shot::{restart::new_memo, tabs::open_tabs};
use gpui_kit::{component::WindowExt as _, point, size, Bounds, WindowBounds};
use std::io::Write;

const CASES: [(usize, &str); 7] = [
    (1, "resolve.rs"),
    (4, "resolver_tests.rs"),
    (5, "Means.tex"),
    (7, "Means.pdf"),
    (9, "Part 01"),
    (10, "Part 02"),
    (3, "Scopes.md"),
];

impl Runner {
    async fn wait_work(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        self.wait(cx, &format!("selected tab {index}"), |v| {
            v.tabs_available() && !v.local_tab_active() && v.active_tab == Some(index)
        })
        .await
    }

    async fn choose_work(&self, cx: &mut AsyncApp, query: &str) -> Result<()> {
        self.key(cx, "ctrl-shift-o")?;
        self.wait_visible(cx, "workspace-query").await?;
        self.paste_editor(cx, query)?;
        self.wait_visible(cx, "workspace-result-0").await?;
        self.assert_visible(cx, "workspace-result-1", false)?;
        self.key(cx, "enter")?;
        self.assert_visible(cx, "workspace-switcher", false)
    }

    async fn navigation_shots(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        let widths = [
            (1280., ""),
            (1080., "-compact"),
            (980., "-default"),
            (870., "-icons"),
            (420., "-narrow"),
        ];
        for (width, suffix) in widths {
            if stage != "persistent" && !matches!(width, 1280. | 420.) {
                continue;
            }
            self.resize_scenario(cx, width, 960.).await?;
            self.leave_desk_controls(cx)?;
            if stage == "switcher" {
                self.tap(cx, "workspace-tabs")?;
                self.wait_visible(cx, "workspace-query").await?;
                self.paste_editor(cx, "chapter.md")?;
                self.wait_visible(cx, "workspace-result-1").await?;
                self.assert_visible(cx, "workspace-result-2", false)?;
            }
            self.capture(cx, &format!("nav-{stage}{suffix}.png"))?;
            self.update(cx, |v, w, _| -> Result<()> {
                let bounds = |id| {
                    w.shot_element_bounds(id)
                        .with_context(|| format!("Missing {id}"))
                };
                let title = bounds("client-title-bar")?;
                let mut top = title.bottom();
                if stage != "before" {
                    let (mut right, edge) = if width == 420. {
                        let row = bounds("workspace-navigation-row")?;
                        (row.left(), row.right())
                    } else {
                        (px(0.), w.viewport_size().width)
                    };
                    for id in ["workspace-home", "workspace-previous", "workspace-tabs"] {
                        let b = bounds(id)?;
                        ensure!(
                            b.size.width >= px(44.)
                                && b.size.height >= px(44.)
                                && b.left() >= right
                                && b.right() <= edge,
                            "{id} clipped at {width}: {b:?}"
                        );
                        right = b.right();
                        top = top.max(b.bottom());
                    }
                    if width >= 870. {
                        ensure!(
                            right < bounds("search-tabs")?.left(),
                            "Search covered at {width}"
                        );
                        ensure!(
                            bounds("title-drag")?.size.width > px(0.),
                            "Drag area lost at {width}"
                        );
                    }
                    if width == 870. {
                        ensure!(w.shot_element_bounds("workspace-tab-count").is_none());
                        ensure!(w.shot_element_bounds("workspace-caption").is_none());
                    } else if !matches!(stage, "home" | "switcher") {
                        let count = bounds("workspace-tab-count")?;
                        let caption = bounds("workspace-caption")?;
                        let previous = bounds("workspace-previous")?;
                        ensure!(caption.size.width > px(0.) && count.right() < caption.left());
                        ensure!(f32::from(caption.center().y - count.center().y).abs() <= 1.);
                        ensure!(f32::from(caption.center().y - previous.center().y).abs() <= 1.);
                    }
                }
                let visible = (0..v.tabs.len())
                    .filter(|i| {
                        w.shot_element_bounds(&format!("tab-{i}")).is_some_and(|b| {
                            b.top() >= top && b.bottom() <= w.viewport_size().height
                        })
                    })
                    .count();
                let mut log = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.output.join("navigation.tsv"))?;
                writeln!(
                    log,
                    "{stage}\t{width}\t{}\t{}\t{}\t{visible}",
                    f32::from(v.sidebar.width(w)),
                    f32::from(top - title.top()),
                    v.tabs.len()
                )?;
                Ok(())
            })??;
            if stage == "switcher" {
                self.key(cx, "escape")?;
                self.assert_visible(cx, "workspace-switcher", false)?;
            }
        }
        self.resize_scenario(cx, 1280., 960.).await
    }

    async fn navigation_chat(&self, cx: &mut AsyncApp, chat: &str) -> Result<()> {
        self.update(cx, |v, w, cx| v.open_conversation(chat.into(), w, cx))?;
        self.wait(cx, "live conversation", |v| {
            v.selected.as_deref() == Some(chat)
                && v.transcript.is_some()
                && v.watch.is_some()
                && v.tabs_available()
        })
        .await?;
        let input = self.update(cx, |v, _, _| v.drafts[chat].input.clone())?;
        let preedit =
            include_str!("../../../../../../tests/shots/fixtures/desk-preedit.txt").trim();
        self.update(cx, |_, w, cx| {
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, preedit, Some(1..1), w, cx);
            })
        })?;
        for key in ["ctrl-shift-h", "ctrl-shift-o", "ctrl-shift-f", "ctrl-tab"] {
            self.key(cx, key)?;
            ensure!(
                self.update(cx, |v, w, cx| v.selected.as_deref() == Some(chat)
                    && !w.has_active_dialog(cx)
                    && composing(&input, w, cx))?
            );
        }
        self.update(cx, |_, w, cx| {
            input.update(cx, |state, cx| state.unmark_text(w, cx))
        })?;
        for key in ["ctrl-b", "ctrl-shift-o", "escape", "ctrl-shift-o", "ctrl-b"] {
            self.key(cx, key)?;
            ensure!(
                self.update(cx, |v, _, cx| v.selected.as_deref() == Some(chat)
                    && v.watch.is_some()
                    && v.tab_session.is_some()
                    && input.read(cx).value() == preedit)?
            );
        }
        self.assert_visible(cx, "workspace-switcher", false)?;
        self.assert_visible(cx, "open-tabs", true)?;
        ensure!(self.update(cx, |_, w, cx| input.read(cx).focus_handle(cx).is_focused(w))?);
        self.click(cx, "workspace-home")?;
        self.key(cx, "ctrl-tab")?;
        self.wait(cx, "return to conversation draft", |v| {
            v.selected.as_deref() == Some(chat) && v.transcript.is_some() && v.tabs_available()
        })
        .await?;
        ensure!(
            self.update(cx, |_, w, cx| input.read(cx).focus_handle(cx).is_focused(w)
                && input.read(cx).value() == preedit)?
        );
        self.click(cx, "workspace-home")
    }

    pub(in crate::shot) async fn verify_navigation(
        &self,
        address: SocketAddr,
        chats: &[String],
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let dir = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        self.navigation_chat(cx, &chats[0]).await?;
        self.wait_visible(cx, "desk-heading").await?;
        Self::prepare_chapters(&dir)?;
        fs::write(dir.join(BOOK).join(book::READINGS), book::READINGS_TEXT)?;
        self.scroll_area_to(cx, "desk-home", &["desk-files"])?;
        self.click(cx, "desk-files")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        self.desk_enter_folder(cx, BOOK).await?;
        self.pin_chapters(cx).await?;
        self.desk_pin_file(cx, book::READINGS).await?;
        let files = self.update(cx, |v, _, _| v.files_panes.active)?;
        self.click(cx, "workspace-home")?;
        self.key(cx, "ctrl-tab")?;
        ensure!(files.is_some() && self.update(cx, |v, _, _| v.files_panes.active == files)?);
        self.click(cx, "workspace-home")?;
        self.create_desk_group(cx, BOOK, 2).await?;
        for i in [9, 10, 11] {
            self.choose_move(cx, &format!("desk-move-pin-{i}"), "desk-to-2")
                .await?;
        }
        for (pin, _) in CASES[6..].iter().chain(&CASES[..4]) {
            self.desk_open(cx, *pin).await?;
            if *pin == 7 {
                self.check_pdf_anchor(cx, groups::EXAMPLE).await?;
            }
            self.key(cx, "ctrl-shift-h")?;
        }
        self.edit_chapter(cx, &dir, &FIRST, 9).await?;
        // Temporary surfaces must not reopen the document or reset its edit.
        let origin = self.update(cx, |_, w, cx| w.focused(cx))?.context("chapter focus")?;
        self.tap(cx, "title-settings")?;
        self.wait_visible(cx, "global-settings-content").await?;
        self.key(cx, "escape")?;
        ensure!(self.update(cx, |_, w, _| origin.is_focused(w))?, "Settings lost editor focus");
        self.key(cx, "ctrl-k")?;
        self.wait_visible(cx, "search-back").await?;
        self.tap(cx, "search-back")?;
        ensure!(self.update(cx, |_, w, _| origin.is_focused(w))?, "Search lost editor focus");
        self.check_chapter(cx, &dir, &FIRST, true).await?;
        self.wait(cx, "document search completed", |v| v.tabs_available()).await?;
        self.click(cx, "workspace-home")?;
        self.edit_chapter(cx, &dir, &SECOND, 10).await?;
        // Keep the work set outside the viewport as well as the first page.
        let long_title = if self.update(cx, |v, _, _| v.locale.tag() == "ja")? {
            "名前解決の検証結果とスコープごとのテストケースを見直すための調査ノート"
        } else {
            "Field observations for reviewing name resolution and test cases for each scope"
        };
        for n in 1..=25 {
            let title = if n == 25 {
                long_title.to_owned()
            } else {
                format!("Field observation {n:02}")
            };
            new_memo(address, &format!("nav-{n}"), &title).await?;
        }
        self.update(cx, |v, w, cx| v.refresh_tabs(w, cx))?;
        self.wait(cx, "many open tabs", |v| {
            v.tabs_available() && v.tabs.len() >= 32
        })
        .await?;
        let order = open_tabs(address).await?;
        fs::write(self.output.join("routes.tsv"), "route\tactions\tretained\n")?;
        fs::write(
            self.output.join("nav-order.json"),
            serde_json::to_vec(&order)?,
        )?;
        fs::write(
            self.output.join("navigation.tsv"),
            "stage\twidth\tsidebar_px\theader_px\tserver_tabs\tvisible_rows\n",
        )?;
        let paths = [
            dir.join(SOURCE),
            dir.join(SUITE),
            dir.join(PAPER),
            dir.join(PDF),
            FIRST.path(&dir),
            SECOND.path(&dir),
            dir.join(SPEC),
        ];
        let indices = paths
            .iter()
            .map(|path| self.project_tab(cx, path))
            .collect::<Result<Vec<_>>>()?;
        let viewers = self.update(cx, |v, _, _| {
            indices
                .iter()
                .map(|&i| v.tabs[i].viewer.as_ref().unwrap().entity_id())
                .collect::<Vec<_>>()
        })?;
        self.update(cx, |v, _, cx| {
            v.shot_before_navigation = true;
            cx.notify();
        })?;
        self.navigation_shots(cx, "before").await?;
        self.update(cx, |v, _, cx| {
            v.shot_before_navigation = false;
            cx.notify();
        })?;
        self.navigation_shots(cx, "persistent").await?;
        for route in ["sidebar", "switcher", "desk"] {
            if route == "switcher" {
                self.key(cx, "ctrl-b")?;
                self.navigation_shots(cx, "hidden").await?;
                self.navigation_shots(cx, "switcher").await?;
                self.resize_scenario(cx, 420., 960.).await?;
                self.tap(cx, "workspace-tabs")?;
                self.wait_visible(cx, "workspace-query").await?;
                self.paste_editor(cx, "chapter.md")?;
                self.wait_visible(cx, "workspace-result-1").await?;
                self.key(cx, "down")?;
                self.key(cx, "up")?;
                self.key(cx, "enter")?;
                self.wait_work(cx, indices[4]).await?;
                self.check_chapter(cx, &dir, &FIRST, true).await?;
                self.tap(cx, "workspace-previous")?;
                self.wait_work(cx, indices[5]).await?;
                self.resize_scenario(cx, 1280., 960.).await?;
                let controls = |w: &Window| {
                    ["workspace-home", "workspace-previous", "workspace-tabs"]
                        .map(|id| w.shot_element_bounds(id))
                };
                let before = self.update(cx, |_, w, _| controls(w))?;
                self.choose_work(cx, long_title).await?;
                self.wait(cx, "tail memo", |v| {
                    v.tabs_available()
                        && v.active_tab.is_some_and(|i| {
                            v.tabs[i]
                                .memo
                                .as_ref()
                                .is_some_and(|m| m.saved_text() == long_title)
                        })
                })
                .await?;
                self.navigation_shots(cx, "long-title").await?;
                ensure!(self.update(cx, |_, w, _| controls(w))? == before);
                self.key(cx, "ctrl-tab")?;
                self.wait_work(cx, indices[5]).await?;
            }
            let start = self.actions.get();
            for case in [6, 0, 1, 2, 3, 4, 5] {
                let (pin, query) = CASES[case];
                let index = indices[case];
                match route {
                    "sidebar" => {
                        self.click(cx, &format!("tab-{index}"))?;
                    }
                    "switcher" => {
                        self.choose_work(cx, query).await?;
                    }
                    _ => {
                        self.click(cx, "workspace-home")?;
                        self.desk_open(cx, pin).await?;
                    }
                }
                self.wait_work(cx, index).await?;
                match case {
                    0 | 1 => {
                        self.check_project_line(cx, &dir, [SOURCE, SUITE][case], false)
                            .await?
                    }
                    2 => self.check_paper_caret(cx).await?,
                    3 => {
                        self.check_pdf_anchor(cx, groups::EXAMPLE).await?;
                        if route == "desk" {
                            self.tap(cx, "title-settings")?;
                            self.wait_visible(cx, "global-settings-content").await?;
                            self.key(cx, "escape")?;
                            self.check_pdf_anchor(cx, groups::EXAMPLE).await?;
                        }
                    }
                    4 => self.check_chapter(cx, &dir, &FIRST, true).await?,
                    6 => self.check_project_line(cx, &dir, SPEC, false).await?,
                    _ => self.check_chapter(cx, &dir, &SECOND, true).await?,
                }
                ensure!(
                    self.update(cx, |v, _, _| v.tabs[index]
                        .viewer
                        .as_ref()
                        .unwrap()
                        .entity_id())?
                        == viewers[case]
                );
            }
            ensure!(open_tabs(address).await? == order);
            self.log_route(route, start, CASES.len())?;
        }
        self.click(cx, "workspace-home")?;
        self.wait(cx, "both fixture workers still running", |v| {
            v.research.overview_ready()
                && chats.iter().all(|id| {
                    v.research
                        .overview_rows()
                        .iter()
                        .any(|r| r.thread_id == *id && r.activity.running == 1)
                })
        })
        .await?;
        self.scroll_area_to(cx, "desk-home", &["desk-group-0"])?;
        self.navigation_shots(cx, "home").await?;
        self.tap(cx, "workspace-previous")?;
        self.wait_work(cx, indices[5]).await?;
        self.key(cx, "ctrl-tab")?;
        self.wait_work(cx, indices[4]).await?;
        self.check_chapter(cx, &dir, &FIRST, true).await?;
        self.check_window_pair(cx, address, &indices).await?;
        self.finish_during_edit(cx, address, chats, &dir).await?;
        // Save explicitly for the second process. No draft is discarded to
        // obtain a clean launch and no work history is serialized.
        for (i, chapter) in [(4, &FIRST), (5, &SECOND)] {
            self.choose_work(cx, CASES[i].1).await?;
            self.wait_work(cx, indices[i]).await?;
            self.check_chapter(cx, &dir, chapter, true).await?;
            self.click(cx, "save-document-source")?;
            self.check_chapter(cx, &dir, chapter, false).await?;
            ensure!(fs::read_to_string(chapter.path(&dir))? == chapter.edited().0);
        }
        ensure!(open_tabs(address).await? == order);
        Ok(())
    }

    async fn check_window_pair(
        &self,
        cx: &mut AsyncApp,
        address: SocketAddr,
        indices: &[usize],
    ) -> Result<()> {
        self.resize_scenario(cx, 760., 930.).await?;
        let origin = self.update(cx, |_, w, _| w.bounds().origin)?;
        let (handle, view) = cx.update(|cx| {
            let mut options = window_options(cx);
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(
                point(origin.x + px(780.), origin.y),
                size(px(760.), px(930.)),
            )));
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Client::new(address, None, window, cx))
            })
        })?;
        let right = Runner {
            handle: handle.into(),
            view,
            actions: Default::default(),
            output: self.output.clone(),
        };
        right
            .wait(cx, "second window", |v| {
                v.tabs_available() && v.tabs.len() >= 32
            })
            .await?;
        right.focus_editor_window(cx).await?;
        ensure!(right.update(cx, |v, _, _| v.previous_place().is_none())?);
        for i in [2, 3] {
            right.choose_work(cx, CASES[i].1).await?;
            right.wait_work(cx, indices[i]).await?;
        }
        right.key(cx, "ctrl-tab")?;
        right.wait_work(cx, indices[2]).await?;
        right.capture(cx, "nav-right.png")?;
        self.focus_editor_window(cx).await?;
        self.key(cx, "ctrl-tab")?;
        self.wait_work(cx, indices[5]).await?;
        self.capture(cx, "nav-left.png")?;
        ensure!(right.update(cx, |v, _, _| v.active_tab == Some(indices[2]))?);
        right.update(cx, |_, w, _| w.remove_window())?;
        self.resize_scenario(cx, 1280., 960.).await
    }

    pub(in crate::shot) async fn rediscover_work(
        &self,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.focus_editor_window(cx).await?;
        let order: Vec<fuzukue_server_protocol::EditorTab> =
            serde_json::from_slice(&fs::read(self.output.join("nav-order.json"))?)?;
        ensure!(open_tabs(address).await? == order);
        ensure!(self.update(cx, |v, _, _| v.previous_place().is_none()
            && !v.sidebar.visible()
            && v.tabs.iter().map(|t| &t.opening).eq(order.iter()))?);
        self.navigation_shots(cx, "cold").await?;
        // Measure the very first task before opening any other desk card.
        self.morning_review(cx, address).await?;
        self.click(cx, "workspace-home")?;
        self.wait_visible(cx, "desk-heading").await?;
        ensure!(self.desk_layout(cx)?["groups"][2]["name"] == BOOK);
        self.desk_open(cx, 10).await?;
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let second = self.project_tab(cx, &SECOND.path(&root))?;
        self.wait_work(cx, second).await?;
        self.wait_editor(cx, "saved textbook", |v, cx| {
            v.shot_working_source(cx) == SECOND.edited().0
        })
        .await?;
        self.choose_work(cx, "Part 01").await?;
        let first = self.project_tab(cx, &FIRST.path(&root))?;
        self.wait_work(cx, first).await?;
        self.key(cx, "ctrl-tab")?;
        self.wait_work(cx, second).await?;
        self.click(cx, "workspace-tabs")?;
        self.click(cx, "workspace-toggle-sidebar")?;
        self.assert_visible(cx, "open-tabs", true)?;
        ensure!(open_tabs(address).await? == order);
        Ok(())
    }
}
