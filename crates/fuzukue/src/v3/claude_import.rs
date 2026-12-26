//! Read a local Claude Code transcript without starting or resuming a session.
use anyhow::{ensure, Result};
use fuzukue_v3::office::Exchange;
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
    sync::LazyLock,
};

const PREVIEW: u64 = 512 * 1024;
const MAX_LOG: u64 = 128 * 1024 * 1024;
const MAX_LINE: u64 = 1024 * 1024;

enum Event {
    Question(String),
    Answer(String),
    Unconfirmed(String),
    Tool,
    Reset,
}

fn generated(text: &str) -> bool {
    [
        "[Request interrupted",
        "This session is being continued from a previous conversation",
        "<system-reminder>",
        "<local-command-",
        "<command-",
        "<bash-",
        "<task-notification>",
        "<teammate-message",
        "<ide_",
        "<user-prompt-submit-hook>",
        "[secretaire ",
        "(secretaire)",
        "（secretaire）",
        "App-attached ",
        "This is a personal diary conversation.",
        "<silent/>",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
        || LEGACY.iter().any(|format| {
            format
                .history
                .iter()
                .chain(&format.automatic)
                .any(|s| text.starts_with(s))
        })
}

// Frozen wire markers from the old secretaire client (75e4e939ad). A user
// can open either log language regardless of the current UI language.
#[derive(Deserialize)]
struct LegacyFormat {
    header: String,
    input: String,
    attachments: String,
    history: Vec<String>,
    new_message: String,
    automatic: Vec<String>,
}

static LEGACY: LazyLock<Vec<LegacyFormat>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("claude_legacy.json")).expect("legacy chat markers")
});

fn after_once<'a>(text: &'a str, separator: &str) -> Option<&'a str> {
    let (_, body) = text.split_once(separator)?;
    (!body.contains(separator)).then_some(body)
}

// First block is the usage note and transient approval proof. Only the
// wrapped input is relevant. Preferences and memory follow in other blocks.
fn legacy_question(parts: &[Value]) -> Option<&str> {
    let input = parts
        .iter()
        .take(2)
        .filter(|part| part["type"] == "text")
        .filter_map(|part| part["text"].as_str())
        .find(|text| text.starts_with("(secretaire) "))?;
    let format = LEGACY.iter().find(|f| input.starts_with(&f.header))?;
    let mut text = after_once(input, &format.input)?;
    if format.history.iter().any(|s| text.starts_with(s)) {
        text = after_once(text, &format.new_message)?;
    }
    // reply_components::guide followed the file attachment description.
    if let Some((prompt, _)) = text.split_once("\n\n(secretaire) For this chat reply only, ") {
        text = prompt;
    }
    if let Some((prompt, _)) = text.split_once(&format.attachments) {
        text = prompt;
    }
    Some(text.trim())
}

fn event(row: &Value) -> Event {
    let message = &row["message"];
    let user = row["type"] == "user";
    if message["role"] != row["type"]
        || [
            "isMeta",
            "isCompactSummary",
            "isApiErrorMessage",
            "isSynthetic",
            "isVirtual",
            "isAuto",
            "isAutomatic",
            "isVisibleInTranscriptOnly",
        ]
        .iter()
        .any(|key| row[*key] == true)
        || message["model"] == "<synthetic>"
    {
        return Event::Reset;
    }
    let content = &message["content"];
    let mut text_only = true;
    let text = if let Some(text) = content.as_str() {
        text.trim().to_owned()
    } else if let Some(parts) = content.as_array() {
        // A tool result may have text blocks alongside it. They are not a
        // new user question. Never descend into a tool or image payload.
        if parts.iter().any(|p| {
            matches!(
                p["type"].as_str(),
                Some("tool_result" | "tool_use" | "server_tool_use")
            )
        }) {
            return Event::Tool;
        }
        text_only = parts.iter().all(|p| p["type"] == "text");
        if user
            && parts
                .first()
                .and_then(|p| p["text"].as_str())
                .is_some_and(|text| {
                    text.starts_with("[secretaire ") || text.starts_with("(secretaire) ")
                })
        {
            let Some(question) = legacy_question(parts) else {
                return Event::Reset;
            };
            question.to_owned()
        } else {
            parts
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        }
    } else {
        return Event::Reset;
    };
    if user {
        if !row["toolUseResult"].is_null() || !row["sourceToolAssistantUUID"].is_null() {
            return Event::Tool;
        }
        if text.is_empty()
            || text.contains('\0')
            || text.lines().any(|line| generated(line.trim_start()))
        {
            return Event::Reset;
        }
        return Event::Question(text);
    }
    match message["stop_reason"].as_str() {
        Some("tool_use") => Event::Tool,
        None if text.is_empty() && !text_only => Event::Tool,
        _ if text.is_empty() || text.contains('\0') || generated(&text) => Event::Reset,
        Some("end_turn") => Event::Answer(text),
        None if message["stop_reason"].is_null() && text_only => Event::Unconfirmed(text),
        _ => Event::Reset,
    }
}

