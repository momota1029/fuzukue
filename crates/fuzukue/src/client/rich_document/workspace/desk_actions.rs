//! Act directly on the tab's viewer. Never dispatch keys to the focused widget.
use super::*;
use fuzukue_server_protocol::ui::{Action, Args, Policy, Status};

fn offset(text: &str, line: u32, column: u32) -> Option<usize> {
    let row = line.checked_sub(1)? as usize;
    let col = column.checked_sub(1)? as usize;
    let start = if row == 0 {
        0
    } else {
        text.match_indices('\n').nth(row - 1)?.0 + 1
    };
    let line = text[start..].split('\n').next()?.trim_end_matches('\r');
    line.char_indices()
        .map(|(i, _)| start + i)
        .chain(std::iter::once(start + line.len()))
        .nth(col)
}

impl Viewer {
    pub(crate) fn desk_fingerprint(&self, cx: &App) -> Option<[u8; 32]> {
        let mut hash = Sha256::new();
        hash.update(self.desk_revision()?.as_bytes());
        if let Some(input) = self.workspace.as_ref()?.source_input() {
            let editor = input.read(cx);
            let selection = editor.selected_range();
            hash.update(b"source");
            hash.update(selection.start.to_le_bytes());
            hash.update(selection.end.to_le_bytes());
            hash.update(Sha256::digest(editor.value().as_bytes()));
        } else if let Some(input) = self.manuscript_input() {
            let editor = input.read(cx);
            let selection = editor.selection().range();
            hash.update(b"manuscript");
            hash.update(selection.start.to_le_bytes());
            hash.update(selection.end.to_le_bytes());
            hash.update(Sha256::digest(self.document.source.as_bytes()));
        } else {
            return None;
        }
        for id in self.desk_children() {
            let child = &self.tex_files[&id];
            for field in [
                &id,
                &child.file.locator.relative_path,
                &child.base.revision,
                &child.text,
            ] {
                hash.update(Sha256::digest(field.as_bytes()));
            }
        }
        Some(hash.finalize().into())
    }

    pub(crate) fn desk_children(&self) -> Vec<String> {
        let mut ids = self
            .tex_files
            .iter()
            .filter(|(_, f)| f.dirty())
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        ids.sort();
        ids
    }

