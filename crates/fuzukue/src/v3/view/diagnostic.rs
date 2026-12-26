//! Canvas diagnostics address the normalized source that was submitted.
//! Keep an old error readable during the next edit, but retire its target.
use super::*;
use fuzukue_v3::layout::missing_yumark_body;

pub(crate) struct PaperError {
    summary: String,
    detail: String,
    destination: Option<(u64, usize)>,
    missing_body: bool,
}

fn reason(message: &str) -> String {
    let first = message.lines().next().unwrap_or_default();
    if first == "Syntax" {
        tr!("v3-paper-syntax").to_owned()
    } else if missing_yumark_body(message) {
        tr!("v3-paper-indent").to_owned()
    } else if let Some(mark) = first
        .strip_prefix("expected `")
        .and_then(|s| s.strip_suffix('`'))
        .filter(|s| matches!(*s, ")" | "]" | "}" | "$" | "$$"))
    {
        tr!("v3-paper-expected", mark = mark).to_owned()
    } else {
        first.to_owned()
    }
}

// The canvas may know the line and the language server the missing
// delimiter. Keep both, but only print the same hint once.
fn message(paper: Option<&PaperError>, language: Option<&str>) -> Option<(String, String)> {
    let Some(error) = paper else {
        let hint = language?;
        return Some((reason(hint), hint.to_owned()));
    };
    let mut summary = error.summary.clone();
    let mut detail = error.detail.clone();
    if let Some(hint) = language {
        let short = reason(hint);
        if !summary.ends_with(&short) {
            summary.push_str("  ");
            summary.push_str(&short);
            detail.push('\n');
            detail.push_str(hint);
        }
    }
    Some((summary, detail))
}

impl PaperError {
    pub(crate) fn new(error: String, current: &str, revision: u64) -> Self {
        let Ok((message, file, from, to, line)) =
            serde_json::from_str::<(String, String, usize, usize, usize)>(&error)
        else {
            return Self {
                summary: error.lines().next().unwrap_or_default().to_owned(),
                detail: error,
                destination: None,
                missing_body: false,
            };
        };
        let reason = reason(&message);
        let place = format!("{file}  {}", tr!("v3-edit-line", line = line));
        Self {
            summary: format!("{place}  {reason}"),
            detail: format!("{place}  ({from}..{to})\n{message}"),
            destination: (file == fuzukue_v3::leaf(current) && from <= to)
                .then_some((revision, from)),
            missing_body: missing_yumark_body(&message),
        }
    }
}

impl Desk {
    // Appending a diagnostic below the shared editor keeps the top edge
    // of the text and drawing fixed as asynchronous results arrive.
    pub(super) fn with_diagnostics(&self, panes: impl IntoElement, cx: &Cx) -> AnyElement {
        let language = (self.panes.code()
            && !self.language.error.is_empty()
            && self.language.last.as_ref() == Some(&self.language_key()))
        .then_some(self.language.error.as_str());
        let paper = self.layout_error.as_ref().filter(|_| self.panes.paper());
        let jump = paper
            .and_then(|error| error.destination)
            .is_some_and(|(id, _)| id == self.draw_id);
        // Never attach a fresh editor hint to a previous revision or to
        // an error in a different file.
        let language = language.filter(|_| paper.is_none() || jump);
        let Some((summary, detail)) = message(paper, language) else {
            return panes.into_any_element();
        };
        let row = h_flex()
            .id("paper-error")
            .w_full()
            .flex_none()
            .gap_2()
            .px_3()
            .py_1()
            .bg(rgb(if paper.is_some() { 0xfff5e9 } else { 0xfff4dc }))
            .text_color(rgb(0x883f1d))
            .text_size(px(12.))
            .when(jump, |row| {
                row.child(
                    div()
                        .id("paper-error-location")
                        .flex_none()
                        .cursor_pointer()
                        .text_color(rgb(GREEN))
                        .underline()
                        .child(tr!("v3-paper-location"))
                        .on_click(cx.listener(|s, _, w, cx| s.show_error_location(w, cx))),
                )
            })
            .child(div().truncate().min_w_0().child(summary))
            .when(paper.is_some(), |row| {
                row.child(div().truncate().min_w_0().child(tr!("v3-paper-retry")))
            })
            .tooltip(move |w, cx| {
                gpui_kit::component::tooltip::Tooltip::new(detail.clone())
                    .max_w(px(460.))
                    .build(w, cx)
            });
        v_flex()
            .size_full()
            .min_h_0()
            .child(div().flex_1().min_h_0().w_full().child(panes))
            .child(row)
            .into_any_element()
    }

    pub(super) fn show_error_location(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.foreground || w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let Some(error) = &self.layout_error else {
            return;
        };
        let Some((_, at)) = error.destination.filter(|(id, _)| *id == self.draw_id) else {
            return;
        };
        let source = text(&self.source, cx);
        let Some(at) = paper::original_offset(&source)(at).filter(|i| source.is_char_boundary(*i))
        else {
            return;
        };
        // For a missing body the canvas points at the physical start of
        // the next line. Keep the indentation already supplied by Enter.
        let at = if error.missing_body && source[..at].ends_with('\n') {
            at + crate::indent::prefix(&source[at..]).len()
        } else {
            at
        };
        self.source_jump = None;
        self.set_panes(Panes::Both, w, cx);
        self.source
            .update(cx, |s, cx| s.set_selected_range(at..at, cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_combines_a_location_and_a_delimiter_without_repeating_body_hints() {
        assert!(message(None, None).is_none());
        let error = |text: &str| {
            let raw = json!([text, "paper.yu", 14, 14, 4]).to_string();
            PaperError::new(raw, "paper.yu", 23)
        };
        let hint = "expected `)`";
        let simple = message(None, Some(hint)).unwrap();
        assert!(simple.0.contains(')'));
        assert_eq!(simple.1, hint);
        let syntax = error("Syntax");
        let (summary, detail) = message(Some(&syntax), Some(hint)).unwrap();
        assert!(summary.starts_with(&syntax.summary) && summary.ends_with(&simple.0));
        assert!(detail.contains("paper.yu") && detail.ends_with(hint));

        let missing = error("「:」の後に本文が必要です");
        let other = "expected an indented Yumark body after `:`";
        let (summary, _) = message(Some(&missing), Some(other)).unwrap();
        assert_eq!(summary, missing.summary);
    }

    #[test]
    fn the_hint_keeps_the_example_and_only_targets_the_current_manuscript() {
        let message = "expected an indented Yumark body after `:`\n    \\proof:\n        Body";
        let raw = json!([message, "main.yu", 14, 14, 4]).to_string();
        let error = PaperError::new(raw.clone(), "原稿/main.yu", 23);
        assert_eq!(error.destination, Some((23, 14)));
        assert!(error.missing_body);
        assert!(!error.summary.contains('\n'));
        assert!(error.detail.ends_with(message));
        assert!(PaperError::new(raw, "outer.yu", 23).destination.is_none());
        assert!(PaperError::new("timeout".into(), "main.yu", 23)
            .destination
            .is_none());
    }
}