fn scan(
    path: &Path,
    session_id: &str,
    limit: u64,
    mut emit: impl FnMut(Event) -> Result<bool>,
) -> Result<()> {
    ensure!(
        !session_id.is_empty()
            && path.extension().is_some_and(|ext| ext == "jsonl")
            && path.file_stem().and_then(|stem| stem.to_str()) == Some(session_id)
            && path.symlink_metadata()?.is_file(),
        "Claude session moved"
    );
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    ensure!(
        limit == PREVIEW || len <= MAX_LOG,
        "Claude session exceeds 128 MiB"
    );
    let mut reader = BufReader::new(file.take(len.min(limit)));
    let mut line = Vec::new();
    let mut previous = None;
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.last() != Some(&b'\n') {
            if line.len() as u64 == MAX_LINE {
                reader.skip_until(b'\n')?;
            }
            // An oversized or partial row might contain another question.
            previous = None;
            emit(Event::Reset)?;
            continue;
        }
        let row = serde_json::from_slice::<Value>(&line).unwrap_or(Value::Null);
        if !row["type"].is_string()
            || (!row["sessionId"].is_null() && row["sessionId"] != session_id)
        {
            previous = None;
            emit(Event::Reset)?;
            continue;
        }
        if !matches!(row["type"].as_str(), Some("user" | "assistant")) {
            continue;
        }
        if row["sessionId"] != session_id || row["isSidechain"] == true || !row["agentId"].is_null()
        {
            previous = None;
            emit(Event::Reset)?;
            continue;
        }
        // A rewind can put an answer to a different branch on the next line.
        if previous.is_some()
            && row.get("parentUuid").is_some()
            && row["parentUuid"].as_str() != previous.as_deref()
        {
            emit(Event::Reset)?;
        }
        previous = row["uuid"].as_str().map(str::to_owned);
        if !emit(event(&row))? {
            break;
        }
    }
    Ok(())
}

pub(super) fn title(path: &Path, session_id: &str) -> Result<Option<String>> {
    let mut title = None;
    scan(path, session_id, PREVIEW, |event| {
        if let Event::Question(text) = event {
            let line: String = text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(64)
                .collect();
            title = Some(line).filter(|s| !s.is_empty());
            return Ok(false);
        }
        Ok(true)
    })?;
    Ok(title)
}

