//! Keep the native editor focused while locating a source byte in the
//! displayed book. A pending jump never owns a copy of the manuscript.
use super::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "editor.json";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Follow {
    Update,
    Notify,
    Off,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AutoArchive {
    Immediate,
    FiveMinutes,
    ThirtyMinutes,
    Off,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub(crate) struct EditorOptions {
    pub preview_on_save: bool,
    pub click_sync: bool,
    pub italic_variables: bool,
    pub tex: Follow,
    pub auto_archive: AutoArchive,
}

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            preview_on_save: true,
            click_sync: true,
            italic_variables: true,
            tex: Follow::Update,
            auto_archive: AutoArchive::Immediate,
        }
    }
}

impl EditorOptions {
    pub(crate) fn load(profile: &Path) -> Self {
        std::fs::read(profile.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, profile: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(profile)?;
        serde_json::to_writer_pretty(&mut tmp, &self)?;
        tmp.persist(profile.join(FILE))?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SourceJump {
    offset: usize,
    pub explicit: bool,
    retried: bool,
    heading: bool,
    handoff: bool,
    pub(super) before_click: Option<(usize, usize, bool)>,
}

impl Desk {
    pub(crate) fn pulse_source(&mut self, cx: &mut Cx) {
        if self.panes != Panes::Both || !self.editor_options.click_sync {
            return;
        }
        let now = Instant::now();
        self.source_pulse = Some((now, self.source.read(cx).cursor()));
        cx.spawn(async move |desk, cx| {
            for delay in [35, 80, 1100] {
                smol::Timer::after(Duration::from_millis(delay)).await;
                let _ = desk.update(cx, |s, cx| {
                    if s.source_pulse.is_some_and(|(t, _)| t == now) {
                        if delay > 1000 {
                            s.source_pulse = None;
                        }
                        cx.notify()
                    }
                });
            }
        })
        .detach();
    }
    pub(super) fn change_editor_options(&mut self, change: impl FnOnce(&mut EditorOptions)) {
        let mut options = self.editor_options;
        change(&mut options);
        if let Err(e) = options.save(&self.config.profile) {
            self.status = e.to_string();
            return;
        }
        if self.editor_options.tex != options.tex {
            self.tex.reset_watch();
        }
        self.editor_options = options;
        if !options.preview_on_save && self.source_jump.is_some_and(|j| !j.explicit) {
            self.source_jump = None;
        }
    }

    pub(super) fn editor_options(&self, cx: &Cx) -> AnyElement {
        let follow = self.editor_options.preview_on_save;
        let shortcut = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_1()
                    .child(label(tr!("v3-preview-follow")))
                    .child(btn(
                        "preview-follow",
                        tr!("v3-preview-save"),
                        follow,
                        cx,
                        |s, _, _| s.change_editor_options(|o| o.preview_on_save = true),
                    ))
                    .child(btn(
                        "preview-manual",
                        tr!("v3-preview-click"),
                        !follow,
                        cx,
                        |s, _, _| s.change_editor_options(|o| o.preview_on_save = false),
                    )),
            )
            .child(label(tr!("v3-preview-hint", key = shortcut)))
            .child(
                h_flex()
                    .gap_1()
                    .mt_1()
                    .child(label(tr!("v3-tex-sync-watch")))
                    .children(
                        [
                            (
                                "tex-watch-update",
                                Follow::Update,
                                tr!("v3-tex-sync-update"),
                            ),
                            (
                                "tex-watch-notify",
                                Follow::Notify,
                                tr!("v3-tex-sync-notify"),
                            ),
                            ("tex-watch-off", Follow::Off, tr!("v3-tex-sync-off")),
                        ]
                        .into_iter()
                        .map(|(id, value, name)| {
                            btn(
                                id,
                                name,
                                self.editor_options.tex == value,
                                cx,
                                move |s, _, _| s.change_editor_options(|o| o.tex = value),
                            )
                        }),
                    ),
            )
            .child(label(tr!("v3-tex-sync-hint")))
            .into_any_element()
    }

    pub(super) fn archive_options(&self, cx: &Cx) -> AnyElement {
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .mt_1()
                    .child(label(tr!("v3-auto-archive")))
                    .children(
                        [
                            ("archive-now", AutoArchive::Immediate, tr!("v3-archive-now")),
                            (
                                "archive-five",
                                AutoArchive::FiveMinutes,
                                tr!("v3-archive-five"),
                            ),
                            (
                                "archive-thirty",
                                AutoArchive::ThirtyMinutes,
                                tr!("v3-archive-thirty"),
                            ),
                            ("archive-off", AutoArchive::Off, tr!("v3-archive-off")),
                        ]
                        .into_iter()
                        .map(|(id, value, name)| {
                            btn(
                                id,
                                name,
                                self.editor_options.auto_archive == value,
                                cx,
                                move |s, _, _| s.change_editor_options(|o| o.auto_archive = value),
                            )
                        }),
                    ),
            )
            .child(label(tr!("v3-auto-archive-hint")).whitespace_normal())
            .into_any_element()
    }

    pub(super) fn request_jump(&mut self, explicit: bool, w: &mut Window, cx: &mut Cx) {
        if self.known.source.is_empty()
            || !self.foreground
            || self.dialogue()
            || self.special()
            || self.article.is_some()
            || !self.panes.code()
            || self.paper.read(cx).composing()
            || w.has_marked_text(cx)
        {
            return;
        }
        if explicit && !self.panes.paper() {
            self.set_panes(Panes::Both, w, cx);
        }
        if !self.panes.paper()
            || (!explicit
                && (!self.editor_options.preview_on_save
                    || self.source_jump.is_some()
                    || self.paper.read(cx).on_paper()
                    || !self.source.read(cx).focus_handle(cx).is_focused(w)
                    || self.dirty(cx)))
        {
            return;
        }
        self.source_jump = Some(SourceJump {
            offset: self.source.read(cx).cursor(),
            explicit,
            retried: false,
            heading: false,
            handoff: false,
            before_click: None,
        });
        self.next_sync = Instant::now();
        cx.notify();
    }

    pub(super) fn arrive_from_search(&mut self, offset: usize, w: &mut Window, cx: &mut Cx) {
        self.jump_to_heading(offset, w, cx);
        if let Some(job) = &mut self.source_jump {
            job.handoff = true;
        }
    }

    pub(super) fn jump_to_heading(&mut self, offset: usize, w: &mut Window, cx: &mut Cx) {
        if !self.panes.paper() || w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        self.paper.update(cx, |p, cx| p.focus_source(cx));
        self.source_jump = Some(SourceJump {
            offset,
            explicit: true,
            heading: true,
            handoff: false,
            before_click: None,
            retried: false,
        });
        self.next_sync = Instant::now();
        cx.notify();
    }

    pub(crate) fn saved_cursor(&mut self, w: &mut Window, cx: &mut Cx) {
        self.request_jump(false, w, cx);
    }

    pub(crate) fn locate_cursor(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(job) = self.source_jump else { return };
        if self.special()
            || self.dialogue()
            || self.paper.read(cx).on_paper()
            || (!job.explicit
                && (!self.source.read(cx).focus_handle(cx).is_focused(w)
                    || self.source.read(cx).cursor() != job.offset))
        {
            self.source_jump = None;
            return;
        }
        let Some(mut renderer) = self.render.take() else {
            return;
        };
        let id = self.draw_id;
        cx.spawn_in(w, async move |desk, cx| {
            let (renderer, location) = smol::unblock(move || {
                let r = renderer.locate(job.offset);
                (renderer, r)
            })
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                let expired = !renderer.has_preview();
                s.render = Some(renderer);
                if s.source_jump != Some(job) || s.draw_id != id || s.redraw {
                    return;
                }
                if expired && !job.retried {
                    s.source_jump = Some(SourceJump {
                        retried: true,
                        ..job
                    });
                    s.invalidate();
                    return;
                }
                s.source_jump = None;
                if !s.foreground
                    || s.dialogue()
                    || s.special()
                    || !s.panes.paper()
                    || s.paper.read(cx).on_paper()
                    || w.has_marked_text(cx)
                    || (!job.explicit && s.source.read(cx).cursor() != job.offset)
                {
                    return;
                }
                if job.before_click.is_some()
                    && (s.source.read(cx).cursor() != job.offset
                        || !s.source.read(cx).selected_range().is_empty()
                        || s.paper.read(cx).composing())
                {
                    return;
                }
                if let Ok(Some(site)) = location {
                    if site.valid(s.pages)
                        && s.paper.update(cx, |p, cx| {
                            if let Some(old) = job.before_click {
                                p.reveal_click(site, old, w, cx)
                            } else if job.handoff {
                                // The parent tab is already the return point.
                                // Do not push a fictitious first page here.
                                p.reveal(site, true, w, cx)
                            } else if job.heading {
                                p.reveal_heading(site, w, cx)
                            } else {
                                p.reveal(site, job.explicit, w, cx)
                            }
                        })
                    {
                        s.page = site.page;
                        if job.handoff {
                            s.record_arrival(site, cx);
                        }
                        s.draw_nearby(w, cx);
                        cx.notify();
                        return;
                    }
                }
                if job.explicit {
                    s.status = tr!("v3-preview-no-location").into();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_choices_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            r#"{"preview_on_save":true,"tex":"off"}"#,
        )
        .unwrap();
        let mut opts = EditorOptions::load(dir.path());
        assert_eq!(opts.tex, Follow::Off);
        assert!(opts.preview_on_save && opts.click_sync && opts.italic_variables);
        opts.click_sync = false;
        opts.italic_variables = false;
        assert_eq!(opts.auto_archive, AutoArchive::Immediate);
        opts.auto_archive = AutoArchive::FiveMinutes;
        opts.preview_on_save = false;
        opts.tex = Follow::Notify;
        opts.save(dir.path()).unwrap();
        assert_eq!(EditorOptions::load(dir.path()), opts);
    }
}