    pub(crate) fn desk_position(
        &mut self,
        line: Option<u32>,
        column: Option<u32>,
        page: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Status {
        if let Some(page) = page {
            return self.desk_action(
                Action::PdfPage,
                &Args {
                    page: Some(page),
                    ..Default::default()
                },
                window,
                cx,
            );
        }
        let Some(line) = line else {
            return Status::Applied;
        };
        if self.desk_input().is_none() {
            if self.has_unsaved_changes(cx) {
                return Status::Busy;
            }
            let status = self.desk_action(Action::Source, &Args::default(), window, cx);
            if status != Status::Applied {
                return status;
            }
        }
        self.desk_action(
            Action::GoTo,
            &Args {
                line: Some(line),
                column: Some(column.unwrap_or(1)),
                ..Default::default()
            },
            window,
            cx,
        )
    }

    pub(crate) fn desk_action(
        &mut self,
        action: Action,
        args: &Args,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Status {
        use Action::*;
        use Status::*;
        // Editing the source would run arbitrary new code on the next hot
        // reload, bypassing the app's explicitly shared operations.
        if matches!(action, Replace | ReplaceAll | Undo | Redo)
            && self.workspace.as_ref().is_some_and(|w| w.yumark_app.is_some())
        {
            return Unavailable;
        }
        if self.saving()
            || self.rename_pending
            || !self.desk_ready()
            || self.tex_composing(cx)
            || window.has_marked_text(cx)
        {
            return Busy;
        }
        if matches!(action, PreviewUp | PreviewDown)
            && self.reading_only()
            && self.origin.is_none()
            && self.edit.is_none()
        {
            if !self.scroll_preview_line(action == PreviewDown, window) {
                return OutOfRange;
            }
            cx.notify();
            return Applied;
        }
        if action == PreviewBack && self.reading_only() {
            if self.origin.is_some() || self.origin_task.is_some() {
                self.close_origin(window, cx);
            } else if self.return_point.is_some() {
                self.back(window, cx);
            } else {
                return Unavailable;
            }
            return Applied;
        }
        let index = args.line.unwrap_or(1).saturating_sub(1) as usize;
        if action == Inverse {
            let (Some(x @ 1..=10000), Some(y @ 1..=10000), Some(page)) = (
                args.column,
                args.line,
                args.page.and_then(|v| v.checked_sub(1)),
            ) else {
                return OutOfRange;
            };
            let (x, y) = ((x - 1) as f32 / 9999., (y - 1) as f32 / 9999.);
            let sent = if let Some(viewer) = self
                .workspace
                .as_ref()
                .filter(|w| w.settings.reference_open)
                .and_then(|w| w.reference.clone())
            {
                viewer.update(cx, |v, cx| v.desk_inverse(page as usize, x, y, window, cx))
            } else {
                self.desk_inverse(page as usize, x, y, window, cx)
            };
            return if sent { Queued } else { Unavailable };
        }
        if let Some(pdf) = self.remote_pdf() {
            if matches!(action, PdfText | PdfRect) {
                return crate::ui::pdf_selection(pdf, args, action == PdfRect, cx);
            }
            return pdf.update(cx, |p, cx| {
                if p.page_count() == 0 {
                    return Busy;
                }
                match action {
                    PdfPage => {
                        let Some(index) = args
                            .page
                            .and_then(|n| n.checked_sub(1))
                            .map(|n| n as usize)
                            .filter(|n| *n < p.page_count())
                        else {
                            return OutOfRange;
                        };
                        p.go_to_page(index, cx);
                    }
                    OutlineGo => {
                        if !p.jump_to_outline(index, cx) {
                            return OutOfRange;
                        }
                    }
                    PdfOutline if p.has_outline() => p.toggle_toc(cx),
                    PdfNext if p.current_page_index() + 1 >= p.page_count() => return OutOfRange,
                    PdfPrevious if p.current_page_index() == 0 => return OutOfRange,
                    PdfNext => p.next_page(cx),
                    PdfPrevious => p.prev_page(cx),
                    PdfZoomIn => p.zoom_in(cx),
                    PdfZoomOut => p.zoom_out(cx),
                    PdfReset => p.reset_zoom(cx),
                    PdfWidth => p.fit_width(cx),
                    PdfFit => p.fit_page(cx),
                    PdfFind => {
                        let Some(query) = args.query.as_ref().filter(|q| !q.trim().is_empty())
                        else {
                            return Unavailable;
                        };
                        p.find_text(query.clone(), cx);
                        return Queued;
                    }
                    PdfNextMatch | PdfPrevMatch if !p.has_matches() => return Unavailable,
                    PdfSearch => p.toggle_search(cx),
                    PdfNextMatch => p.next_match(cx),
                    PdfPrevMatch => p.prev_match(cx),
                    PdfSelect => p.toggle_select_mode(cx),
                    PdfArea => p.toggle_area_mode(cx),
                    _ => return Unavailable,
                }
                Applied
            });
        }
        let Some(workspace) = self.workspace.as_ref() else {
            return Unavailable;
        };
        let source = workspace.source_input().is_some();
        if action.spec().policy == Policy::Confirm
            && ((!source && action != SaveAll)
                || !self.is_editable_text()
                || action != SaveAll && self.tex_files.values().any(|file| file.dirty()))
        {
            return Unavailable;
        }
        match action {
            Compare => {
                return if self.desk_compare(cx) {
                    Applied
                } else {
                    Unavailable
                }
            }
            YumarkPage | YumarkZoom => return self.desk_yumark(args.page, cx),
            Yumark
                if source
                    && self.is_editable_text()
                    && self
                        .path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("yu")) =>
            {
                let before = workspace.yumark.is_some();
                self.toggle_yumark(window, cx);
                return if self.workspace.as_ref().is_some_and(|w| w.yumark.is_some()) == before {
                    Unavailable
                } else if before {
                    Applied
                } else {
                    Queued
                };
            }
            OutputPdf if self.is_tex() => {
                self.open_manuscript_pdf(window, cx);
                return if self
                    .workspace
                    .as_ref()
                    .is_some_and(|w| w.reference_task.is_some() || w.reference.is_some())
                {
                    Queued
                } else {
                    Unavailable
                };
            }
            BlockEdit
                if !source
                    && workspace.format == Format::Markdown
                    && self.is_editable_text()
                    && self.edit.is_none() =>
            {
                let Some(id) = self
                    .document
                    .elements
                    .iter()
                    .filter_map(|e| self.block_id(e))
                    .nth(index)
                else {
                    return OutOfRange;
                };
                self.edit_block(&id, window, cx);
                return if self.edit.is_some() {
                    Confirmation
                } else {
                    Unavailable
                };
            }
            TexChild if !source && self.is_tex() => {
                return if self.desk_tex_child(args.query.as_deref().unwrap_or_default(), window, cx)
                {
                    Applied
                } else {
                    Unavailable
                }
            }
            TexEdit | TexMath if !source && self.is_editable_text() => {
                let Some(editor) = self.manuscript_input() else {
                    return Unavailable;
                };
                return if editor.update(cx, |e, cx| {
                    e.edit_manuscript_part(index, action == TexMath, window, cx)
                }) {
                    Applied
                } else {
                    OutOfRange
                };
            }
            Source | Preview => {
                if !self.is_editable_text()
                    || action == Preview && workspace.format == Format::Source
                {
                    return Unavailable;
                }
                if source != (action == Source) {
                    self.switch_source(window, cx);
                }
                return if self.workspace.as_ref().is_some_and(|w| w.source.is_some())
                    == (action == Source)
                {
                    Applied
                } else {
                    Unavailable
                };
            }
            Save | SaveAll | SaveAbsolute => {
                if action == SaveAll && !self.is_tex()
                    || !self.source_is_dirty(cx) && self.desk_children().is_empty()
                {
                    return Unavailable;
                }
                self.save_source(window, cx);
                return if self.saving() { Queued } else { Failed };
            }
            ReferencePick => {
                self.pick_reference(window, cx);
                return Confirmation;
            }
            CitationCheck => {
                return if self.request_citation_check(cx) {
                    Queued
                } else {
                    Unavailable
                }
            }
            ReferenceToggle | SyncTex | Cite | Locations | CitationSearch | CitationKey
            | CitePick | Bibliography => {
                let caps = writing_commands(
                    workspace.format,
                    source,
                    self.is_editable_text() && (source || self.manuscript_input().is_some()),
                    self.remote.as_ref().map(|r| r.writing).unwrap_or_default(),
                );
                let tool = match action {
                    SyncTex => Tool::Pdf,
                    Cite | CitationSearch | CitePick => Tool::Cite,
                    Locations | CitationKey | Bibliography => Tool::Locations,
                    _ => Tool::Reference,
                };
                if !writing_tools(workspace.format, caps).any(|v| v == tool) {
                    return Unavailable;
                }
                match action {
                    CitationSearch | CitePick => {
                        if index >= 60 {
                            return OutOfRange;
                        }
                        self.citation_query(args.query.as_deref(), index, window, cx)
                    }
                    Bibliography if caps.citation_literature => {
                        let Some(page @ 1..=16) = args.page else {
                            return OutOfRange;
                        };
                        self.citation_literature(
                            args.query.clone().unwrap_or_default(),
                            page,
                            window,
                            cx,
                        )
                    }
                    Bibliography => return Unavailable,
                    CitationKey => {
                        let Some(key) = args.query.clone() else {
                            return Unavailable;
                        };
                        self.open_citation_locations(key, None, window, cx);
                    }
                    _ => tool.run(self, window, cx),
                }
                return match action {
                    ReferenceToggle => Applied,
                    SyncTex if self.notice.is_none() => Queued,
                    _ if window.has_active_dialog(cx) => Confirmation,
                    _ => Unavailable,
                };
            }
            _ => {}
        }
        let Some(input) = self.desk_input().cloned() else {
            return Unavailable;
        };
        input.update(cx, |editor, cx| {
            match action {
                GoTo | Select | SelectAll => {
                    let text = editor.value();
                    let range = if action == SelectAll {
                        0..text.len()
                    } else {
                        let Some(start) =
                            offset(&text, args.line.unwrap_or(0), args.column.unwrap_or(0))
                        else {
                            return OutOfRange;
                        };
                        let end = if action == Select {
                            let Some(end) = offset(
                                &text,
                                args.end_line.unwrap_or(0),
                                args.end_column.unwrap_or(0),
                            ) else {
                                return OutOfRange;
                            };
                            end
                        } else {
                            start
                        };
                        start..end
                    };
                    editor.focus_handle(cx).focus(window, cx);
                    editor.move_caret_to(range.start, false, cx);
                    if range.start != range.end {
                        editor.move_caret_to(range.end, true, cx);
                    }
                }
                Find | FindFold => {
                    let Some(query) = args.query.clone() else {
                        return Unavailable;
                    };
                    editor.set_search_query(query, action == FindFold, cx);
                    let Some(range) = editor
                        .search_session()
                        .matcher
                        .matched_ranges()
                        .first()
                        .cloned()
                    else {
                        return OutOfRange;
                    };
                    editor.move_caret_to(range.start, false, cx);
                    editor.move_caret_to(range.end, true, cx);
                }
                FindNext => {
                    if editor.next_search_match(cx).is_none() {
                        return OutOfRange;
                    }
                }
                FindPrevious => {
                    if editor.previous_search_match(cx).is_none() {
                        return OutOfRange;
                    }
                }
                FindClose => editor.close_search(cx),
                ReplaceAll => {
                    let (Some(query), Some(text)) = (
                        args.query.as_deref().filter(|q| !q.is_empty()),
                        args.text.as_deref(),
                    ) else {
                        return Unavailable;
                    };
                    let before = editor.value().to_string();
                    let hits = before.matches(query).count();
                    if hits == 0 || query == text {
                        return OutOfRange;
                    }
                    if before.len() - hits * query.len() + hits.saturating_mul(text.len())
                        > fuzukue_server_protocol::MAX_DOCUMENT_VIEW_BYTES as usize
                    {
                        return OutOfRange;
                    }
                    let after = before.replace(query, text);
                    if !fuzukue_server_protocol::valid_document_text(&after) {
                        return OutOfRange;
                    }
                    editor.replace_range_atomically(0..before.len(), &after, window, cx);
                    if editor.value().as_ref() != after.as_str() {
                        return Failed;
                    }
                }
                Replace | Undo | Redo => {
                    let before = editor.value();
                    if action == Replace {
                        let Some(text) = args.text.as_deref() else {
                            return Unavailable;
                        };
                        let range = editor.selected_range();
                        editor.replace_range_atomically(range, text, window, cx);
                    } else {
                        editor.replay_history(action == Undo, window, cx);
                    }
                    if editor.value() == before {
                        return Unavailable;
                    }
                }
                _ => return Unavailable,
            }
            Applied
        })
    }
}

#[cfg(test)]
#[test]
fn one_based_locations_never_split_utf8_or_crlf() {
    let text = "文😀\r\nx\n";
    for (line, col, expected) in [
        (1, 1, Some(0)),
        (1, 2, Some(3)),
        (1, 3, Some(7)),
        (1, 4, None),
        (2, 1, Some(9)),
        (3, 1, Some(11)),
        (4, 1, None),
        (0, 1, None),
        (1, 0, None),
    ] {
        assert_eq!(offset(text, line, col), expected);
    }
}