pub(super) fn load(path: &Path, session_id: &str) -> Result<Vec<Exchange>> {
    let mut turns = Vec::new();
    let mut size = 1; // opening bracket, then one separator or closing bracket per turn
    let mut pending: Option<Exchange> = None;
    let mut direct = false; // no tool, thinking or other message since the question
    scan(path, session_id, MAX_LOG, |event| {
        let finished = match event {
            // Older records may omit stop_reason. Only a subsequent ordinary
            // question can confirm a text-only reply. Never infer it at EOF.
            Event::Question(message) => {
                direct = true;
                pending
                    .replace(Exchange {
                        message,
                        reply: String::new(),
                    })
                    .filter(|turn| !turn.reply.is_empty())
            }
            Event::Answer(reply) => pending.take().map(|turn| Exchange { reply, ..turn }),
            Event::Unconfirmed(reply) if direct => {
                if let Some(turn) = pending.as_mut() {
                    turn.reply = reply;
                }
                direct = false;
                None
            }
            Event::Tool | Event::Unconfirmed(_) => {
                direct = false;
                if let Some(turn) = pending.as_mut() {
                    turn.reply.clear();
                }
                None
            }
            Event::Reset => {
                pending = None;
                None
            }
        };
        if let Some(turn) = finished {
            size += serde_json::to_vec(&turn)?.len() + 1;
            ensure!(
                turns.len() < 2048 && size <= 2 * 1024 * 1024,
                "Claude transcript exceeds 2048 turns or 2 MiB"
            );
            turns.push(turn);
        }
        Ok(true)
    })?;
    ensure!(!turns.is_empty(), "No complete Claude exchanges");
    Ok(turns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const ASK: &str = "{\"type\":\"user\",\"sessionId\":\"s\",\"message\":{\"role\":\"user\",\"content\":\"Question\"}}\n";
    const END: &str = "{\"type\":\"assistant\",\"sessionId\":\"s\",\"message\":{\"role\":\"assistant\",\"content\":\"Answer\",\"stop_reason\":\"end_turn\"}}\n";

    #[test]
    fn only_visible_text_from_the_main_session() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("s.jsonl");
        fs::write(
            &path,
            r#"{"type":"user","sessionId":"other","message":{"role":"user","content":"other session"}}
{"type":"user","sessionId":"s","isSidechain":true,"message":{"role":"user","content":"worker"}}
{"type":"user","sessionId":"s","isMeta":true,"message":{"role":"user","content":"injected"}}
{"type":"user","sessionId":"s","message":{"role":"user","content":"<task-notification>automatic"}}
{"type":"user","sessionId":"s","message":{"role":"user","content":[{"type":"image","source":"image"},{"type":"text","text":"質問\t文\n続きを確認"}]}}
{"type":"assistant","sessionId":"s","message":{"role":"assistant","content":[{"type":"text","text":"checking"},{"type":"tool_use","input":"private"}],"stop_reason":"tool_use"}}
{"type":"user","sessionId":"s","message":{"role":"user","content":[{"type":"tool_result","content":"private"},{"type":"text","text":"tool context"}]}}
{"type":"assistant","sessionId":"s","message":{"role":"assistant","content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"回答"}],"stop_reason":"end_turn"}}
{"type":"user","sessionId":"s","message":{"role":"user","content":"unfinished"}}
{"type":"assistant","sessionId":"s","message":{"role":"assistant","content":"partial"#,
        )?;
        assert_eq!(title(&path, "s")?.as_deref(), Some("質問文"));
        assert_eq!(
            load(&path, "s")?,
            [Exchange {
                message: "質問\t文\n続きを確認".into(),
                reply: "回答".into()
            }]
        );
        assert!(load(&path, "other").is_err());
        Ok(())
    }

    #[test]
    fn legacy_gui_prompts_drop_context_attachments_guides_and_worker_activity() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("s.jsonl");
        let question = |body: &str| {
            let input =
                format!("(secretaire) このターンの添付先\ninternal\n\nターンの入力:\n{body}");
            let row = serde_json::json!({
                "type": "user", "sessionId": "s", "message": {"role": "user", "content": [
                    {"type":"text","text":"[secretaire の使用量メモ] hidden"},
                    {"type":"text","text":input},
                    {"type":"text","text":"App-attached private memory reference data. private"}
                ]}
            });
            format!("{row}\n")
        };
        for body in [
            "作業役の仕事が終わった（ジョブ 1）。\ninternal",
            "The digest below contains English updates from worker jobs.\ninternal",
            "同じスレッドのこれまでの会話（履歴の抜粋）。private",
            "ambiguous\n\nターンの入力:\nprivate",
        ] {
            fs::write(&path, question(body) + END)?;
            assert!(load(&path, "s").is_err());
            assert_eq!(title(&path, "s")?, None);
        }
        let prompt = question("同じスレッドのこれまでの会話（履歴の抜粋）。private\n\n新しい発言:\n本文\n\n(secretaire) 添付: [\"hidden\"]\n\n(secretaire) For this chat reply only, use ordinary Markdown by default.");
        fs::write(
            &path,
            prompt + END + ASK + &END.replace("Answer", "<silent/>"),
        )?;
        assert_eq!(title(&path, "s")?.as_deref(), Some("本文"));
        assert_eq!(
            load(&path, "s")?,
            [Exchange {
                message: "本文".into(),
                reply: "Answer".into()
            }]
        );
        Ok(())
    }

    #[test]
    fn never_cross_an_interruption_branch_or_damaged_record() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("s.jsonl");
        for boundary in [
            "{",
            r#"{"type":"user","message":{"role":"user","content":"missing session"}}"#,
            r#"{"type":"user","sessionId":"s","message":{"role":"assistant","content":"incorrect role"}}"#,
            r#"{"type":"user","sessionId":"s","message":{"role":"user","content":"[Request interrupted by user]"}}"#,
            r#"{"type":"assistant","sessionId":"other","message":{"role":"assistant","content":"crossed","stop_reason":"end_turn"}}"#,
            r#"{"type":"assistant","sessionId":"s","message":{"role":"assistant","content":"cut off","stop_reason":"max_tokens"}}"#,
        ] {
            fs::write(&path, format!("{ASK}{boundary}\n{END}"))?;
            assert!(load(&path, "s").is_err(), "{boundary}");
        }
        let parent = ASK.replace("{\"type\"", "{\"uuid\":\"first\",\"type\"");
        let reply = END.replace("{\"type\"", "{\"parentUuid\":\"unrelated\",\"type\"");
        fs::write(&path, parent + &reply)?;
        assert!(load(&path, "s").is_err());
        Ok(())
    }

    #[test]
    fn only_a_subsequent_question_confirms_a_legacy_reply() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("s.jsonl");
        let old = END.replace(",\"stop_reason\":\"end_turn\"", "");
        fs::write(&path, format!("{ASK}{old}{ASK}{old}{old}{ASK}{old}"))?;
        assert_eq!(
            load(&path, "s")?,
            [Exchange {
                message: "Question".into(),
                reply: "Answer".into()
            }]
        );
        let tool = END.replace("end_turn", "tool_use");
        fs::write(&path, format!("{ASK}{old}{tool}{ASK}{tool}{old}{ASK}"))?;
        assert!(load(&path, "s").is_err());
        Ok(())
    }

    #[test]
    fn bounded_scan_title_and_import() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("s.jsonl");
        fs::write(&path, format!("{ASK}{END}").repeat(2049))?;
        assert!(load(&path, "s").is_err());
        fs::write(
            &path,
            format!("{ASK}{}\n{END}", " ".repeat(MAX_LINE as usize)),
        )?;
        assert!(load(&path, "s").is_err());
        fs::write(&path, ASK.replace("Question", &"あ".repeat(65)))?;
        assert_eq!(title(&path, "s")?, Some("あ".repeat(64)));
        fs::write(&path, " ".repeat(PREVIEW as usize) + "\n" + ASK)?;
        assert_eq!(title(&path, "s")?, None);
        Ok(())
    }
}
