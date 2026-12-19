use super::*;

pub(super) struct Conflict {
    pub(super) file: DocumentFile,
    pub(super) message: String,
    latest: Option<DocumentSnapshot>,
    diff: Option<String>,
}

impl Conflict {
    pub(super) fn new(
        file: &DocumentFile,
        latest: Option<DocumentSnapshot>,
        locale: Locale,
    ) -> Self {
        Self {
            file: file.clone(),
            message: format!(
                "{} — {}",
                file.locator.relative_path,
                locale.text("fuzukue-client-document-save-conflict")
            ),
            latest,
            diff: None,
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.latest = None;
        self.diff = None;
    }

    pub(super) fn refresh(&mut self, snapshot: &DocumentSnapshot) {
        if self.latest.as_ref() != Some(snapshot) {
            self.latest = Some(snapshot.clone());
            self.diff = None;
        }
    }
}

impl Viewer {
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_conflict(&mut self, cx: &mut Context<Self>) {
        let file = self.remote.as_ref().unwrap().file.clone();
        let disk = DocumentSnapshot::new("fn concurrent_change() {}\n".into());
        self.child_conflict(&file, Some(&disk), cx);
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_diff(&self) -> Option<&str> {
        self.conflict()?.diff.as_deref()
    }

    fn conflict(&self) -> Option<&Conflict> {
        match self.remote.as_ref()?.save_notice.as_ref()? {
            SaveNotice::Conflict(conflict) => Some(conflict),
            _ => None,
        }
    }

    pub(in crate::rich_document) fn hide_comparison(&mut self) {
        if let Some(SaveNotice::Conflict(conflict)) = self
            .remote
            .as_mut()
            .and_then(|remote| remote.save_notice.as_mut())
        {
            conflict.diff = None;
        }
    }

    pub(in crate::rich_document) fn child_conflict(
        &mut self,
        file: &DocumentFile,
        current: Option<&DocumentSnapshot>,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        if let Some(SaveNotice::Conflict(conflict)) = &mut remote.save_notice {
            if conflict.file.id != file.id {
                return;
            }
            if let Some(current) = current {
                conflict.refresh(current);
            } else {
                conflict.invalidate();
            }
        } else {
            let mut changed = Conflict::new(file, current.cloned(), remote.locale);
            if let Some(SaveNotice::Status(message)) = &remote.save_notice {
                changed.message = format!("{message}\n{}", changed.message);
            }
            remote.save_notice = Some(SaveNotice::Conflict(Box::new(changed)));
        }
        cx.notify();
    }

    // Reconstruct the current draft at click time, including typing after Ctrl+S.
    fn conflict_draft(&self, cx: &App) -> Option<String> {
        let file = &self.conflict()?.file;
        if file.id != self.remote.as_ref()?.file.id {
            return Some(self.tex_files.get(&file.id)?.text.clone());
        }
        if let Some(input) = self.workspace.as_ref()?.source_input() {
            return Some(input.read(cx).value().to_string());
        }
        if let Some(edit) = &self.edit {
            return self
                .document
                .replace(&edit.id, &edit.expected, &edit.replacement(cx))
                .ok();
        }
        Some(self.document.source.clone())
    }

    fn compare_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.conflict_draft(cx) else {
            return;
        };
        let locale = self.locale();
        let Some(SaveNotice::Conflict(conflict)) = &mut self.remote.as_mut().unwrap().save_notice
        else {
            return;
        };
        if conflict.diff.take().is_none() {
            let Some(snapshot) = &conflict.latest else {
                return;
            };
            let mut diff = similar::TextDiff::configure()
                .timeout(Duration::from_millis(100))
                .diff_lines(&snapshot.text, &draft)
                .unified_diff()
                .header(locale.text("editor-on-disk"), locale.text("editor-edited"))
                .to_string();
            if diff.is_empty() {
                diff = locale.text("editor-same-content").into();
            } else if diff.len() > 32_000 {
                diff.truncate(diff.floor_char_boundary(32_000));
                diff.push_str(locale.text("editor-n-rest-of-diff-omitted"));
            }
            conflict.diff = Some(diff);
        }
        cx.notify();
    }

    fn copy_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.conflict_draft(cx) else {
            return;
        };
        let name = &self.conflict().unwrap().file.locator.relative_path;
        let copy = crate::draft_copy::keep(name, draft, self.locale(), cx);
        cx.spawn(async move |view, cx| {
            let message = copy.await;
            let _ = view.update(cx, |this, cx| {
                this.notice = Some(message);
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_conflict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving()
            || self.rename_pending
            || self.tex_composing(cx)
            || window.has_marked_text(cx)
        {
            return;
        }
        let Some(conflict) = self.conflict() else {
            return;
        };
        let Some(snapshot) = conflict.latest.clone() else {
            return;
        };
        let file = conflict.file.clone();
        let remote = self.remote.as_mut().unwrap();
        remote.save_notice = None;
        if remote.file.id == file.id {
            // Discard only the root draft. Unsaved includes stay keyed by their own IDs.
            self.edit = None;
            self.drag = None;
            self.workspace.as_mut().unwrap().draft_base = None;
            remote.latest = None;
            remote.revision = Some(snapshot.revision);
            self.replace_source(snapshot.text, window, cx);
            if let Some(focus) = self.edit_focus(cx) {
                focus.focus(window, cx);
            }
            self.watch(window, cx);
        } else {
            self.tex_files.insert(
                file.id.clone(),
                Arc::new(tex::Input {
                    file,
                    text: snapshot.text.clone(),
                    base: snapshot,
                }),
            );
            self.tex_preview = None;
            self.tex_task = None;
            self.apply_latest_if_clean(window, cx);
        }
        cx.notify();
    }

    pub(in crate::rich_document) fn conflict_actions(&self, cx: &Context<Self>) -> Option<Div> {
        let conflict = self.conflict()?;
        let locale = self.locale();
        let busy = self.saving() || self.rename_pending;
        let unavailable = busy || conflict.latest.is_none();
        let compare = if conflict.diff.is_some() {
            "editor-hide-diff"
        } else {
            "editor-view-diff"
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .px_3()
                .pb_2()
                .gap_2()
                .bg(cx.theme().muted)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            touch_button("document-compare")
                                .label(locale.text(compare))
                                .outline()
                                .disabled(unavailable)
                                .on_click(cx.listener(|this, _, _, cx| this.compare_draft(cx))),
                        )
                        .child(
                            touch_button("document-copy")
                                .label(locale.text("editor-keep-copy"))
                                .outline()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.copy_draft(cx))),
                        )
                        .child(
                            touch_button("document-reload")
                                .label(locale.text("editor-reload-discard"))
                                .ghost()
                                .disabled(unavailable)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.reload_conflict(window, cx)
                                })),
                        ),
                )
                .when_some(conflict.diff.as_ref(), |panel, diff| {
                    panel.child(
                        div()
                            .id("document-conflict-diff")
                            .max_h(px(190.))
                            .overflow_y_scroll()
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(raw(diff, cx)),
                    )
                }),
        )
    }
}

impl Viewer {
    pub(in crate::rich_document) fn desk_compare(&mut self, cx: &mut Context<Self>) -> bool {
        if self.conflict().is_some_and(|c| c.diff.is_none()) {
            self.compare_draft(cx)
        }
        self.conflict().is_some_and(|c| c.diff.is_some())
    }
}
