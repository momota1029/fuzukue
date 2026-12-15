use super::*;
use fuzukue_cards::latex_book::scan;
use gpui_kit::component::input::EditorState;
use sudare_gpui::{SourceRange, SudaRe};

#[derive(Clone, PartialEq)]
pub(super) enum Target {
    Raw(Entity<EditorState>),
    Manuscript(Entity<SudaRe>),
}

impl Target {
    pub(super) fn active(viewer: &Viewer) -> Option<Self> {
        if !viewer.is_editable_text()
            || viewer.is_source_format()
            || viewer.rename_pending
            || viewer.saving()
            || !viewer.remote.as_ref()?.writing.citations
        {
            return None;
        }
        if let Some(input) = viewer.workspace.as_ref()?.source_input() {
            Some(Self::Raw(input.clone()))
        } else {
            viewer.manuscript_input().cloned().map(Self::Manuscript)
        }
    }

    pub(super) fn snapshot(&self, cx: &App) -> (String, usize) {
        match self {
            Self::Raw(input) => {
                let state = input.read(cx);
                (state.value().to_string(), state.cursor())
            }
            Self::Manuscript(input) => {
                let state = input.read(cx);
                (state.source().to_owned(), state.selection().head.byte)
            }
        }
    }

    pub(super) fn insert(
        &self,
        snapshot: &(String, usize),
        key: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        // The picker can outlive a reload or an edit on another device.
        if &self.snapshot(cx) != snapshot {
            return false;
        }
        let Some((at, text)) = insertion(&snapshot.0, snapshot.1, key) else {
            return false;
        };
        if text.is_empty() {
            return true;
        }
        match self {
            Self::Raw(input) => input.update(cx, |state, cx| {
                state.replace_range_atomically(at..at, &text, window, cx);
                state.cursor() == at + text.len()
            }),
            // The SudaRe edit callback borrows Viewer to update its source map.
            // Do not hold a mutable borrow of Viewer across this call.
            Self::Manuscript(input) => input.update(cx, |state, cx| {
                state
                    .replace_range(SourceRange::new(at, at), text, cx)
                    .unwrap_or(false)
            }),
        }
    }
}

/// Return a single insertion, keeping the command, options and surrounding text intact.
fn insertion(source: &str, caret: usize, key: &str) -> Option<(usize, String)> {
    if !source.is_char_boundary(caret)
        || key.is_empty()
        || key.contains([',', '{', '}', '\\', '%'])
        || key.contains(char::is_whitespace)
    {
        return None;
    }
    if let Some((body, start)) = citation_body(source, caret) {
        let trimmed = body.trim_end();
        if body.split(',').any(|part| part.trim() == key) || trimmed.trim_start() == "*" {
            return Some((caret, String::new()));
        }
        let separator = if trimmed.is_empty() || trimmed.ends_with(',') {
            ""
        } else {
            ","
        };
        return Some((start + trimmed.len(), format!("{separator}{key}")));
    }
    Some((caret, format!(r"\cite{{{key}}}")))
}

fn citation_body(source: &str, caret: usize) -> Option<(&str, usize)> {
    for command in scan::tokens(source).take_while(|token| token.end <= caret) {
        if &source[command.clone()] == r"\end"
            && scan::argument(source, command.end, '{', '}')
                .is_some_and(|(name, _)| name == "document")
        {
            break;
        }
        if !matches!(
            &source[command.clone()],
            r"\cite"
                | r"\citep"
                | r"\citet"
                | r"\parencite"
                | r"\textcite"
                | r"\autocite"
                | r"\footcite"
                | r"\nocite"
        ) {
            continue;
        }
        let after = scan::starred(source, command.end);
        let after = scan::optional(source, scan::optional(source, after));
        let Some((body, end)) = scan::argument(source, after, '{', '}') else {
            continue;
        };
        let start = end - 1 - body.len();
        if !(start..end).contains(&caret) {
            continue;
        }
        return Some((body, start));
    }
    None
}

pub(super) fn key_at(source: &str, caret: usize) -> Option<String> {
    let (body, start) = citation_body(source, caret)?;
    // Keep byte positions intact across comments, including commented commas.
    let mut offset = 0;
    while offset < body.len() {
        let left = scan::whitespace(body, offset);
        let end = body[left..]
            .find([',', '%'])
            .map_or(body.len(), |n| left + n);
        let key = body[left..end].trim_end();
        if (start + left..=start + left + key.len()).contains(&caret)
            && !key.is_empty()
            && key != "*"
            && !key.contains(['\\', '{', '}'])
        {
            return Some(key.to_owned());
        }
        let next = scan::whitespace(body, end);
        if !body[next..].starts_with(',') {
            break;
        }
        offset = next + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_only_the_key_under_the_caret() {
        for (source, expected) in [
            (r"\footcite*[see][p.2]{first,sec|ond}", Some("second")),
            ("\\cite{a, % commented, key\n 表|題}", Some("表題")),
            (r"\cite{abc|,b}", Some("abc")),
            (r"\cite{a, | b}", None),
            (r"\citep[|note]{a}", None),
            (r"\nocite{*|}", None),
            (r"\end{document}\cite{a|}", None),
            (r"% \cite{b|}", None),
        ] {
            let caret = source.find('|').unwrap();
            assert_eq!(key_at(&source.replace('|', ""), caret).as_deref(), expected);
        }
    }

    #[test]
    fn citations_insert_at_utf8_caret_or_extend_existing_command_once() {
        for (before, after) in [
            ("é|β", r"é\cite{new}β"),
            (r"\cite{|}", r"\cite{new}"),
            (r"\cite{a|,b}", r"\cite{a,b,new}"),
            (r"\cite{a,|}", r"\cite{a,new}"),
            (r"\citep*[see][p.2]{|a }", r"\citep*[see][p.2]{a,new }"),
            (r"\parencite{new|}", r"\parencite{new}"),
            (r"\nocite{*|}", r"\nocite{*}"),
            (r"\cite{a}|", r"\cite{a}\cite{new}"),
        ] {
            let caret = before.find('|').unwrap();
            let mut text = before.replace('|', "");
            let (at, value) = insertion(&text, caret, "new").unwrap();
            text.insert_str(at, &value);
            assert_eq!(text, after);
        }
        assert!(insertion("é", 1, "key").is_none());
        assert!(insertion("abc", 1, "a,b").is_none());
    }
}
