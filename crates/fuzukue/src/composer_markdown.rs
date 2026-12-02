//! Editing commands and draft observation for the chat composer.

use std::ops::Range;

use gpui_kit::{
    component::input::{InputEvent, TextareaState},
    Context, Entity, Window,
};
use markdown::mdast::Node;

use super::{
    markdown_editor::{node_range, parse_ast},
    Workbench,
};

pub(super) fn continue_line(
    source: &str,
    selection: Range<usize>,
) -> Option<(Range<usize>, String)> {
    let start = source[..selection.start].rfind('\n').map_or(0, |i| i + 1);
    let end = source[selection.start..]
        .find('\n')
        .map_or(source.len(), |i| selection.start + i);
    let line = &source[start..end];

    let mut after_quotes = line;
    let mut last_quote = None;
    while let Some(rest) = after_quotes
        .trim_start_matches([' ', '\t'])
        .strip_prefix('>')
    {
        last_quote = Some(line.len() - after_quotes.len());
        after_quotes = rest.strip_prefix([' ', '\t']).unwrap_or(rest);
    }
    let item = after_quotes.trim_start_matches([' ', '\t']);
    let (prefix, body, next_marker, empty_start) = if let Some((body, marker)) = list_item(item) {
        (
            &line[..line.len() - item.len()],
            body,
            marker,
            line.len() - after_quotes.len(),
        )
    } else {
        let last_quote = last_quote?;
        let prefix = line.len() - line[last_quote..].trim_start_matches([' ', '\t']).len();
        (&line[..prefix], after_quotes, "> ".to_owned(), last_quote)
    };
    let body_start = end - body.len();
    if selection.start < body_start || selection.end > end || in_code_fence(source, selection.start)
    {
        return None;
    }
    if body.trim().is_empty() {
        return Some((start + empty_start..end, String::new()));
    }
    Some((selection, format!("\n{prefix}{next_marker}")))
}

fn list_item(item: &str) -> Option<(&str, String)> {
    let digits = item.bytes().take_while(u8::is_ascii_digit).count();
    let marker = item.get(digits..)?.chars().next()?;
    let rest = item.get(digits + marker.len_utf8()..)?;
    let body = if rest.is_empty() {
        rest
    } else {
        rest.strip_prefix([' ', '\t'])?
    };
    match (digits, marker) {
        (0, '-' | '*' | '+') => {
            let task_body = ["[ ]", "[x]", "[X]"].iter().find_map(|marker| {
                let rest = body.trim_start_matches([' ', '\t']).strip_prefix(marker)?;
                if rest.is_empty() {
                    Some(rest)
                } else {
                    rest.strip_prefix([' ', '\t'])
                }
            });
            Some(task_body.map_or_else(
                || (body, format!("{marker} ")),
                |body| (body, format!("{marker} [ ] ")),
            ))
        }
        (1.., '.' | ')') => {
            let number = item[..digits].parse::<u64>().ok()?.checked_add(1)?;
            Some((body, format!("{number}{marker} ")))
        }
        _ => None,
    }
}

fn in_code_fence(source: &str, offset: usize) -> bool {
    if !source.contains("```") && !source.contains("~~~") {
        return false;
    }
    // The parser understands fences nested under lists and quotes, including
    // an unfinished fence while typing. On a parse failure, keep Enter plain.
    let Some(root) = parse_ast(source) else {
        return true;
    };
    let mut nodes = vec![&root];
    while let Some(node) = nodes.pop() {
        if matches!(node, Node::Code(_))
            && node_range(node).is_some_and(|range| {
                let start = &source[range.start..];
                range.start <= offset
                    && offset <= range.end
                    && (start.starts_with("```") || start.starts_with("~~~"))
            })
        {
            return true;
        }
        if let Some(children) = node.children() {
            nodes.extend(children);
        }
    }
    false
}

use fuzukue_proto::{
    slash::{Spec, COMMANDS},
    AgentBackend,
};

