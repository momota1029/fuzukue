//! Inline editing of the on-disk sources of paper cards.

#[cfg(all(test, feature = "headless-shot", target_os = "linux"))]
#[path = "paper_edit_test.rs"]
mod tests;

use fuzukue_proto::card_tex::{self, Access, BuildOutcome, Issue, IssueKind};
use fuzukue_proto::{CardEditPart, CardEditSource, CardSaveOutcome, ClientMsg};
use gpui_kit::base::{
    input::{Enter, Escape},
    Disableable as _,
};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::EditorState,
    scroll::ScrollableElement as _,
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::{div, prelude::*, px, Entity, Focusable, Pixels, SharedString};

use super::{
    focused_composition, icons::Symbol, source::editing, App, Context, ReadPart, Window, Workbench,
};

pub(super) struct CardEditor {
    deck: String,
    part: ReadPart,
    input: Entity<EditorState>,
    _observe: gpui_kit::Subscription,
    base: String,
    language: &'static str,
    confirming: bool,
    diff: Option<String>,
    base_hash: String,
    pending: Option<u64>,
    conflict: Option<CardEditSource>,
    error: Option<String>,
    tex: bool,
    preview: Option<TexPreview>,
}

impl CardEditor {
    pub(super) fn save_in_progress(&self) -> bool {
        self.pending.is_some()
    }
}

struct TexPreview {
    draft: String,
    diff: String,
    validation: Result<(), Issue>,
}

pub(super) struct CardTexBuild {
    request: u64,
    deck: String,
    outcome: Option<BuildOutcome>,
}

fn tex_access_notice(access: Access) -> &'static str {
    match access {
        Access::ImportedManuscript => tr!("paper-tex-imported-manuscript"),
        Access::ManuscriptBuild => tr!("paper-tex-manuscript-build"),
        _ => tr!("paper-tex-unavailable"),
    }
}

fn tex_issue_text(issue: Issue) -> String {
    let detail = match issue.kind {
        IssueKind::NullByte => tr!("paper-tex-null-byte"),
        IssueKind::UnbalancedGroup => tr!("paper-tex-unbalanced-group"),
        IssueKind::UnbalancedEnvironment => tr!("paper-tex-unbalanced-environment"),
        IssueKind::UnterminatedVerb => tr!("paper-tex-unterminated-verb"),
        IssueKind::DocumentCommand => tr!("paper-tex-document-command"),
    };
    tr!("paper-tex-invalid", line = issue.line.to_string(), detail = detail.to_string())
}

impl CardEditor {
    fn preview(&self, cx: &App) -> Option<&TexPreview> {
        self.preview.as_ref().filter(|preview| {
            !editing::is_dirty(&preview.draft, self.input.read(cx).text())
        })
    }

    fn prepare_preview(&mut self, cx: &App) {
        let draft = self.input.read(cx).text().to_string();
        let base = self.conflict.as_ref().map_or(&self.base, |latest| &latest.body);
        self.preview = Some(TexPreview {
            diff: editing::conflict_diff(base, &draft),
            validation: card_tex::validate(&draft),
            draft,
        });
    }
}

impl Workbench {
    pub(super) fn card_editor(&self, id: &str, proof: bool) -> Option<&CardEditor> {
        self.card_editor.as_ref().filter(|editor| {
            editor.deck == self.deck && editor.part.card == id && editor.part.proof == proof
        })
    }

    pub(super) fn start_card_edit(
        &mut self,
        part: ReadPart,
        source: CardEditSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_card_editor(part, source, false, window, cx);
    }

