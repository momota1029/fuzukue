//! Continue the same three projects and profile from navigation.rs.
use super::*;
use crate::shot::posted_messages;
use fuzukue_server_protocol::research_desk::ResearchAction;
use serde_json::Value;

#[derive(serde::Deserialize)]
struct Shift<'a> {
    title: &'a str,
    brief: [&'a str; 5],
    sections: [[&'a str; 5]; 2],
    mistake: &'a str,
    reason: &'a str,
    correction: &'a str,
    checked: [&'a str; 2],
}

impl Runner {
    fn shift(&self, cx: &mut AsyncApp) -> Result<Shift<'static>> {
        let mut samples: std::collections::HashMap<&str, Shift<'_>> = serde_json::from_str(
            include_str!("../../../../../../../tests/shots/fixtures/research-shift.json"),
        )?;
        samples
            .remove(self.update(cx, |v, _, _| v.locale.tag())?)
            .context("missing shift")
    }

    pub(super) fn log_route(&self, route: &str, start: usize, retained: usize) -> Result<()> {
        let actions = self.actions.get() - start;
        let mut log = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.output.join("routes.tsv"))?;
        // Record only completed routes. A lost context fails its assertion.
        writeln!(log, "{route}\t{actions}\t{retained}")?;
        eprintln!("navigation {route}: {actions} actions, {retained} contexts retained");
        Ok(())
    }

    async fn shift_shots(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.leave_desk_controls(cx)?;
            self.capture(cx, &format!("nav-{stage}{suffix}.png"))?;
        }
        self.resize_scenario(cx, 1280., 960.).await
    }

    fn plan_click(&self, cx: &mut AsyncApp, key: &str) -> Result<()> {
        if let Err(e) = self.scroll_area_to(cx, "desk-plan", &[key]) {
            self.capture(cx, "nav-plan-error.png")?;
            return Err(e.context(format!("locating {key}")));
        }
        self.click(cx, key)
    }

    fn plan_fill(&self, cx: &mut AsyncApp, fields: &[&str]) -> Result<()> {
        for (i, value) in fields.iter().enumerate() {
            let input = self
                .update(cx, |v, _, _| v.research.plan_input(i))?
                .context("section input")?;
            self.update(cx, |_, w, cx| {
                input.update(cx, |state, cx| state.replace_all(value.to_string(), w, cx))
            })?;
        }
        Ok(())
    }

    async fn shift_plan(&self, cx: &mut AsyncApp) -> Result<Value> {
        self.wait(cx, "section editions", |v| {
            v.research.plan_snapshot().is_some()
        })
        .await?;
        self.update(cx, |v, _, _| v.research.plan_snapshot().unwrap())
    }

    async fn review_section(
        &self,
        cx: &mut AsyncApp,
        i: usize,
        note: &str,
        accept: bool,
    ) -> Result<()> {
        self.plan_click(cx, "book-save-draft")?;
        self.plan_click(cx, &format!("plan-submit-{i}"))?;
        let plan = self.shift_plan(cx).await?;
        ensure!(plan["steps"][i]["review"] == "submitted");
        self.plan_click(cx, "plan-resume")?;
        self.plan_fill(cx, &[note])?;
        if i == 1 && accept {
            self.shift_shots(cx, "corrected").await?;
        }
        self.plan_click(cx, if accept { "plan-accept" } else { "plan-return" })?;
        let plan = self.shift_plan(cx).await?;
        ensure!(plan["steps"][i]["review"][if accept { "accepted" } else { "returned" }] == note);
        Ok(())
    }

    pub(super) async fn finish_during_edit(
        &self,
        cx: &mut AsyncApp,
        address: SocketAddr,
        chats: &[String],
        dir: &Path,
    ) -> Result<()> {
        let sample = self.shift(cx)?;
        self.check_chapter(cx, dir, &SECOND, true).await?;
        self.click(cx, "workspace-home")?;
        let layout = self.desk_layout(cx)?;
        fs::write(
            self.output.join("shift.json"),
            serde_json::to_vec(&(std::process::id(), &layout))?,
        )?;
        self.scroll_area_to(cx, "desk-home", &["desk-plan-2"])?;
        self.click(cx, "desk-plan-2")?;
        self.plan_fill(cx, &[sample.title])?;
        self.plan_click(cx, "plan-source-2")?;
        self.plan_click(cx, "plan-save-goal")?;
        self.wait_visible(cx, "book-settings").await?;
        self.plan_click(cx, "book-settings")?;
        self.plan_fill(cx, &sample.brief)?;
        self.plan_click(cx, "book-save")?;
        for section in &sample.sections {
            self.plan_click(cx, "book-section")?;
            self.plan_fill(cx, section)?;
            self.plan_click(cx, "plan-save-step")?;
        }
        self.plan_click(cx, "plan-approve")?;
        let plan = self.shift_plan(cx).await?;
        let steps = &plan["steps"];
        ensure!(plan["approved"] == true && steps[1]["after"][0] == steps[0]["id"]);
        self.plan_click(cx, "plan-resume")?;
        self.plan_fill(cx, &["", "Dawn Evening"])?;
        self.plan_click(cx, "book-search")?;
        self.shift_plan(cx).await?;
        // The English section titles affect relevance. Pick by saved line
        // in both languages instead of relying on a particular ranking.
        let dawn = self
            .update(cx, |v, _, _| v.research.draft_hit(1, 3))?
            .context("dawn")?;
        self.plan_click(cx, &format!("book-cite-{dawn}"))?;
        ensure!(self.update(cx, |v, _, cx| v
            .research
            .plan_input(0)
            .unwrap()
            .read(cx)
            .value()
            .contains("Dawn: 1 m ["))?);
        self.review_section(cx, 0, sample.checked[0], true).await?;

        self.plan_click(cx, "plan-resume")?;
        self.plan_fill(cx, &["", "Dawn Evening"])?;
        self.plan_click(cx, "book-search")?;
        self.shift_plan(cx).await?;
        let evening = self
            .update(cx, |v, _, _| v.research.draft_hit(1, 4))?
            .context("evening")?;
        self.plan_click(cx, &format!("book-cite-{evening}"))?;
        let input = self
            .update(cx, |v, _, _| v.research.plan_input(0))?
            .context("second draft")?;
        let cited = self.update(cx, |_, _, cx| input.read(cx).value().to_string())?;
        ensure!(cited.contains("Evening: 3 m ["), "{cited}");
        let rough = format!("{cited}{}", sample.mistake);
        self.plan_fill(cx, &[&rough])?;
        self.scroll_area_to(cx, "desk-plan", &["research-back"])?;
        self.update(cx, |_, w, cx| input.read(cx).focus_handle(cx).focus(w, cx))?;
        self.key(cx, "ctrl-end")?;
        self.shift_shots(cx, "writing").await?;
        self.resize_scenario(cx, 420., 960.).await?;
        let start = self.actions.get();
        self.key(cx, "ctrl-tab")?;
        self.check_chapter(cx, dir, &SECOND, true).await?;

        // Complete both outstanding checks through the positional fixture.
        // No follow-up post, tab activation or form submission is involved.
        let marker =
            PathBuf::from(std::env::var("FUZUKUE_SHOT_NAVIGATION_CONTROL")?).join("finish-checks");
        let mut checks = fs::File::create(self.output.join("interruptions.tsv"))?;
        writeln!(checks, "worker\tfocus_lost\tdialog_open")?;
        fs::write(&marker, "")?;
        for (i, chat) in chats.iter().enumerate() {
            let card = &layout["groups"][i]["cards"][5 - i];
            ensure!(card["thread"] == *chat);
            let response = wire::command(
                address,
                &Request::ResearchDesk {
                    thread_id: chat.clone(),
                    action: ResearchAction::Get {
                        question_id: card["id"].as_str().unwrap().into(),
                        after: 0,
                    },
                },
            )
            .await?;
            ensure!(matches!(response, Response::ResearchQuestion { .. }));
            self.check_chapter(cx, dir, &SECOND, true).await?;
            let (focused, dialog) = self.update(cx, |v, w, cx| {
                let viewer = v.active_document().unwrap().unwrap();
                let focused = viewer
                    .read(cx)
                    .shot_source_input()
                    .unwrap()
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w);
                (focused, w.has_active_dialog(cx))
            })?;
            writeln!(checks, "{i}\t{}\t{dialog}", !focused)?;
            ensure!(focused && !dialog, "worker {i} interrupted typing");
        }
        fs::remove_file(marker)?;
        self.key(cx, "ctrl-tab")?;
        self.wait(
            cx,
            "section sees both reports in their original slots",
            |v| {
                v.research.active
                    && v.research.overview_ready()
                    && v.research.overview_rows().len() == 2
                    && v.research.overview_rows().iter().all(|r| {
                        r.activity.running == 0
                            && r.activity.results == 1
                            && r.activity.evidence == 1
                    })
            },
        )
        .await?;
        ensure!(
            self.update(cx, |v, w, cx| {
                v.research.plan_input(0).as_ref() == Some(&input)
                    && input.read(cx).focus_handle(cx).is_focused(w)
                    && !w.has_active_dialog(cx)
                    && input.read(cx).value().as_ref() == rough
            })?,
            "lost draft or focus"
        );
        self.log_route("section-chapter-section", start, 2)?;
        self.paste_editor(cx, " ")?;
        ensure!(
            self.update(cx, |_, _, cx| input.read(cx).value().to_string())? == format!("{rough} ")
        );
        self.resize_scenario(cx, 1280., 960.).await?;
        self.review_section(cx, 1, sample.reason, false).await?;
        self.plan_click(cx, "research-back")?;
        ensure!(self.desk_layout(cx)? == layout);
        self.inspect_checks(cx, address, dir, chats, &layout)
            .await?;
        Ok(())
    }

    async fn inspect_checks(
        &self,
        cx: &mut AsyncApp,
        address: SocketAddr,
        dir: &Path,
        chats: &[String],
        layout: &Value,
    ) -> Result<()> {
        let start = self.actions.get();
        for (i, chat) in chats.iter().enumerate() {
            let id = layout["groups"][i]["cards"][5 - i]["id"].as_str().unwrap();
            let key = format!("desk-link-{}", [5, 10][i]);
            self.wait(cx, "pinned check available", |v| {
                v.tabs_available() && v.research.overview_ready()
            })
            .await?;
            self.scroll_area_to(cx, "desk-home", &[&key])?;
            self.click(cx, &key)?;
            self.wait(cx, "evidence belongs to original post", |v| {
                v.research.ready()
                    && v.research
                        .shown_evidence(chat, id)
                        .is_some_and(|(_, check)| check == ["resolver-suite", "lemma-3-bound"][i])
            })
            .await?;
            let cursor =
                self.update(cx, |v, _, _| v.research.shown_evidence(chat, id).unwrap().0)?;
            self.click(cx, &format!("verify-evidence-{chat}-{id}-{cursor}-0"))?;
            self.shift_shots(cx, &format!("evidence-{i}")).await?;
            self.click(cx, &format!("source-desk-{id}-0"))?;
            self.wait_visible(cx, "source-text-reader").await?;
            let (file, expected) = self.group_source(cx, dir, i == 1)?;
            ensure!(
                self.update(cx, |v, _, cx| {
                    let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
                    let input = sheet.read(cx).text().unwrap();
                    let editor = input.read(cx);
                    editor.selected_range() == expected
                        && editor.text().to_string()
                            == fs::read_to_string(&file.locator.relative_path).unwrap()
                })?,
                "wrong cited source or range"
            );
            self.shift_shots(cx, &format!("source-{i}")).await?;
            self.click(cx, "source-back")?;
            self.click(cx, "desk-back")?;
            ensure!(posted_messages(address, chat).await?.len() == 1);
        }
        self.log_route("inspect-both", start, 2)
    }

    pub(super) async fn morning_review(
        &self,
        cx: &mut AsyncApp,
        address: SocketAddr,
    ) -> Result<()> {
        let sample = self.shift(cx)?;
        let (pid, layout): (u32, Value) =
            serde_json::from_slice(&fs::read(self.output.join("shift.json"))?)?;
        ensure!(
            pid != std::process::id(),
            "a new client process is required"
        );
        let start = self.actions.get();
        self.click(cx, "workspace-home")?;
        self.wait(cx, "both results after restart", |v| {
            v.research.overview_ready()
                && v.research.overview_rows().len() == 2
                && v.research
                    .overview_rows()
                    .iter()
                    .all(|r| r.activity.evidence == 1 && r.activity.running == 0)
        })
        .await?;
        ensure!(self.desk_layout(cx)? == layout);
        self.scroll_area_to(cx, "desk-home", &["desk-plan-2"])?;
        self.click(cx, "desk-plan-2")?;
        let plan = self.shift_plan(cx).await?;
        let steps = &plan["steps"];
        ensure!(
            plan["approved"] == true
                && steps[0]["review"]["accepted"] == sample.checked[0]
                && steps[1]["review"]["returned"] == sample.reason
                && steps[1]["section"]["draft"]
                    .as_str()
                    .unwrap()
                    .contains(sample.mistake)
        );
        let passages = &steps[1]["section"]["passages"];
        let tag = |line: usize| -> Result<&str> {
            let passage = passages
                .as_array()
                .context("passages")?
                .iter()
                .find(|p| p["source"] == 1 && p["line"] == line)
                .context("saved reading")?;
            ensure!(passage["version"] == plan["materials"][0]["version"]);
            passage["tag"].as_str().context("source marker")
        };
        self.plan_click(cx, "plan-resume")?;
        ensure!(self.update(cx, |v, w, cx| {
            let input = v.research.plan_input(0).unwrap();
            input.read(cx).focus_handle(cx).is_focused(w)
                && input.read(cx).value().as_ref() == steps[1]["section"]["draft"].as_str().unwrap()
        })?);
        self.log_route("morning-draft", start, 1)?;
        self.shift_shots(cx, "revise").await?;
        let corrected = format!("{} {} {}", sample.correction, tag(3)?, tag(4)?);
        self.plan_fill(cx, &[sample.correction])?;
        for line in [3, 4] {
            let hit = self
                .update(cx, |v, _, _| v.research.draft_hit(1, line))?
                .context("restored source")?;
            self.plan_click(cx, &format!("book-cite-{hit}"))?;
        }
        self.review_section(cx, 1, sample.checked[1], true).await?;
        let revised = self.shift_plan(cx).await?;
        ensure!(
            revised["steps"][0] == steps[0]
                && revised["steps"][1]["evidence"] != steps[1]["evidence"]
                && revised["steps"][1]["section"]["draft"] == corrected
                && revised["steps"][1]["section"]["passages"] == *passages
        );
        self.shift_shots(cx, "finished").await?;
        for i in 0..2usize {
            let chat = layout["groups"][i]["cards"][5 - i]["thread"]
                .as_str()
                .unwrap();
            ensure!(posted_messages(address, chat).await?.len() == 1);
        }
        Ok(())
    }
}
