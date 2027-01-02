//! Read-only helpers produce evidence. Only the original coordinator may act.
//! Corrections to an in-memory manuscript run without native or MCP tools.
use super::{codex, Config, Event, Input, Report, Synthesis};
use anyhow::{ensure, Result};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use tokio::sync::mpsc::Sender;

pub(crate) async fn investigate(
    config: &mut Config,
    input: &Input,
    tx: &Sender<Event>,
) -> Result<()> {
    if !config.plan.team || config.plan.solo {
        return Ok(());
    }
    let (Some(worker), Some(path)) = (&config.plan.worker, config.executable.as_deref()) else {
        return Ok(());
    };
    let mut child = config.clone().with_model(worker.clone()).short_call(false);
    child.steering = None;
    child.plan.ultra = false;
    let task = if input.documents.contains_key("manuscript.yu") {
        "Read the requested passage with the author's skill and notes. Draft the requested changes or report issues with exact anchors. Preserve quantifiers, assumptions and labels. Do not modify files."
    } else {
        "Inspect only the requested sources available through read-only tools. Prepare a concrete implementation or reproduction and regression checks with paths. Report missing access. Do not edit, run commands or publish."
    };
    let _ = tx.send(Event::Plan(vec![task.into()])).await;
    let result = codex::invoke::<Report>(
        &child,
        path,
        input,
        codex::Stage::Worker { index: 0, task },
        Some(tx),
    )
    .await;
    let report = match result {
        Ok(r) if !r.report.trim().is_empty() && r.report.len() <= 8192 => r.report,
        _ => "補助調査を完了できませんでした。統括担当が対象を直接確認します。".into(),
    };
    let _ = tx.send(Event::Finished(0, report.clone())).await;
    let _ = tx.send(Event::Synthesizing).await;
    config.memory = format!(
        "{}\n{}",
        config.memory,
        json!({"unverified_worker_report":report})
    )
    .into();
    Ok(())
}

#[derive(Default)]
struct Facts {
    labels: BTreeMap<String, usize>,
    refs: BTreeSet<String>,
    delimiters: usize,
}
fn facts(s: &str) -> Facts {
    let mut f = Facts::default();
    let mut fence = false;
    for line in s.lines().map(str::trim) {
        if line.starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence || line.starts_with("//") {
            continue;
        }
        if let Some(key) = line
            .strip_prefix('#')
            .map(|s| s.trim_start_matches('#'))
            .and_then(|s| s.strip_prefix(':'))
            .and_then(|s| s.split_whitespace().next())
        {
            *f.labels.entry(key.into()).or_default() += 1;
        }
        for rest in line.split("\\label(\"").skip(1) {
            if let Some((key, _)) = rest.split_once("\")") {
                *f.labels.entry(key.into()).or_default() += 1;
            }
        }
        for rest in line.split("\\ref:").skip(1) {
            if let Some((key, _)) = rest.split_once(';') {
                if !key.contains(char::is_whitespace) {
                    f.refs.insert(key.into());
                }
            }
        }
        f.delimiters += line.replace("\\$", "").matches('$').count();
    }
    f
}
fn risks(before: &str, after: &str) -> Vec<String> {
    let a = facts(before);
    let b = facts(after);
    let mut flags = Vec::new();
    if a.delimiters % 2 == 0 && b.delimiters % 2 == 1 {
        flags.push("数式区切りの不一致".to_string());
    }
    if before.lines().any(|l| l.trim() == "...") && !after.lines().any(|l| l.trim() == "...") {
        flags.push("本文区切りの消失".into());
    }
    if b.labels
        .iter()
        .any(|(k, n)| *n > 1 && *n > a.labels.get(k).copied().unwrap_or_default())
    {
        flags.push("ラベル重複".into());
    }
    if b.refs
        .iter()
        .any(|k| !b.labels.contains_key(k) && (a.labels.contains_key(k) || !a.refs.contains(k)))
    {
        flags.push("参照先を本文中で確認できない".into());
    }
    flags
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdict {
    approved: bool,
    findings: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Correction {
    text: String,
}
pub(crate) async fn audit(
    config: &Config,
    input: &Input,
    path: &Path,
    mut draft: Synthesis,
    tx: &Sender<Event>,
) -> Result<Synthesis> {
    let Some(before) = input.documents.get("manuscript.yu") else {
        return Ok(draft);
    };
    let Some(edit) = draft
        .edits
        .iter_mut()
        .find(|e| e.path == "manuscript.yu" && e.text != *before)
    else {
        return Ok(draft);
    };
    if config.plan.monitor.is_none() {
        return Ok(draft);
    }
    let mut flags = risks(before, &edit.text);
    let note = if flags.is_empty() {
        "数式区切り・ラベルの差分点検".into()
    } else {
        flags.join("、")
    };
    let _ = tx.send(Event::Check(note)).await;
    let independent =
        !config.plan.solo && (config.plan.team || (!flags.is_empty() && config.plan.adaptive));
    if !independent || before.len() + edit.text.len() > 160 * 1024 {
        if !flags.is_empty() {
            draft
                .reply
                .push_str(&format!("\n\n要確認（機械点検）　{}", flags.join("、")));
        }
        if independent {
            draft
                .reply
                .push_str("\n\n原稿が長いため独立した全文照合は未実施です。");
        }
        return Ok(draft);
    }
    let model = config.plan.monitor.clone().unwrap();
    let mut reviewer = config
        .clone()
        .isolated()
        .with_model(model.clone())
        .short_call(false);
    reviewer.plan.ultra = false;
    for attempt in 0..=1 {
        let mut packet = json!({"request":input.message,"original":before,"candidate":edit.text,"heuristic_flags":flags});
        let inspect = |data: serde_json::Value| Input {
            message: data.to_string(),
            history: vec![],
            references: None,
            documents: Default::default(),
        };
        let verdict: Verdict = codex::invoke(
            &reviewer,
            path,
            &inspect(packet.clone()),
            codex::Stage::Inspect,
            Some(tx),
        )
        .await?;
        ensure!(verdict.findings.len() <= 4096, "検査結果が上限を超えました");
        if verdict.approved {
            let _ = tx
                .send(Event::Check(format!(
                    "{} 独立照合 {}回",
                    model.id,
                    attempt + 1
                )))
                .await;
            if !flags.is_empty() {
                draft
                    .reply
                    .push_str(&format!("\n\n機械点検で要確認　{}", flags.join("、")));
            }
            return Ok(draft);
        }
        ensure!(
            attempt == 0 && config.plan.adaptive && !verdict.findings.trim().is_empty(),
            "原稿の照合で問題が残り、反映を保留しました。{}",
            verdict.findings
        );
        packet["findings"] = json!(verdict.findings);
        let fixed: Correction = codex::invoke(
            &reviewer,
            path,
            &inspect(packet),
            codex::Stage::Revise,
            Some(tx),
        )
        .await?;
        ensure!(
            !fixed.text.trim().is_empty() && fixed.text.len() <= fuzukue_v3::MANUSCRIPT_BYTES,
            "修正案が不正です"
        );
        edit.text = fixed.text;
        flags = risks(before, &edit.text);
        draft
            .reply
            .push_str("\n\n独立照合の指摘を受け、原稿案を修正しました。");
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_risks_only() {
        let original = "...\n#:a 見出し\n\\ref:a; $n$\n";
        assert!(risks(original, original).is_empty());
        assert_eq!(risks(original, "#:b B\n#:b B\n\\ref:a; $n").len(), 4);
        assert!(risks(original, &format!("{original}\n```\n#:a title\n```\n")).is_empty());
    }
}
