//! A code draft and its last readable drawing. The manuscript does not
//! receive keystrokes, intermediate syntax or undo actions from this editor.
use super::*;
use source::Fragment;

pub(super) struct Draft {
    pub editor: Input,
    pub scene: Drawing,
    original: String,
    pub fragment: Option<Fragment>,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    map: source::CodeMap,
    pub highlight: Option<Selection>,
    pub error: Option<usize>,
    pub font: String,
}

impl Draft {
    fn update(&mut self, text: &str) -> Option<String> {
        let parsed = match &self.fragment {
            Some(part) => part.splice(text),
            None => Drawing::mapped(text).map(|(scene, map)| (text.to_owned(), scene, map)),
        };
        match parsed {
            Ok((source, next, map)) => {
                self.map = map;
                self.scene = next;
                self.error = None;
                Some(source)
            }
            Err(line) => {
                self.error = Some(line);
                None
            }
        }
    }

    fn selected(&self, local: Range<usize>) -> Option<Selection> {
        let start = self.fragment.as_ref().map_or(0, |part| part.range.start);
        self.map
            .selection_at(start + local.start..start + local.end)
            .or_else(|| self.fragment.as_ref().map(|part| part.pick.clone()))
    }

    fn local(&self, pick: &Selection, len: usize) -> Option<Range<usize>> {
        let r = self
            .map
            .range(pick)
            .or_else(|| self.map.command(pick.object?))?;
        self.local_range(r, len)
    }

    fn local_range(&self, r: Range<usize>, len: usize) -> Option<Range<usize>> {
        match &self.fragment {
            Some(part) => part.local(r, len),
            None => Some(r),
        }
    }
}

// An empty drawing can also be a handwritten one-line command. Place
// the caret inside its braces and preserve any existing line breaks.
fn empty_cursor(code: &mut String) -> usize {
    let Some(start) = code.find('{').map(|i| i + 1) else {
        return 0;
    };
    let Some((body, _)) = code[start..].split_once('}') else {
        return start;
    };
    if body == "\n" {
        code.insert_str(start + 1, "    \n");
        start + 5
    } else {
        let at = body.find('\n').map_or(0, |i| i + 1);
        start + at + body[at..].split('\n').next().unwrap_or_default().len()
    }
}

impl Board {
    pub(super) fn open_draft(
        &mut self,
        part: Option<Selection>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Keep the user's original layout until the drawing actually changes.
        let mut code = self
            .target
            .draft(&self.source, &self.drawing, self.template.as_deref());
        let cursor = if self.drawing.objects.is_empty() {
            empty_cursor(&mut code)
        } else {
            0
        };
        let fragment = if let Some(pick) = part {
            let Ok((scene, map)) = Drawing::mapped(&code) else {
                return;
            };
            let Some(fragment) = Fragment::new(code.clone(), &scene, &map, &pick) else {
                return;
            };
            Some(fragment)
        } else {
            None
        };
        self.show_source(code, fragment, cursor, w, cx);
    }