    fn open_card_editor(
        &mut self,
        part: ReadPart,
        source: CardEditSource,
        tex: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if source.base_hash.is_empty() {
            self.notice = Some(tr!("workbench-loading-card").into());
            cx.notify();
            return;
        }
        if tex && source.tex != Access::Editable {
            self.notice = Some(tex_access_notice(source.tex).into());
            cx.notify();
            return;
        }
        if self.card_editor.is_some() {
            self.notice = Some(tr!("paper-finish-edit-before-opening-card").into());
            cx.notify();
            return;
        }
        let language = if tex || part.proof {
            "tex"
        } else {
            self.cards
                .iter()
                .find(|card| card.id == part.card)
                .map_or("tex", |card| {
                    let path = card
                        .tex
                        .iter()
                        .find(|path| path.ends_with("statement.tex"))
                        .unwrap_or(&card.path);
                    fuzukue_view::source_language(path)
                })
        };
        let input =
            cx.new(|cx| editing::editor_state(language, &source.body, window, cx).folding(false));
        let path = self.cards.iter().find(|card| card.id == part.card).map_or("", |card| {
            let file = if part.proof { "proof.tex" } else { "statement.tex" };
            card.tex.iter().find(|path| path.ends_with(file)).unwrap_or(&card.path).as_str()
        });
        self.install_editor_math(&input, language, path, &source.body, "", true, cx);
        let observe = cx.observe(&input, |this, _, cx| {
            if let Some(editor) = &mut this.card_editor {
                if editor.preview.is_some() && editor.preview(cx).is_none() {
                    editor.preview = None;
                    let id = editor.part.card.clone();
                    this.remeasure_card(&id);
                }
            }
            cx.notify();
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.remeasure_card(&part.card);
        self.comment_popup = None;
        self.comment_selection = None;
        self.prose_selection = None;
        self.prose_popup = None;
        if tex {
            self.notice = None;
        }
        self.card_editor = Some(CardEditor {
            deck: self.deck.clone(),
            part,
            input,
            _observe: observe,
            base: source.body,
            language,
            confirming: false,
            diff: None,
            base_hash: source.base_hash,
            pending: None,
            conflict: None,
            error: None,
            tex,
            preview: None,
        });
        cx.notify();
    }

    fn request_save_card_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.card_editor else { return };
        if !editor.tex {
            self.save_card_edit(false, window, cx);
            return;
        }
        if editor.pending.is_some() || focused_composition(&editor.input, window, cx) {
            return;
        }
        editor.error = None;
        editor.prepare_preview(cx);
        let id = editor.part.card.clone();
        self.remeasure_card(&id);
        cx.notify();
    }

    fn save_card_edit(&mut self, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.card_editor else {
            return;
        };
        if editor.deck != self.deck
            || editor.pending.is_some()
            || editor.conflict.is_some() != overwrite
            || (editor.tex && !editor.preview(cx).is_some_and(|preview| preview.validation.is_ok()))
            || focused_composition(&editor.input, window, cx)
        {
            return;
        }
        self.card_save_request += 1;
        let request = self.card_save_request;
        let result = self.out.send(ClientMsg::SaveCard {
            request,
            deck: editor.deck.clone(),
            card: editor.part.card.clone(),
            part: match (editor.tex, editor.part.proof) {
                (true, true) => CardEditPart::TexProof,
                (true, false) => CardEditPart::TexBody,
                (false, true) => CardEditPart::Proof,
                (false, false) => CardEditPart::Body,
            },
            body: editor.input.read(cx).text().to_string(),
            base_hash: editor
                .conflict
                .as_ref()
                .map_or(&editor.base_hash, |latest| &latest.base_hash)
                .clone(),
        });
        if result.is_ok() {
            editor.pending = Some(request);
            editor.error = None;
            editor.confirming = false;
            editor
                .input
                .update(cx, |input, cx| input.set_readonly(true, cx));
        } else {
            editor.error = Some(tr!("paper-cannot-send-to-server").into());
        }
        let id = editor.part.card.clone();
        self.remeasure_card(&id);
        cx.notify();
    }

    pub(super) fn cancel_card_edit(&mut self, cx: &mut Context<Self>) {
        if self
            .card_editor
            .as_ref()
            .is_some_and(|editor| editor.pending.is_none())
        {
            let editor = self.card_editor.take().unwrap();
            self.remeasure_card(&editor.part.card);
            cx.notify();
        }
    }

    fn request_cancel_paper_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.card_editor else {
            return;
        };
        if editor.pending.is_some() {
            return;
        }
        if editing::is_dirty(&editor.base, editor.input.read(cx).text()) {
            editor.confirming = !editor.confirming;
            let id = editor.part.card.clone();
            self.remeasure_card(&id);
            cx.notify();
        } else if self.paper_pdf_visible() {
            self.dismiss_pdf_popup(cx);
        } else {
            self.cancel_card_edit(cx);
        }
    }

