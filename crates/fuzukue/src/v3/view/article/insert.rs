//! Insert into the ordinary editor so menu edits participate in IME, selection
//! and Undo exactly as typing the original Yumark spelling would.
use super::*;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Heading,
    Strong,
    Link,
    Code,
    More,
}

#[derive(Debug, PartialEq)]
struct Edit {
    range: Range<usize>,
    text: String,
    select: Range<usize>,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Heading => tr!("v3-article-heading"),
            Self::Strong => tr!("v3-article-bold"),
            Self::Link => tr!("v3-article-link"),
            Self::Code => tr!("v3-article-code"),
            Self::More => tr!("v3-article-more"),
        }
    }

    fn edit(self, source: &str, mut range: Range<usize>) -> Option<Edit> {
        let selected = source.get(range.clone())?;
        if selected.contains(['\r', '\n']) {
            return None;
        }
        let before = &source[..range.start];
        let after = &source[range.end..];
        let at = range.start;
        let (text, select) = match self {
            Self::Heading => {
                let line = before.rsplit('\n').next()?;
                let rest = after.split(['\r', '\n']).next()?;
                let end = range.end + rest.len();
                let raw = source[at - line.len()..end].trim_start_matches([' ', '\t']);
                let base = end - raw.len();
                if raw.starts_with('#') {
                    return None;
                }
                range = base..base;
                if raw.is_empty() {
                    (
                        format!("## {}", self.label()),
                        base + 3..base + 3 + self.label().len(),
                    )
                } else {
                    (
                        "## ".to_string(),
                        at.max(base) + 3..(at + selected.len()).max(base) + 3,
                    )
                }
            }
            Self::More => {
                if !selected.is_empty() {
                    return None;
                }
                let nl = if source.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                let mut text = String::new();
                if !before.is_empty() && !before.ends_with('\n') {
                    text.push_str(nl);
                    text.push_str(nl);
                }
                text.push_str("\\more()");
                text.push_str(nl);
                text.push_str(nl);
                let cursor = at + text.len();
                (text, cursor..cursor)
            }
            Self::Link => {
                if selected.contains(['[', ']']) {
                    return None;
                }
                let label = if selected.is_empty() {
                    self.label()
                } else {
                    selected
                };
                let url = at + label.len() + 3;
                (
                    format!("[{label}](/)"),
                    if selected.is_empty() {
                        at + 1..at + 1 + label.len()
                    } else {
                        url..url + 1
                    },
                )
            }
            Self::Strong | Self::Code => {
                let (open, close) = if self == Self::Strong {
                    ("\\strong[", "]")
                } else {
                    ("`", "`")
                };
                if selected.contains(close) || (self == Self::Strong && selected.contains('[')) {
                    return None;
                }
                let inner = if selected.is_empty() {
                    self.label()
                } else {
                    selected
                };
                let begin = at + open.len();
                (format!("{open}{inner}{close}"), begin..begin + inner.len())
            }
        };
        Some(Edit {
            range,
            text,
            select,
        })
    }
}

impl Article {
    pub(super) fn insert_menu(&self, cx: &Cx) -> AnyElement {
        let owner = cx.weak_entity();
        let body = self.body.clone();
        let journal = self.journal();
        Button::new("article-insert")
            .ghost()
            .small()
            .label(tr!("v3-insert"))
            .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |mut menu, _, cx| {
                let input = body.read(cx);
                let value = input.text().clone();
                let source = value.to_string();
                let selection = input.selected_range();
                for kind in [
                    Kind::Heading,
                    Kind::Strong,
                    Kind::Link,
                    Kind::Code,
                    Kind::More,
                ] {
                    // These require the journal's helpers. A standalone paper
                    // may have no strong or inline_link binding at all.
                    if !journal && matches!(kind, Kind::Strong | Kind::Link | Kind::More) {
                        continue;
                    }
                    let edit = kind.edit(&source, selection.clone());
                    let owner = owner.clone();
                    let body = body.clone();
                    let value = value.clone();
                    let selection = selection.clone();
                    menu = menu.item(
                        PopupMenuItem::new(kind.label().to_owned())
                            .disabled(edit.is_none())
                            .on_click(move |_, w, cx| {
                                let Some(edit) = &edit else { return };
                                let _ = owner.update(cx, |desk, cx| {
                                    if !desk.foreground
                                        || w.has_marked_text(cx)
                                        || desk.special()
                                        || desk.dialogue()
                                        || !desk
                                            .article
                                            .as_ref()
                                            .is_some_and(|a| !a.full && a.body == body)
                                        || !ropes_are_instances(&value, body.read(cx).text())
                                        || selection != body.read(cx).selected_range()
                                    {
                                        return;
                                    }
                                    body.update(cx, |entry, cx| {
                                        entry.focus(w, cx);
                                        entry.replace_range_atomically(
                                            edit.range.clone(),
                                            &edit.text,
                                            w,
                                            cx,
                                        );
                                        entry.set_selected_range(edit.select.clone(), cx);
                                    });
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(kind: Kind, source: &str, range: Range<usize>) -> (String, String) {
        let Edit {
            range,
            text,
            select,
        } = kind.edit(source, range).unwrap();
        let mut result = source.to_owned();
        result.replace_range(range, &text);
        let picked = result[select].to_string();
        (result, picked)
    }

    #[test]
    fn insert_preserves_surrounding_source_and_selects_the_editable_part() {
        let text = "前🌸香り後";
        let selected = "前".len().."前🌸香り".len();
        for (kind, expected, focus) in [
            (Kind::Strong, "前\\strong[🌸香り]後", "🌸香り"),
            (Kind::Code, "前`🌸香り`後", "🌸香り"),
            (Kind::Link, "前[🌸香り](/)後", "/"),
        ] {
            let (out, choice) = apply(kind, text, selected.clone());
            assert_eq!(out, expected);
            assert_eq!(choice, focus);
        }
        for kind in [Kind::Strong, Kind::Code, Kind::Link, Kind::Heading] {
            let (_, choice) = apply(kind, "", 0..0);
            assert_eq!(choice, kind.label());
        }
    }

    #[test]
    fn blocks_preserve_indentation_and_line_endings() {
        let text = "朝\r\n    本文の続き";
        let at = "朝\r\n    本文".len();
        let (out, selected) = apply(Kind::Heading, text, at..at + "の".len());
        assert_eq!(out, "朝\r\n    ## 本文の続き");
        assert_eq!(selected, "の");
        let (out, _) = apply(Kind::Heading, text, 5..5);
        assert_eq!(out, "朝\r\n    ## 本文の続き");
        let (out, _) = apply(Kind::More, text, at..at);
        assert_eq!(out, "朝\r\n    本文\r\n\r\n\\more()\r\n\r\nの続き");
    }

    #[test]
    fn invalid_or_destructive_wrapping_is_disabled() {
        for (kind, text) in [
            (Kind::Heading, "  #:existing 章"),
            (Kind::Strong, "文字]"),
            (Kind::Code, "a`b"),
            (Kind::Link, "前[未完"),
            (Kind::More, "消さない"),
        ] {
            assert_eq!(kind.edit(text, 0..text.len()), None);
            assert_eq!(kind.edit("次\n行", 0..7), None);
            assert_eq!(kind.edit("次", 1..2), None);
        }
    }
}
