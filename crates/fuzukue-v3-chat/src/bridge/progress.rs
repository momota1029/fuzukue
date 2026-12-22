//! The workspace MCP server is a separate process. Its private turn directory
//! carries a short journal of milestones, alongside the independent suggestion
//! queue. Only the coordinator has a queue. Tool arguments, paths, source
//! text, diagnostics and model responses do not enter the journal.
use crate::Event;
use anyhow::Result;
use fuzukue_v3::ChatUpdate;
use serde_json::Value;
use std::{
    fs,
    future::Future,
    io::{Read, Write},
    path::Path,
    time::Duration,
};
use tokio::sync::mpsc;

const JOURNAL: &str = "migration-progress.jsonl";
const LIMIT: u64 = 8192;

pub(super) fn record(
    params: &Value,
    queue: Option<&Path>,
    call: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let Some(queue) = queue else { return call() };
    let log = queue.with_file_name(JOURNAL);
    let publish = |update: ChatUpdate| {
        // Progress is best effort. It cannot authorize an action or change a
        // proposal's result, even if the process is cancelled mid-write.
        if let Ok(mut bytes) = serde_json::to_vec(&update) {
            bytes.push(b'\n');
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&log) {
                if f.metadata()
                    .is_ok_and(|m| m.len() + bytes.len() as u64 <= LIMIT)
                {
                    let _ = f.write_all(&bytes);
                }
            }
        }
    };
    let tool = params["name"].as_str().unwrap_or_default();
    let tex = matches!(tool, "project_tex_document" | "project_tex_draft");
    let cards = tool == "project_card_document";
    if cards {
        publish(ChatUpdate::CardsConverting);
    } else if tex {
        publish(ChatUpdate::TexConverting);
    }
    let output = call();
    let count = |n: &Value| n.as_u64().unwrap_or(0).min(u64::from(u32::MAX)) as u32;
    let unresolved = |draft: &Value| {
        let n = count(&draft["unresolved_references"]);
        (n > 0).then_some(n)
    };
    if cards {
        if let Ok(v) = &output {
            let d = &v["draft"];
            publish(ChatUpdate::CardsReady {
                cards: count(&d["cards"]["total"]),
                printed: count(&d["cards"]["printed"]),
                formulas: count(&d["math"]["formulas"]),
                literal: count(&d["math"]["literal"]),
                pending: count(&d["pending_blocks"]),
                unresolved: unresolved(d),
            });
        } else {
            publish(ChatUpdate::CardsFailed);
        }
    } else if tex {
        if let Ok(v) = &output {
            let d = &v["draft"];
            publish(ChatUpdate::TexReady {
                files: count(&d["inputs"]).max(1),
                formulas: count(&d["math"]["formulas"]),
                literal: count(&d["math"]["literal"]),
                pending: count(&d["pending_blocks"]),
                unresolved: unresolved(d),
                reference: d["reference_pdf"]["status"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                reference_pages: d["reference_pdf"]["pages"]
                    .as_u64()
                    .and_then(|n| n.try_into().ok()),
            });
        } else {
            publish(ChatUpdate::TexFailed);
        }
    } else if output.is_ok() {
        let args = &params["arguments"];
        if tool == "project_tex_sections"
            || (tool == "project_read"
                && args["offset"].as_u64().unwrap_or(0) == 0
                && args["path"]
                    .as_str()
                    .is_some_and(|s| s.to_ascii_lowercase().ends_with(".tex")))
        {
            publish(ChatUpdate::TexRead);
        } else if tool == "project_edit" {
            publish(ChatUpdate::EditReady {
                changes: output
                    .as_ref()
                    .ok()
                    .and_then(|r| r["changes"].as_u64())
                    .map(|n| n as u32)
                    .unwrap_or_else(|| args["replacements"].as_array().map_or(0, Vec::len) as u32),
            });
        }
    }
    output
}

pub(crate) async fn observe<T>(
    queue: &Path,
    tx: &mpsc::Sender<Event>,
    answer: impl Future<Output = Result<T>>,
) -> Result<T> {
    let log = queue.with_file_name(JOURNAL);
    let mut offset = 0;
    tokio::pin!(answer);
    loop {
        let finished = tokio::select! {
            result=&mut answer => Some(result),
            _=tokio::time::sleep(Duration::from_millis(150))=>None,
        };
        // Drain once after exit as well, including very fast conversions.
        if let Ok(file) = fs::File::open(&log) {
            let mut data = Vec::new();
            if file.take(LIMIT).read_to_end(&mut data).is_ok() {
                while let Some(rest) = data.get(offset..) {
                    let Some(n) = rest.iter().position(|&b| b == b'\n') else {
                        break;
                    };
                    offset += n + 1;
                    if let Ok(step) = serde_json::from_slice::<ChatUpdate>(&rest[..n]) {
                        if !matches!(step, ChatUpdate::Message { .. } | ChatUpdate::Unknown) {
                            let _ = tx.send(Event::Progress(step)).await;
                        }
                    }
                }
            }
        }
        if let Some(result) = finished {
            return result;
        }
    }
}
