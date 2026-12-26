//! Keep formula edits, row styles, coefficients and navigation in a single
//! undo sequence. The board still receives just one step when it is applied.
use super::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Edit {
    Separate,
    Typing(usize),
    Drag,
    Zoom,
}

#[derive(Clone)]
struct State {
    text: String,
    selection: Range<usize>,
    fields: [String; 7],
    styles: [Style; 6],
    template: Option<Rc<str>>,
    // Keep the last good picture even when undo returns to an invalid row.
    graph: Graph,
    error: Option<graph::Error>,
    visible: bool,
}

impl State {
    fn capture(sheet: &Sheet, cx: &App) -> Self {
        let editor = sheet.editor.read(cx);
        Self {
            text: editor.text().to_string(),
            selection: editor.selected_range(),
            fields: std::array::from_fn(|i| sheet.fields[i].read(cx).value().to_string()),
            styles: sheet.styles,
            template: sheet.template.clone(),
            graph: sheet.graph.clone(),
            error: sheet.error,
            visible: sheet.visible,
        }
    }

    fn same_content(&self, other: &Self) -> bool {
        self.text == other.text
            && self.fields == other.fields
            && self.styles == other.styles
            && self.graph.axes == other.graph.axes
            && self.graph.grid == other.graph.grid
            && self.template == other.template
    }

    fn weight(&self) -> usize {
        self.text.len() + self.template.as_ref().map_or(0, |s| s.len())
    }
}

#[derive(Default)]
pub(super) struct History {
    current: Option<State>,
    past: Vec<State>,
    future: Vec<State>,
    group: Option<(Edit, Instant)>,
}

impl History {
    pub(super) fn available(&self, redo: bool) -> bool {
        if redo {
            !self.future.is_empty()
        } else {
            !self.past.is_empty()
        }
    }

    pub(super) fn finish(&mut self) {
        self.group = None;
    }

    pub(super) fn cursor(&mut self, text: &str, selection: Range<usize>) {
        if let Some(state) = self.current.as_mut().filter(|s| s.text == text) {
            if state.selection != selection {
                state.selection = selection;
                if matches!(self.group, Some((Edit::Typing(0), _))) {
                    self.finish();
                }
            }
        }
    }

    fn push(&mut self, state: State, edit: Edit) {
        let Some(prev) = self.current.replace(state) else {
            return;
        };
        let next = self.current.as_ref().unwrap();
        if prev.same_content(next) {
            return;
        }
        self.future.clear();
        let group = match edit {
            // Large insertions (including pastes) should be individually undoable.
            Edit::Typing(0) if prev.text.len().abs_diff(next.text.len()) > 4 => Edit::Separate,
            other => other,
        };
        let merge = self.group.is_some_and(|(key, time)| {
            key == group && (group == Edit::Drag || time.elapsed() < Duration::from_millis(650))
        });
        if !merge {
            self.past.push(prev);
            let mut total = self.past.iter().map(State::weight).sum::<usize>();
            while self.past.len() > 80 || (self.past.len() > 1 && total > 8_000_000) {
                total -= self.past.remove(0).weight();
            }
        }
        self.group = (group != Edit::Separate).then(|| (group, Instant::now()));
    }

    fn step(&mut self, redo: bool) -> Option<&State> {
        self.finish();
        let (from, to) = if redo {
            (&mut self.future, &mut self.past)
        } else {
            (&mut self.past, &mut self.future)
        };
        to.push(self.current.replace(from.pop()?)?);
        self.current.as_ref()
    }
}

impl Sheet {
    pub(super) fn original_field(&self, i: usize) -> &str {
        &self.history.current.as_ref().expect("open sheet").fields[i]
    }

    pub(super) fn remember(&mut self, cx: &App, edit: Edit) {
        // Only commit a curve pull on mouse-up. Esc and returning to the
        // original point must preserve both redo and a field such as π/2.
        if matches!(self.drag, Some(Drag::Pull { .. })) {
            return;
        }
        self.history.push(
            State::capture(self, cx),
            if self.drag.is_some() {
                Edit::Drag
            } else {
                edit
            },
        );
    }

    pub(super) fn restore(&mut self, redo: bool, w: &mut Window, cx: &mut Context<Board>) {
        if self.drag.is_some() {
            return;
        }
        let Some(state) = self.history.step(redo) else {
            return;
        };
        self.template = state.template.clone();
        self.graph = state.graph.clone();
        self.styles = state.styles;
        self.error = state.error;
        self.visible = state.visible;
        self.editor.update(cx, |e, cx| {
            if e.text().to_string() != state.text {
                e.set_value(state.text.clone(), w, cx);
            }
            e.set_selected_range(state.selection.clone(), cx);
        });
        for (field, text) in self.fields.iter().zip(&state.fields) {
            if field.read(cx).value().as_str() != text {
                field.update(cx, |e, cx| e.set_value(text.clone(), w, cx));
            }
        }
        self.sync_cursor(cx);
        self.update_marks();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(text: &str) -> State {
        State {
            text: text.into(),
            selection: text.len()..text.len(),
            fields: ["1", "1", "0", "-6", "6", "-3", "3"].map(String::from),
            styles: std::array::from_fn(Graph::default_style),
            template: None,
            graph: Graph::new("x", DEFAULT_LIMITS, DEFAULT_PARAMS, true, true).unwrap(),
            error: None,
            visible: true,
        }
    }

    #[test]
    fn pan_and_slider_have_separate_steps_and_retain_unfinished_input() {
        let mut h = History::default();
        h.push(state("x"), Edit::Separate);
        let mut next = state("x +");
        next.error =
            Some(Graph::new("x +", DEFAULT_LIMITS, DEFAULT_PARAMS, true, true).unwrap_err());
        h.push(next.clone(), Edit::Typing(0));
        for i in 1..=60 {
            next.fields[3] = (-i).to_string();
            h.push(next.clone(), Edit::Drag);
        }
        h.finish();
        next.fields[0] = "2.5".into();
        h.push(next.clone(), Edit::Drag);
        h.finish();
        let first = h.step(false).unwrap();
        assert_eq!(first.fields[0], "1");
        assert_eq!(first.fields[3], "-60");
        assert_eq!(first.error, next.error);
        assert_eq!(h.step(false).unwrap().fields[3], "-6");
        assert_eq!(h.step(false).unwrap().text, "x");
        assert!(!h.available(false));
        assert_eq!(h.step(true).unwrap().text, "x +");
        h.push(state("x + 1"), Edit::Typing(0));
        assert!(!h.available(true));
    }

    #[test]
    fn moving_the_cursor_does_not_create_an_edit_or_destroy_redo() {
        let mut h = History::default();
        h.push(state("x+1"), Edit::Separate);
        h.cursor("x+1", 0..1);
        h.push(state("sin(x)+1"), Edit::Separate);
        assert_eq!(h.step(false).unwrap().selection, 0..1);
        h.push(state("x+1"), Edit::Separate);
        assert!(!h.available(false));
        assert_eq!(h.step(true).unwrap().text, "sin(x)+1");
    }
}