    pub(super) fn show_source(
        &mut self,
        code: String,
        fragment: Option<Fragment>,
        cursor: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible = fragment
            .as_ref()
            .map_or(code.as_str(), Fragment::text)
            .to_owned();
        let editor = cx.new(|cx| {
            EditorState::new(w, cx)
                .soft_wrap(true)
                .line_number(true)
                .default_value(visible.clone())
        });
        cx.subscribe(&editor, |board, editor, event, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(draft) = board.draft.as_mut().filter(|d| d.editor == editor) {
                    let edit = editor.read(cx);
                    if draft.update(&edit.text().to_string()).is_some() {
                        draft.highlight = draft.selected(edit.selected_range());
                    }
                    cx.notify();
                }
            }
        })
        .detach();
        cx.observe(&editor, |board, editor, cx| {
            if let Some(draft) = board
                .draft
                .as_mut()
                .filter(|d| d.editor == editor && d.error.is_none())
            {
                let highlight = draft.selected(editor.read(cx).selected_range());
                if highlight != draft.highlight {
                    draft.highlight = highlight;
                    cx.notify();
                }
            }
        })
        .detach();
        let Some(owner) = self.owner.upgrade() else {
            self.error = tr!("v3-draw-stale").into();
            return;
        };
        let mut draft = Draft {
            editor: editor.clone(),
            scene: self.drawing.clone(),
            original: code,
            fragment,
            bounds: Rc::default(),
            map: source::CodeMap::default(),
            highlight: None,
            error: None,
            font: owner.read(cx).appearance.code_family(),
        };
        let _ = draft.update(&visible);
        let selection = if draft.fragment.is_some() {
            draft
                .local(&self.pick, visible.len())
                .unwrap_or(0..visible.len())
        } else {
            draft.map.range(&self.pick).unwrap_or(cursor..cursor)
        };
        draft.highlight = draft.selected(selection.clone());
        self.draft = Some(draft);
        editor.update(cx, |edit, cx| {
            edit.set_selected_range(selection, cx);
            edit.focus(w, cx);
        });
    }

    pub(super) fn preview_press(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        if draft.error.is_some() || w.has_marked_text(cx) {
            return;
        }
        let Some(b) = draft
            .bounds
            .get()
            .filter(|b| !b.is_empty() && b.contains(&e.position))
        else {
            return;
        };
        let at = Viewport::default().units(b, draft.scene.size, e.position);
        let radius = 8. * draft.scene.size.0 as f32 / f32::from(b.size.width);
        let Some(pick) = draft.scene.knob_at(at, radius).or_else(|| {
            draft
                .scene
                .objects
                .iter()
                .rposition(|o| o.hit(at, radius))
                .map(Selection::whole)
        }) else {
            return;
        };
        let len = draft.editor.read(cx).text().len();
        let object = &draft.scene.objects[pick.object.unwrap()];
        let range = if let Some(graph) = &object.graph {
            // A graph is a single board object, but each of its curves
            // points to a different command in the source editor.
            let (a, z) = object.corners();
            let Pt(width, height) = z - a;
            let Pt(x, y) = at - a;
            let scale = f32::from(b.size.width) as f64 / draft.scene.size.0 as f64;
            graph
                .hit(
                    [x as f64 / width as f64, y as f64 / height as f64],
                    [width as f64 * scale, height as f64 * scale],
                    8.,
                )
                .and_then(|i| draft.map.series(pick.object?, i))
                .and_then(|r| draft.local_range(r, len))
        } else {
            draft.local(&pick, len)
        };
        let Some(range) = range else {
            return;
        };
        draft.highlight = Some(pick);
        draft.editor.update(cx, |edit, cx| {
            edit.set_selected_range(range, cx);
            edit.focus(w, cx);
        });
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn finish_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(draft) = self.draft.as_mut() {
            let visible = draft.editor.read(cx).text().to_string();
            let Some(raw) = draft.update(&visible) else {
                draft.editor.update(cx, |e, cx| e.focus(w, cx));
                return false;
            };
            let draft = self.draft.take().unwrap();
            if let Some(sheet) = self.plot.as_mut() {
                if let Some(row) = draft.fragment.as_ref().and_then(|f| f.row) {
                    if draft.original != raw {
                        sheet.update_series(row, raw, &draft.scene, w, cx);
                    }
                    sheet.focus(w, cx);
                    return true;
                }
            }
            let pick = draft.selected(draft.editor.read(cx).selected_range());
            if draft.scene != self.drawing || raw.trim() != draft.original.trim() {
                if draft.scene.size != self.drawing.size {
                    self.view = Viewport::default();
                }
                let template = raw.trim().replace("\r\n", "\n");
                self.record(
                    Change::Code(draft.scene, Some(template)),
                    pick.unwrap_or_default(),
                );
                self.tool = Tool::Select;
            } else if let Some(pick) = pick {
                self.pick = pick;
                self.tool = Tool::Select;
            }
            self.sync_style(w, cx);
            self.reveal();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_draft_can_reopen_and_accept_a_shape_even_on_one_line() {
        for body in ["{}", "{  }", "{\n}", "{\n    \n}", "{\n  \n  \n}"] {
            let mut code = format!("\\drawing(\n  12000, 6000, {body})");
            let cursor = empty_cursor(&mut code);
            assert!(code[..cursor].contains('{') && code[cursor..].contains('}'));
            code.insert_str(cursor, "draw(circle(pt(2000, 2000), 1000))");
            assert!(Drawing::parse(&code).is_some());
        }
        let mut inline = r"\drawing(12000, 6000, {})".to_string();
        let cursor = empty_cursor(&mut inline);
        assert_eq!(&inline[cursor..], "})");
        assert_eq!(inline, r"\drawing(12000, 6000, {})");
    }
}