    fn reload_card_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.card_editor else {
            return;
        };
        if editor.pending.is_some() {
            return;
        }
        let Some(latest) = editor.conflict.take() else {
            return;
        };
        editor.base = latest.body;
        editor.input.update(cx, |input, cx| {
            input.set_readonly(false, cx);
            input.set_value(&editor.base, window, cx);
        });
        editor.input.read(cx).focus_handle(cx).focus(window, cx);
        editor.base_hash = latest.base_hash;
        editor.preview = None;
        editor.diff = None;
        editor.error = None;
        let id = editor.part.card.clone();
        self.remeasure_card(&id);
        cx.notify();
    }

    pub(super) fn on_card_save_result(
        &mut self,
        request: u64,
        outcome: CardSaveOutcome,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self
            .card_editor
            .as_mut()
            .filter(|editor| editor.pending == Some(request))
        else {
            return;
        };
        editor.pending = None;
        match outcome {
            CardSaveOutcome::Saved => {
                if editor.tex {
                    self.card_tex_build = Some(CardTexBuild {
                        request,
                        deck: editor.deck.clone(),
                        outcome: None,
                    });
                }
                self.cancel_card_edit(cx);
            }
            CardSaveOutcome::Conflict { latest } => {
                editor.conflict = Some(latest);
                editor.diff = None;
                if editor.tex {
                    editor.input.update(cx, |input, cx| input.set_readonly(false, cx));
                    editor.prepare_preview(cx);
                }
            }
            CardSaveOutcome::TexInvalid { issue } => {
                editor.error = Some(tex_issue_text(issue));
                editor.preview = None;
                editor.input.update(cx, |input, cx| input.set_readonly(false, cx));
            }
            CardSaveOutcome::TexUnavailable { access } => {
                editor.error = Some(tex_access_notice(access).into());
                editor.preview = None;
                editor.input.update(cx, |input, cx| input.set_readonly(false, cx));
            }
            CardSaveOutcome::TranslationConflict => {
                editor.error = Some(tr!("workbench-translation-conflict").into());
                editor.input.update(cx, |input, cx| input.set_readonly(false, cx));
            }
            CardSaveOutcome::Error { message } => {
                editor.error = Some(tr!("paper-cannot-save", message = message.to_string()));
                editor.input.update(cx, |input, cx| {
                    input.set_readonly(!editor.tex && editor.conflict.is_some(), cx)
                });
            }
        }
        if let Some(editor) = &self.card_editor {
            self.remeasure_card(&editor.part.card);
        }
        cx.notify();
    }

    pub(super) fn disconnect_card_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(build) = self.card_tex_build.as_mut().filter(|build| build.outcome.is_none()) {
            build.outcome = Some(BuildOutcome::Failed {
                log: tr!("paper-tex-build-interrupted").into(),
                log_path: None,
            });
        }
        if let Some(request) = self.card_editor.as_ref().and_then(|editor| editor.pending) {
            self.on_card_save_result(
                request,
                CardSaveOutcome::Error {
                    message: tr!("paper-connection-lost-before-the-save-result-arrived").into(),
                },
                cx,
            );
        }
    }

    pub(super) fn on_card_tex_build_result(&mut self, request: u64, outcome: BuildOutcome) {
        if let Some(build) = self.card_tex_build.as_mut().filter(|build| build.request == request) {
            build.outcome = Some(outcome);
        }
    }

    pub(super) fn render_card_tex_build(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let build = self.card_tex_build.as_ref().filter(|build| build.deck == self.deck)?;
        let theme = cx.theme();
        let (message, action, log) = match &build.outcome {
            None => (tr!("paper-tex-building"), None, None),
            Some(BuildOutcome::Built { pdf }) => {
                let deck = build.deck.clone();
                let pdf = pdf.clone();
                (tr!("paper-tex-build-succeeded"), Some(
                    Button::new("paper-tex-built-pdf").ghost().xsmall().label(tr!("paper-tex-open-pdf"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_paper_pdf_artifact(deck.clone(), pdf.clone(), cx);
                        })),
                ), None)
            }
            Some(BuildOutcome::Failed { log, log_path }) => {
                let action = log_path.clone().map(|path|
                    Button::new("paper-tex-build-log").ghost().xsmall().label(tr!("paper-tex-open-log"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_source_file(path.clone(), None, window, cx);
                        })),
                );
                (tr!("paper-tex-build-failed"), action, Some(log.clone()))
            }
            Some(BuildOutcome::Superseded) => (tr!("paper-tex-build-superseded"), None, None),
        };
        Some(v_flex()
            .id("paper-tex-build-result")
            .flex_none()
            .px_4()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .child(h_flex().gap_2().child(message).children(action).child(
                Button::new("paper-tex-dismiss-build").ghost().xsmall().icon(Symbol::X.icon())
                    .tooltip(tr!("paper-close")).accessibility_label(tr!("paper-close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.card_tex_build = None;
                        cx.notify();
                    })),
            ))
            .children(log.map(|log| {
                div().id("paper-tex-build-diagnostics").max_h(px(80.)).overflow_y_scrollbar()
                    .font(crate::appearance::code_font(cx))
                    .children(log.lines().map(|line| div().child(line.to_owned())))
            })))
    }

    pub(super) fn card_tex_button(
        id: &str,
        proof: bool,
        source: &CardEditSource,
        view: &Entity<Self>,
    ) -> Option<Button> {
        if source.tex.is_unavailable() {
            return None;
        }
        let part = ReadPart { card: id.into(), proof };
        let label = tr!("paper-tex-edit");
        let source = source.clone();
        let view = view.clone();
        let group = if proof { "proof" } else { "statement" };
        Some(Button::new(SharedString::from(format!("edit-tex-{group}-{id}")))
            .ghost()
            .xsmall()
            .label(label)
            .on_click(move |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.open_card_editor(part.clone(), source.clone(), true, window, cx);
                });
            }))
    }

    pub(super) fn card_edit_button(
        id: &str,
        proof: bool,
        source: &CardEditSource,
        view: &Entity<Self>,
    ) -> Button {
        let part = ReadPart {
            card: id.into(),
            proof,
        };
        let source = source.clone();
        let view = view.clone();
        let group = if proof {
            "paper-proof"
        } else {
            "paper-statement"
        };
        let label = if proof {
            tr!("paper-edit-proof")
        } else {
            tr!("paper-edit-card")
        };
        Button::new(SharedString::from(format!("edit-{group}-{id}")))
            .ghost()
            .xsmall()
            .icon(Symbol::FilePenLine.icon())
            .accessibility_label(label)
            .tooltip(label)
            .on_click(move |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.start_card_edit(part.clone(), source.clone(), window, cx)
                });
            })
    }

    pub(super) fn render_card_editor(
        &self,
        editor: &CardEditor,
        view: &Entity<Self>,
        height: Pixels,
        cx: &App,
    ) -> gpui_kit::Div {
        let pending = editor.pending.is_some();
        let conflict = editor.conflict.is_some();
        let preview = (!pending).then(|| editor.preview(cx)).flatten();
        let confirm = view.clone();
        let dirty = editing::is_dirty(&editor.base, editor.input.read(cx).text());
        let save_key = view.clone();
        let save_action = view.clone();
        let cancel_key = view.clone();
        let escape_input = editor.input.clone();
        let enter_input = editor.input.clone();
        let save = view.clone();
        let cancel = view.clone();
        let reload = view.clone();
        let keep_copy = view.clone();
        let discard = view.clone();
        let keep = view.clone();
        let show_diff = view.clone();
        let overwrite = view.clone();
        let history = self
            .cards
            .iter()
            .find(|card| card.id == editor.part.card)
            .and_then(|card| {
                self.card_editor_history_button(
                    format!("paper-editor-history-{}", card.id),
                    card,
                    view.downgrade(),
                )
            });
        let theme = cx.theme();
        v_flex()
            .on_key_down(move |event, window, cx| {
                if editing::is_save_key(event) {
                    save_key.update(cx, |this, cx| this.request_save_card_edit(window, cx));
                    cx.stop_propagation();
                }
            })
            .capture_action(move |action: &Enter, window, cx| {
                if focused_composition(&enter_input, window, cx) {
                    cx.stop_propagation();
                } else if action.secondary
                    && !action.shift
                    && enter_input.read(cx).focus_handle(cx).is_focused(window)
                {
                    save_action.update(cx, |this, cx| this.request_save_card_edit(window, cx));
                    cx.stop_propagation();
                }
            })
            .capture_action(move |_: &Escape, window, cx| {
                if focused_composition(&escape_input, window, cx) {
                    cx.stop_propagation();
                }
            })
            .on_action(move |_: &Escape, _, cx| {
                cancel_key.update(cx, |this, cx| this.request_cancel_paper_edit(cx));
                cx.stop_propagation();
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_1()
                    .px_2()
                    .h(gpui_kit::px(32.))
                    .border_b_1()
                    .border_color(theme.border)
                    .children(dirty.then(|| editing::dirty_dot(cx)))
                    .child(
                        Button::new("save-paper-card")
                            .ghost()
                            .xsmall()
                            .label(if pending {
                                tr!("editor-saving")
                            } else if editor.tex {
                                tr!("paper-tex-preview")
                            } else {
                                tr!("editor-save")
                            })
                            .tooltip(if !editor.tex {
                                editing::save_shortcut(cx)
                            } else if cx.platform_info().is_mac() {
                                tr!("paper-tex-preview-mac-shortcut")
                            } else {
                                tr!("paper-tex-preview-shortcut")
                            })
                            .disabled(pending || (conflict && !editor.tex))
                            .on_click(move |_, window, cx| {
                                save.update(cx, |this, cx| this.request_save_card_edit(window, cx));
                            }),
                    )
                    .child(
                        Button::new("cancel-paper-card")
                            .ghost()
                            .xsmall()
                            .label(tr!("editor-stop-editing"))
                            .tooltip(tr!("editor-stop-editing-shortcut"))
                            .disabled(pending)
                            .on_click(move |_, _, cx| {
                                cancel.update(cx, |this, cx| this.request_cancel_paper_edit(cx));
                            }),
                    )
                    .children(history),
            )
            .when(editor.confirming && dirty, |pane| {
                pane.child(
                    h_flex()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .flex_wrap()
                        .text_xs()
                        .child(tr!("editor-unsaved-changes"))
                        .child(
                            Button::new("discard-paper-card")
                                .ghost()
                                .xsmall()
                                .label(tr!("editor-discard"))
                                .on_click(move |_, _, cx| {
                                    discard.update(cx, |this, cx| this.cancel_card_edit(cx));
                                }),
                        )
                        .child(
                            Button::new("keep-paper-card")
                                .ghost()
                                .xsmall()
                                .label(tr!("editor-keep-editing"))
                                .on_click(move |_, window, cx| {
                                    keep.update(cx, |this, cx| {
                                        if let Some(editor) = &mut this.card_editor {
                                            editor.confirming = false;
                                            editor
                                                .input
                                                .update(cx, |input, cx| input.focus(window, cx));
                                            let id = editor.part.card.clone();
                                            this.remeasure_card(&id);
                                            cx.notify();
                                        }
                                    });
                                }),
                        ),
                )
            })
            .children(editor.error.as_ref().map(|error| {
                div()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error.clone())
            }))
            .when(conflict, |pane| {
                pane.child(editing::conflict_banner(
                    [
                        Some(Button::new("reload-paper-card")
                            .ghost()
                            .xsmall()
                            .label(tr!("editor-reload"))
                            .disabled(pending)
                            .on_click(move |_, window, cx| {
                                reload.update(cx, |this, cx| this.reload_card_edit(window, cx))
                            })),
                        (!editor.tex).then(|| Button::new("paper-card-diff")
                            .ghost()
                            .xsmall()
                            .label(if editor.diff.is_some() {
                                tr!("editor-hide-diff")
                            } else {
                                tr!("editor-view-diff")
                            })
                            .on_click(move |_, _, cx| {
                                show_diff.update(cx, |this, cx| {
                                    if let Some(editor) = &mut this.card_editor {
                                        if let Some(latest) = &editor.conflict {
                                            editor.diff = if editor.diff.is_some() {
                                                None
                                            } else {
                                                Some(editing::conflict_diff(
                                                    &latest.body,
                                                    &editor.input.read(cx).text().to_string(),
                                                ))
                                            };
                                            let id = editor.part.card.clone();
                                            this.remeasure_card(&id);
                                            cx.notify();
                                        }
                                    }
                                })
                            })),
                        Some(Button::new("copy-paper-card").ghost().xsmall()
                            .label(tr!("editor-keep-copy"))
                            .on_click(move |_, _, cx| {
                                keep_copy.update(cx, |this, cx| {
                                    if let Some(editor) = &this.card_editor {
                                        let ext = if editor.tex { "tex" } else { "md" };
                                        let name = format!("{}.{ext}", editor.part.card);
                                        this.keep_draft_copy(&name, editor.input.read(cx).text().to_string(), cx);
                                    }
                                })
                            })),
                        (!editor.tex).then(|| Button::new("overwrite-paper-card")
                            .ghost()
                            .xsmall()
                            .label(tr!("editor-overwrite"))
                            .disabled(pending)
                            .on_click(move |_, window, cx| {
                                overwrite
                                    .update(cx, |this, cx| this.save_card_edit(true, window, cx))
                            })),
                    ].into_iter().flatten(),
                    editor.diff.clone(),
                    cx,
                ))
            })
            .when(editor.tex && conflict, |pane| {
                pane.child(div().text_xs().px_2().py_1().text_color(theme.warning)
                    .child(tr!("paper-tex-conflict")))
            })
            .children(preview.map(|preview| {
                let validation = match preview.validation {
                    Ok(()) => tr!("paper-tex-validation-passed").into(),
                    Err(issue) => tex_issue_text(issue),
                };
                let color = if preview.validation.is_ok() { theme.muted_foreground } else { theme.danger };
                v_flex().id("paper-tex-preview").gap_1().px_2().py_1().bg(theme.secondary).text_xs()
                    .child(h_flex().flex_wrap().gap_2()
                        .child(div().text_color(color).child(validation))
                        .child(Button::new("confirm-paper-tex").ghost().xsmall()
                            .label(tr!("paper-tex-confirm"))
                            .disabled(preview.validation.is_err())
                            .on_click(move |_, window, cx| {
                                confirm.update(cx, |this, cx| this.save_card_edit(conflict, window, cx));
                            })))
                    .when(!preview.diff.is_empty(), |panel| {
                        panel.child(editing::diff_view("paper-tex-diff", preview.diff.clone(), cx))
                    })
            }))
            .child(div().w_full().h(height).min_w_0().child(editing::surface(
                &editor.input,
                &self.appearance,
                editor.language,
                tr!("editor-source-editor"),
                pending || (conflict && !editor.tex),
            )))
            .child(editing::status(
                &editor.input,
                editor.language,
                dirty,
                pending,
                cx,
            ))
    }
}
