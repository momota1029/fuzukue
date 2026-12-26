//! A statement in a generated container needs an explicit closing delimiter.
//! The TeX reader may return an indented body instead. Convert just those
//! arguments before expanding markers, while the reader's item boundaries
//! still delimit the body (which can span paragraphs and displayed math).
use super::{Change, Context, Document, Pass, Result, Value};

impl Document {
    pub(super) fn delimit_arguments(&self, reply: &mut Value) -> Result<()> {
        let source = reply["source"].as_str().context("Missing draft")?;
        let mut changes = Vec::new();
        for item in reply["map"]["items"].as_array().into_iter().flatten() {
            let kind = item["kind"].as_str().unwrap_or("");
            if !matches!(
                kind,
                "theorem"
                    | "lemma"
                    | "proof"
                    | "definition"
                    | "proposition"
                    | "corollary"
                    | "example"
                    | "exercise"
                    | "remark"
            ) {
                continue;
            }
            let (Some(begin), Some(end)) = (item["yu_start"].as_u64(), item["yu_end"].as_u64())
            else {
                continue;
            };
            let begin = begin as usize;
            let block = source
                .get(begin..end as usize)
                .context("Invalid statement range")?;
            let custom = kind == "theorem"
                && item["start"]
                    .as_u64()
                    .is_some_and(|at| self.statements.rewrites(at as usize));
            if !custom && !(kind == "lemma" && self.claims > 0) && !block.contains('\u{e000}') {
                continue;
            }
            let Some((head, text)) = block.split_once(":\n    ") else {
                continue;
            };
            let Some(arg) = head.strip_prefix('\\').and_then(|s| s.strip_prefix(kind)) else {
                continue;
            };
            if !arg.is_empty()
                && !arg.strip_prefix(':').is_some_and(|id| {
                    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
            {
                continue;
            }
            let start = begin + head.len();
            let body = start + ":\n    ".len();
            changes.push(Change {
                start,
                end: body,
                insert: "{\n".into(),
            });
            for (line, _) in text.match_indices("\n    ") {
                changes.push(Change {
                    start: body + line + 1,
                    end: body + line + 5,
                    insert: String::new(),
                });
            }
            let at = body + text.trim_end_matches('\n').len();
            // Replace a trailing newline. An adjacent formula can end at
            // 'at' and its mapped range must not include the closing brace.
            if at < end as usize {
                changes.push(Change {
                    start: at,
                    end: at + 1,
                    insert: "\n}\n".into(),
                });
            } else {
                changes.push(Change {
                    start: at,
                    end: at,
                    insert: "\n}".into(),
                });
            }
        }
        Self::rewrite(reply, changes, Pass::Delimit)
    }
}
