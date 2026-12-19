//! Offline behavior for the desktop walkthrough.
use super::{Edit, Input, Plan, Report, Synthesis};

pub(super) fn plan(input: &Input) -> Plan {
    if input.documents.is_empty() {
        return Plan {
            reply: "こんにちは。今はオフラインのデモです。「アプリ」に切り替えると、画面の文言の変更を試せます。".into(),
            tasks: vec![],
        };
    }
    Plan {
        reply: String::new(),
        tasks: vec!["アプリの分量を確認".into(), "置換する箇所を確認".into()],
    }
}

fn replacement(text: &str) -> Option<(&str, &str)> {
    let (old, rest) = text.trim().strip_prefix('「')?.split_once("」を「")?;
    let (new, verb) = rest.split_once("」に")?;
    (!old.is_empty()
        && !old.contains('」')
        && !new.contains('」')
        && matches!(
            verb.trim_end_matches(['。', '.']),
            "置換" | "置換して" | "置き換えて"
        ))
    .then_some((old, new))
}

pub(super) fn worker(input: &Input, index: usize) -> Report {
    let report = if index == 0 {
        let chars: usize = input.documents.values().map(|s| s.chars().count()).sum();
        format!("アプリは {} 件、合計 {chars} 文字。", input.documents.len())
    } else if let Some((old, _)) = replacement(&input.message) {
        let count: usize = input
            .documents
            .values()
            .map(|s| s.matches(old).count())
            .sum();
        format!("置換対象は {count} 箇所。")
    } else {
        "デモの置換は「旧」を「新」に置換 と書いて試せるよ。".into()
    };
    Report { report }
}

pub(super) fn synthesize(input: &Input, reports: &[String]) -> Synthesis {
    let mut reply = reports.join("\n");
    let mut edits = Vec::new();
    if let Some((old, new)) = replacement(&input.message) {
        let mut remaining = super::MAX_INPUT;
        for (path, text) in &input.documents {
            let n = text.matches(old).count();
            if old == new || n == 0 {
                continue;
            }
            let size = (text.len() - n * old.len()).saturating_add(n.saturating_mul(new.len()));
            if size > remaining {
                reply.push_str("\n置換後のアプリが大きすぎるため、変更案を作れなかったよ。");
                edits.clear();
                break;
            }
            remaining -= size;
            edits.push(Edit {
                path: path.clone(),
                text: text.replace(old, new),
            });
        }
    }
    if !edits.is_empty() {
        reply.push_str("\n置換した変更案を用意したよ。");
    }
    Synthesis { reply, edits }
}