#[derive(Default)]
pub(super) struct CommandPalette {
    pub selected: usize,
    pub dismissed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CommandKey {
    Move(usize),
    Complete(&'static str),
    Dismiss,
    Send,
}

pub(super) fn command_candidates(text: &str, backend: AgentBackend) -> Vec<Spec> {
    let Some(prefix) = text.strip_prefix('/') else {
        return Vec::new();
    };
    if prefix.starts_with('/') || prefix.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    COMMANDS
        .iter()
        .copied()
        .filter(|spec| spec.available(backend) && spec.name.starts_with(prefix))
        .collect()
}

impl CommandPalette {
    pub(super) fn key(
        &self,
        text: &str,
        backend: AgentBackend,
        key: &str,
        composing: bool,
    ) -> Option<CommandKey> {
        if composing || text.contains(['\r', '\n']) {
            return None;
        }
        let choices = if self.dismissed {
            Vec::new()
        } else {
            command_candidates(text, backend)
        };
        if let Some(selected) = choices.get(self.selected.min(choices.len().saturating_sub(1))) {
            return Some(match key {
                "up" => CommandKey::Move((self.selected + choices.len() - 1) % choices.len()),
                "down" => CommandKey::Move((self.selected + 1) % choices.len()),
                "escape" => CommandKey::Dismiss,
                "tab" => CommandKey::Complete(selected.name),
                "enter" if text.strip_prefix('/') == Some(selected.name) => CommandKey::Send,
                "enter" => CommandKey::Complete(selected.name),
                _ => return None,
            });
        }
        if key == "enter" && fuzukue_proto::slash::is_command(text) && text.len() > 1 {
            return Some(CommandKey::Send);
        }
        None
    }
}

#[derive(Default)]
pub(super) struct ComposerMarkdown {
    pub(super) drafts: Option<super::chat::ComposerDrafts>,
    pub(super) composing: bool,
    pub(super) command_palette: CommandPalette,
}

pub(super) fn restore_draft(
    this: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> bool {
    this.restore_composer_draft(window, cx)
}

pub(super) fn observe(
    input: &Entity<TextareaState>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    let view = cx.weak_entity();
    let id = window.window_handle().window_id();
    cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle().window_id() != id
            || event.keystroke.modifiers.modified()
            || !matches!(
                event.keystroke.key.as_str(),
                "enter" | "up" | "down" | "tab" | "escape"
            )
        {
            return;
        }
        if view
            .update(cx, |this, cx| {
                this.composer_command_key(&event.keystroke.key, window, cx)
            })
            .unwrap_or(false)
        {
            cx.stop_propagation();
        }
    })
    .detach();
    cx.subscribe_in(input, window, |this, _, event, _, cx| {
        if matches!(event, InputEvent::Change) {
            this.composer_markdown.command_palette = CommandPalette::default();
            this.record_composer_text(cx);
        }
    })
    .detach();
    // Workspace and thread transitions already notify the Workbench after
    // replacing its conversation state. Restore the composer at that boundary.
    cx.observe_in(&cx.entity(), window, |this, _, window, cx| {
        if restore_draft(this, window, cx) {
            cx.notify();
        }
    })
    .detach();
    cx.on_app_quit(|this, _| {
        this.flush_composer_drafts();
        std::future::ready(())
    })
    .detach();
    cx.observe_in(input, window, |this, input, window, cx| {
        this.composer_markdown.composing = super::composing(&input, window, cx);
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_continues_markdown_items() {
        for (initial, expected) in [
            ("- a|", "- a\n- "),
            ("* a|", "* a\n* "),
            ("+ a|", "+ a\n+ "),
            ("1. a|", "1. a\n2. "),
            ("9. a|", "9. a\n10. "),
            ("99) a|", "99) a\n100) "),
            ("- [ ] a|", "- [ ] a\n- [ ] "),
            ("- [x] a|", "- [x] a\n- [ ] "),
            ("  \t- a|", "  \t- a\n  \t- "),
            ("- 日本語|続き\n次の行", "- 日本語\n- 続き\n次の行"),
            ("- a\n- b\n- |", "- a\n- b\n"),
            ("  + |\n次の行", "\n次の行"),
            ("2. |", ""),
            ("- [ ] |", ""),
            ("> 引用|", "> 引用\n> "),
            ("> |", ""),
            ("> > 引用|", "> > 引用\n> > "),
            ("> - a|", "> - a\n> - "),
            ("> - |", "> "),
        ] {
            let caret = initial.find('|').unwrap();
            let mut result = initial.replacen('|', "", 1);
            let (range, replacement) = continue_line(&result, caret..caret)
                .unwrap_or_else(|| panic!("expected continuation for {initial:?}"));
            result.replace_range(range, &replacement);
            assert_eq!(result, expected, "{initial:?}");
        }
    }

    #[test]
    fn enter_stays_plain_in_code_fences_and_outside_markdown_items() {
        for source in [
            "plain|",
            "-| a",
            "-word|",
            "2)word|",
            "~~~md\n- a|\n~~~",
            "~~~md\n- a|",
            "> ~~~\n> - a|\n> ~~~",
            "- ~~~\n  - a|\n  ~~~",
        ] {
            let caret = source.find('|').unwrap();
            assert_eq!(
                continue_line(&source.replacen('|', "", 1), caret..caret),
                None,
                "{source:?}"
            );
        }
        let backticks = "\u{60}".repeat(3);
        let source = format!("{backticks}\n- a\n{backticks}\n- b");
        let inside = source.find("a\n").unwrap() + 1;
        assert_eq!(continue_line(&source, inside..inside), None);
        assert_eq!(
            continue_line(&source, source.len()..source.len()),
            Some((source.len()..source.len(), "\n- ".to_owned())),
        );
    }
}

#[cfg(test)]
mod command_palette_tests {
    use super::*;

    #[test]
    fn filters_only_the_first_word_on_a_single_line() {
        let names = |text| {
            command_candidates(text, AgentBackend::Claude)
                .into_iter()
                .map(|command| command.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("/c"), ["compact", "clear"]);
        assert_eq!(names("/pace"), ["pace"]);
        for text in [
            " /c", "//c", "/c ", "/c\ntext", "/c\rtext", "/c\ttext", "hello /c", "/unknown",
        ] {
            assert!(names(text).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn navigates_completes_and_sends_without_handling_preedit() {
        let backend = AgentBackend::Codex;
        let mut palette = CommandPalette::default();
        assert_eq!(
            palette.key("/c", backend, "up", false),
            Some(CommandKey::Move(1))
        );
        assert_eq!(
            palette.key("/c", backend, "enter", false),
            Some(CommandKey::Complete("compact"))
        );
        palette.selected = 1;
        assert_eq!(
            palette.key("/c", backend, "down", false),
            Some(CommandKey::Move(0))
        );
        assert_eq!(
            palette.key("/c", backend, "tab", false),
            Some(CommandKey::Complete("clear"))
        );
        assert_eq!(
            palette.key("/clear", backend, "enter", false),
            Some(CommandKey::Send)
        );
        assert_eq!(
            palette.key("/compact keep this", backend, "enter", false),
            Some(CommandKey::Send)
        );
        assert_eq!(
            palette.key("/c", backend, "escape", false),
            Some(CommandKey::Dismiss)
        );
        for key in ["up", "down", "tab", "enter", "escape"] {
            assert_eq!(palette.key("/clear", backend, key, true), None);
            assert_eq!(palette.key("/clear\npaste", backend, key, false), None);
        }
        palette.dismissed = true;
        assert_eq!(palette.key("/c", backend, "tab", false), None);
        assert_eq!(
            palette.key("/clear", backend, "enter", false),
            Some(CommandKey::Send)
        );
    }
}
