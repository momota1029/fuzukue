/// The edit to insert at the composer caret and the caret's byte offset within it.
pub(super) fn quote_insertion(draft: &str, caret: usize, selection: &str) -> Option<(String, usize)> {
    if selection.trim().is_empty() {
        return None;
    }

    let (before, after) = draft.split_at(caret);
    let mut edit = String::new();
    if !before.is_empty() {
        let trailing_breaks = before.bytes().rev().take_while(|&byte| byte == b'\n').count();
        edit.push_str(&"\n\n"[trailing_breaks.min(2)..]);
    }
    edit.push_str(&format_quote(selection));
    edit.push_str("\n\n");
    let reply = edit.len();
    if !after.is_empty() && !after.starts_with('\n') {
        edit.push('\n');
    }
    Some((edit, reply))
}

fn format_quote(selection: &str) -> String {
    let selection = selection.replace("\r\n", "\n").replace('\r', "\n");
    selection.trim_matches('\n').split('\n')
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(draft: &str, caret: usize, selected: &str) -> String {
        let (edit, reply) = quote_insertion(draft, caret, selected).unwrap();
        format!("{}{}|{}{}", &draft[..caret], &edit[..reply], &edit[reply..], &draft[caret..])
    }

    #[test]
    fn quotes_every_line_and_leaves_an_empty_reply_line() {
        assert_eq!(insert("", 0, "first\r\n\r\n  second\n"), "> first\n> \n>   second\n\n|");
        assert_eq!(quote_insertion("", 0, " \n"), None);
    }

    #[test]
    fn inserts_at_the_caret_without_losing_the_draft() {
        assert_eq!(insert("前後", "前".len(), "q"), "前\n\n> q\n\n|\n後");
        assert_eq!(insert("a\n\nb", 3, "q"), "a\n\n> q\n\n|\nb");
        assert_eq!(insert("a\nb", 1, "q"), "a\n\n> q\n\n|\nb");
        assert_eq!(insert("a\n", 2, "q"), "a\n\n> q\n\n|");
    }

    #[test]
    fn preserves_long_markdown_without_cutting_syntax() {
        let text = format!("```rust\n{}\n\nend\n```", "x".repeat(4000));
        assert_eq!(format_quote(&text), format!("> ```rust\n> {}\n> \n> end\n> ```", "x".repeat(4000)));
    }
}
