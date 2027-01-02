//! Room-local controls and bounded replay. Stored replies never become commands.
use crate::store::Conversation;
use fuzukue_v3::{
    routing::{Crew, Family, Improve, Routing, Trace},
    FastMode, Phase, Turn,
};
use std::collections::BTreeMap;

fn clip(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_owned();
    }
    let gap = "\n…（中略）…\n";
    if n < gap.len() + 8 {
        return s[..s.floor_char_boundary(n)].to_owned();
    }
    let cap = (n - gap.len()) / 2;
    format!(
        "{}{}{}",
        &s[..s.floor_char_boundary(cap)],
        gap,
        &s[s.ceil_char_boundary(s.len() - cap)..]
    )
}
fn ordinary(t: &Turn) -> bool {
    t.attachments.len() > 0 || (!FastMode::control(&t.message) && !control(&t.message))
}
pub fn control(m: &str) -> bool {
    let s = m.trim();
    s == "/ai"
        || s.starts_with("/ai ")
        || matches!(
            s,
            "今回はAstraで"
                | "今回はAstraでお願い"
                | "この作業中はAstra主導で"
                | "Solに実装させてAstraで確認して"
        )
}
fn last(doc: &Conversation) -> Option<&Turn> {
    doc.turns
        .iter()
        .rev()
        .find(|t| ordinary(t) && t.phase != Phase::Failed)
}
fn command_text(msg: &str) -> &str {
    match msg.trim() {
        "今回はAstraで" | "今回はAstraでお願い" => "once astra",
        "この作業中はAstra主導で" | "Solに実装させてAstraで確認して" => "lead",
        s => s.strip_prefix("/ai").unwrap_or(s).trim(),
    }
}
pub fn previous(doc: &Conversation) -> Option<Trace> {
    // Do not resurrect an improvement mode that was cancelled or
    // selected for just one turn. Only the human side can set an override.
    let mut turns = doc.turns.iter().rev().filter(|t| t.phase != Phase::Failed);
    for turn in turns.by_ref() {
        if ordinary(turn) {
            let mut trace = turn.trace.clone()?;
            for earlier in turns.take_while(|t| !ordinary(t)) {
                if command_text(&earlier.message).starts_with("once ") {
                    trace.improve = Improve::Off;
                    break;
                }
            }
            return Some(trace);
        }
        if matches!(
            command_text(&turn.message),
            "off" | "auto" | "default" | "once off" | "once auto"
        ) {
            return None;
        }
    }
    None
}
pub fn command(doc: &mut Conversation, base: &Routing, msg: &str) -> String {
    let cmd = command_text(msg);
    let mut r = doc.ai.clone().unwrap_or_else(|| base.clone());
    let once = cmd.starts_with("once ");
    let action = cmd.strip_prefix("once ").unwrap_or(cmd);
    let mut notice = String::new();
    // Only routing choices accept "once". Never clear persistent notes,
    // ratings or room settings for a one-turn request.
    match cmd {
        "stats" | "log" => return stats(doc, action == "log"),
        "bad" | "good" => {
            let Some(t) = doc
                .turns
                .iter_mut()
                .rev()
                .find(|t| ordinary(t) && t.trace.is_some() && t.phase != Phase::Failed)
            else {
                return "この対話に評価できる自動選択の記録がありません。".into();
            };
            let trace = t.trace.as_mut().unwrap();
            trace.rating = if action == "bad" { -1 } else { 1 };
            return format!(
                "{} · {} の評価を記録しました。/ai reset で自動調整への反映を解除できます。",
                trace.task, t.model
            );
        }
        "reset" => {
            doc.feedback_start = doc.turns.len();
            notice = "以前の評価による振り分けを解除しました。".into();
        }
        "default" => {
            doc.ai = None;
            doc.ai_once = None;
            r = base.clone();
        }
        "clear" => {
            doc.markers.clear();
            notice = "この対話の固定メモを解除しました。".into();
        }
        _ if cmd.starts_with("pin ")
            || cmd.starts_with("todo ")
            || cmd.starts_with("issue ")
            || cmd.starts_with("done ") =>
        {
            let (kind, body) = action.split_once(' ').unwrap();
            if body.trim().is_empty() || body.len() > 1024 {
                return "記録は1件1024バイトまでです。".into();
            }
            if kind == "done" {
                doc.markers.remove(body.trim());
            } else if doc.markers.len() < 24 {
                doc.markers.insert(body.trim().to_owned(), kind.to_owned());
            } else {
                return "上限は24件です。/ai done 本文 で項目を解除できます。".into();
            }
            notice = "この対話の固定メモを更新しました。".into();
        }
        "" | "status" => (),
        _ => {
            match action {
                "auto" => {
                    r.family = Family::Auto;
                    r.crew = Crew::Auto;
                    r.effort.clear();
                    r.improve = Improve::Off;
                }
                "fixed" => r.family = Family::Fixed,
                "lead" | "direct" | "solo" => {
                    r.family = Family::Auto;
                    r.crew = match action {
                        "lead" => Crew::Lead,
                        "direct" => Crew::Direct,
                        _ => Crew::Solo,
                    };
                }
                "astra" | "sol" | "luna" | "terra" => {
                    r.family = match action {
                        "astra" => Family::Astra,
                        "sol" => Family::Sol,
                        "terra" => Family::Terra,
                        _ => Family::Luna,
                    };
                    r.crew = Crew::Solo;
                }
                "observe" | "repair" | "active" | "focus" | "off" => {
                    r.improve = match action {
                        "observe" => Improve::Observe,
                        "repair" => Improve::Repair,
                        "active" => Improve::Active,
                        "focus" => Improve::Astra,
                        _ => Improve::Off,
                    };
                    if action != "off" {
                        r.family = Family::Auto;
                        r.crew = Crew::Auto;
                    }
                }
                _ => return "未対応の指定です。/ai で操作を確認できます。".into(),
            }
            if once {
                doc.ai_once = Some(r.clone());
            } else {
                doc.ai = Some(r.clone());
                doc.ai_once = None;
            }
        }
    }
    let mut lines = vec![
        notice,
        format!(
            "{}　{:?} · {:?} · 改善 {:?}　推論 {}",
            if once { "次の1回" } else { "この対話" },
            r.family,
            r.crew,
            r.improve,
            if r.effort.is_empty() {
                "自動"
            } else {
                &r.effort
            }
        ),
    ];
    if let Some(next) = &doc.ai_once {
        lines.push(format!(
            "次回のみ {:?} · {:?} · {:?}",
            next.family, next.crew, next.improve
        ));
    }
    lines.push("個別のモデル指定と条件ルールを優先します。体制を変えても書き込み権限は増えません。\n\n/ai auto | astra | sol | luna | terra | fixed\n/ai lead（Astra 統括）| direct（Astra 直接）| solo\n/ai observe（記録）| repair（支障を修正）| active（積極改善）| focus（Astra 集中）| off\n/ai once astra（次回のみ）· /ai default（サーバー設定）\n/ai pin 決定事項 · todo 未完了 · issue 不便な点 · done 解除する本文 · clear 全解除\n/ai stats 実績 · log 履歴 · good / bad 直前の評価 · reset 自動調整を解除".into());
    for (text, kind) in &doc.markers {
        lines.push(format!("• {kind} · {text}"))
    }
    lines.join("\n")
}
pub fn feedback(doc: &Conversation) -> Vec<(String, String)> {
    doc.turns
        .iter()
        .skip(doc.feedback_start)
        .rev()
        .filter(|t| ordinary(t))
        .take(20)
        .filter_map(|t| {
            t.trace
                .as_ref()
                .filter(|r| r.rating < 0)
                .map(|r| (r.task.clone(), t.model.clone()))
        })
        .collect()
}
fn stats(doc: &Conversation, log: bool) -> String {
    let mut rows = BTreeMap::new();
    let mut lines = vec!["この対話の記録（時間はミリ秒、未評価は正解に含めません）".to_owned()];
    for t in doc
        .turns
        .iter()
        .rev()
        .filter(|t| t.trace.is_some())
        .take(if log { 20 } else { 200 })
    {
        let r = t.trace.as_ref().unwrap();
        let tier = if !t.fast {
            "通常"
        } else if r.ultra && t.fast_mode == Some(FastMode::Auto) {
            "Ultrafast"
        } else {
            "Fast"
        };
        let k = format!("{} · {} · {} · {tier}", r.task, t.model, t.effort);
        if log {
            lines.push(format!(
                "• {k} · {} · {} · {} · {:?} · {} ms",
                r.reason,
                r.team,
                r.checks.join(" / "),
                t.phase,
                r.elapsed_ms.unwrap_or_default()
            ));
        } else {
            let a = rows.entry(k).or_insert([0u64; 8]);
            a[0] += 1;
            a[1] += r.elapsed_ms.unwrap_or_default();
            a[2] += t.input_tokens.saturating_add(t.output_tokens);
            a[3] += u64::from(t.phase == Phase::Failed);
            a[4] += u64::from(r.rating > 0);
            a[5] += u64::from(r.rating < 0);
            if let Some(ms) = r.first_ms {
                a[6] += ms;
                a[7] += 1;
            }
        }
    }
    for (k, a) in rows {
        let first = a[6]
            .checked_div(a[7])
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".into());
        lines.push(format!("• {k}　{}件 · 初報平均 {first} · 終了平均 {} · 計 {} tokens · 実行失敗 {} · 良 {} / 要修正 {}",a[0],a[1]/a[0],a[2],a[3],a[4],a[5]));
    }
    if lines.len() == 1 {
        lines.push("まだ自動選択の記録がありません。".into());
    }
    lines.join("\n\n")
}
pub fn history(doc: &Conversation, enabled: bool, revision: &str) -> Vec<(String, String)> {
    let mut history = Vec::new();
    let mut bytes = 96 * 1024;
    let mut earlier = Vec::new();
    let mut needs_anchor = enabled;
    for t in doc
        .turns
        .iter()
        .rev()
        .filter(|t| t.phase != Phase::Failed && (!enabled || ordinary(t)))
    {
        let anchor = needs_anchor && !fuzukue_v3_chat::continuation(&t.message);
        needs_anchor &= !anchor;
        if history.len() >= 16 || bytes < 512 {
            if anchor {
                history.push((
                    clip(&t.message, 2048),
                    "（継続元の依頼。過去の回答を省略）".into(),
                ));
            }
            if earlier.len() == 8 && !needs_anchor {
                break;
            }
            if !anchor
                && earlier.len() < 8
                && [
                    "決定",
                    "必ず",
                    "今後",
                    "禁止",
                    "変更しない",
                    "方針",
                    "使って",
                    "統一",
                    "優先",
                    "とする",
                    "希望",
                    "欲しい",
                    "do not",
                    "always",
                    "use ",
                ]
                .iter()
                .any(|k| t.message.contains(k))
            {
                earlier.push(clip(&t.message, 512));
            }
            continue;
        }
        let mut msg = t.message.clone();
        for s in &t.supplements {
            if !enabled || !s.attachments.is_empty() || !FastMode::control(&s.message) {
                msg.push_str("\n\n");
                msg.push_str(&s.input());
            }
        }
        let msg = clip(&msg, bytes.min(20 * 1024));
        bytes -= msg.len();
        let answer = clip(&t.reply, bytes.min(28 * 1024));
        bytes -= answer.len();
        history.push((msg, answer));
    }
    if !earlier.is_empty()
        || !doc.markers.is_empty()
        || last(doc).is_some_and(|t| !t.manuscript.is_empty() && revision != t.manuscript)
    {
        earlier.reverse();
        let changed =
            last(doc).is_some_and(|t| !t.manuscript.is_empty() && revision != t.manuscript);
        let state = serde_json::json!({"user_markers":doc.markers,"prior_user_excerpts_oldest_first":earlier,"source_changed_recheck":changed});
        history.push(("作業記録（参考用。旧発言は決定とは限らず、AIの提案や過去の検査は未確認。現在の依頼と版を優先）".into(),state.to_string()));
    }
    history.reverse();
    history
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_history_keeps_user_choices_and_clips_both_ends() {
        let mut doc = Conversation::default();
        doc.turns.push(Turn {
            message: "今後は記号 X を使って".into(),
            reply: "AIの提案だけ".into(),
            ..Default::default()
        });
        for _ in 0..18 {
            doc.turns.push(Turn {
                message: "次へ".into(),
                ..Default::default()
            });
        }
        doc.turns.push(Turn {
            message: "この仮定、外せる？".into(),
            reply: format!("冒頭{}末尾", "あ".repeat(90000)),
            ..Default::default()
        });
        let h = history(&doc, true, "");
        assert!(h[0].1.contains("記号 X") && !h[0].1.contains("AIの提案だけ"));
        let last = h.last().unwrap();
        assert!(
            last.0.contains("この仮定") && last.1.starts_with("冒頭") && last.1.ends_with("末尾")
        );
        assert!(h.iter().map(|(a, b)| a.len() + b.len()).sum::<usize>() <= 100 * 1024);
    }
    #[test]
    fn one_turn_controls_cannot_erase_room_state_or_revive_repairs() {
        let mut doc = Conversation::default();
        let prefs = Routing::default();
        command(&mut doc, &prefs, "/ai pin 重要");
        command(&mut doc, &prefs, "/ai repair");
        for msg in ["/ai once clear", "/ai once default", "/ai once done 重要"] {
            assert!(command(&mut doc, &prefs, msg).contains("未対応"));
            assert!(doc.markers.contains_key("重要"));
            assert_eq!(doc.ai.as_ref().unwrap().improve, Improve::Repair);
        }
        doc.turns.push(Turn {
            message: "調査".into(),
            trace: Some(Trace {
                improve: Improve::Repair,
                ..Default::default()
            }),
            phase: Phase::Done,
            ..Default::default()
        });
        assert_eq!(previous(&doc).unwrap().improve, Improve::Repair);
        for msg in ["/ai  off", "/ai once auto", "/ai   default"] {
            command(&mut doc, &prefs, msg);
            doc.turns.push(Turn {
                message: msg.into(),
                phase: Phase::Done,
                ..Default::default()
            });
            assert!(previous(&doc).is_none());
            doc.turns.pop();
        }
    }
    #[test]
    fn commands_are_local_and_cannot_be_quoted_or_persisted_by_an_answer() {
        assert!(!control("例 /ai active"));
        let mut doc = Conversation::default();
        let p = Routing::default();
        command(&mut doc, &p, "/ai pin 完備性を仮定");
        command(&mut doc, &p, "/ai once astra");
        assert!(doc.ai.is_none());
        assert_eq!(doc.ai_once.unwrap().family, Family::Astra);
        assert!(doc.markers.contains_key("完備性を仮定"));
    }
}
