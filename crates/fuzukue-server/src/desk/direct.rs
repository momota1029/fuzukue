//! An explicit request to answer from the supplied text alone can start a
//! one-shot front session. Never replace a resident conversation, document,
//! job handoff or pending TODO context with this path.
use super::*;
use serde_json::json;

fn requested(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || text.len() > 32 * 1024 {
        return false;
    }
    // Restrict detection to a user instruction at a sentence boundary.
    // A quoted instruction inside a source document must not select a mode.
    let first = text.lines().next().unwrap_or_default();
    let plain = match first.split_once('。') {
        Some((
            "この会話内だけで回答"
            | "この文章だけで回答"
            | "この情報だけで答えて"
            | "以下の内容だけで答えて",
            rest,
        )) => rest.trim_start(),
        _ => first,
    };
    if [
        "ツールを使わずに",
        "ツールを使わず、",
        "ツールやファイルは使わず",
        "ツールなしで",
        "ツール不要。",
        "ツール不要、",
        "外部ツール不要。",
    ]
    .iter()
    .any(|prefix| plain.starts_with(prefix))
    {
        return true;
    }
    let lower = first.to_ascii_lowercase();
    [
        "no tools.",
        "no tools:",
        "without using tools,",
        "do not use tools.",
        "do not use tools,",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn attachment_only(text: &str) -> bool {
    let first = text.trim_start();
    [
        "添付の内容だけで",
        "添付ファイルだけを使って",
        "添付だけを読んで",
        "添付だけで",
        "Use only the attachment",
        "Use only the attached file",
        "Based only on the attached",
    ]
    .iter()
    .any(|prefix| first.starts_with(prefix))
}

// Only opt in when the user expressly selected the attachment as the whole
// source. Never expand an arbitrary file, user path, markup or binary here.
const MAX_TEXT: u64 = 4096;

pub(super) async fn task_input(home: &Path, turn: &Turn) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let mut request = json!({"request_source":"user", "original_request":turn.text});
    if let [file] = turn.attachments.as_slice() {
        if file.thread_id != turn.thread_id
            || !attachment_only(&turn.text)
            || !matches!(
                file.media_type.as_str(),
                "text/plain" | "text/markdown" | "text/csv" | "application/json"
            )
            || !(1..=MAX_TEXT).contains(&file.size)
        {
            return None;
        }
        let path = crate::attachments::path(home, file);
        if !tokio::fs::symlink_metadata(path.parent()?)
            .await
            .ok()?
            .is_dir()
        {
            return None;
        }
        let meta = tokio::fs::symlink_metadata(&path).await.ok()?;
        if !meta.is_file() || meta.len() != file.size {
            return None;
        }
        let mut body = String::new();
        tokio::fs::File::open(path)
            .await
            .ok()?
            .take(MAX_TEXT + 1)
            .read_to_string(&mut body)
            .await
            .ok()?;
        if body.len() as u64 != file.size || body.contains('\0') {
            return None;
        }
        request["attachment_data"] = json!({"name":file.name,"text":body});
    } else if !turn.attachments.is_empty() {
        return None;
    }
    Some(request.to_string())
}

pub(super) fn eligible(turn: &Turn, input: &Value) -> bool {
    turn.source() == "user"
        && turn.work.is_none()
        && turn.text.len() <= 32 * 1024
        && input["document"].is_null()
        && input["previous_list_shown_to_user"].is_null()
        && input["open_todos"].as_array().is_some_and(Vec::is_empty)
        && input["dispatch"]["jobs"]
            .as_array()
            .is_some_and(Vec::is_empty)
        && match turn.attachments.len() {
            0 => requested(&turn.text),
            1 => attachment_only(&turn.text),
            _ => false,
        }
}

impl Desk {
    pub(super) async fn direct_reply(
        &self,
        server: &Server,
        turn: &mut Turn,
        cwd: &Path,
        input: String,
        choice: &fuzukue_server_protocol::ConversationModelSelection,
    ) -> Result<Option<String>> {
        let developer = crate::jobs::direct_instructions(cwd)?;
        let connection = self.codex.connection(cwd, &self.rate_limits).await?;
        let opened = connection
            .open(
                ThreadSettings {
                    cwd,
                    developer: &developer,
                    model: &choice.model,
                    effort: choice.effort.as_deref(),
                    fast: choice.fast,
                    ephemeral: true,
                    summary_only: true,
                    mode: PermissionMode::Plan,
                    mcp_servers: None,
                },
                None,
            )
            .await?;
        // The UI retains its actual permission setting. Only the isolated
        // provider turn has the stricter mode and no registered desk tools.
        let result = async {
            let mut restricted = Turn {
                thread_id: turn.thread_id.clone(),
                cursor: turn.cursor,
                text: turn.text.clone(),
                attachments: Vec::new(),
                request_id: turn.request_id.clone(),
                cancel: turn.cancel,
                permission_mode: PermissionMode::Plan,
                work: Some(json!({"desk_backend":ConversationBackend::Codex})),
            };
            turn.work = restricted.work.clone();
            server.checkpoint(turn, turn.work.as_ref(), None, &[])?;
            let empty = std::collections::BTreeMap::new();
            // Keep reply previews, steering and cancellation on the desk path.
            // No resident ID is persisted. The next regular turn loads history.
            let first = connection
                .turn(
                    &opened,
                    input,
                    server,
                    &restricted,
                    Some(&empty),
                    true,
                    false,
                )
                .await?;
            if first.as_ref().is_some_and(|text| text.trim().is_empty())
                && !server.store.has_chat_followup(turn)?
            {
                restricted.text.clear();
                return connection
                    .turn(
                        &opened,
                        "Please answer the original question directly.".into(),
                        server,
                        &restricted,
                        Some(&empty),
                        true,
                        false,
                    )
                    .await;
            }
            Ok(first)
        }
        .await;
        connection.disconnect(opened.conversation.id).await;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_text_source_without_a_second_tool_request() {
        use fuzukue_server_protocol::Attachment;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir(home.join("attachments")).unwrap();
        let file = Attachment {
            id: "abc".into(),
            thread_id: "a".into(),
            name: "../external.txt".into(),
            media_type: "text/plain".into(),
            size: 4,
            uploaded_at: 0,
        };
        let path = crate::attachments::path(home, &file);
        std::fs::write(&path, b"abcd").unwrap();
        let mut turn = Turn {
            thread_id: "a".into(),
            cursor: 1,
            text: "添付の内容だけで答えて".into(),
            attachments: vec![file],
            request_id: "example".into(),
            work: None,
            cancel: false,
            permission_mode: PermissionMode::Plan,
        };
        let input = task_input(home, &turn).await.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&input).unwrap()["attachment_data"]["text"],
            "abcd"
        );
        assert!(!input.contains(home.to_str().unwrap()));
        for bad in [b"abc".as_slice(), b"a\0bc", b"\xffabc"] {
            std::fs::write(&path, bad).unwrap();
            assert!(task_input(home, &turn).await.is_none());
        }
        std::fs::write(&path, b"abcd").unwrap();
        turn.attachments[0].size = MAX_TEXT + 1;
        assert!(task_input(home, &turn).await.is_none());
        turn.attachments[0].size = 4;
        turn.text = "添付を直して".into();
        assert!(task_input(home, &turn).await.is_none());
    }

    #[test]
    fn only_explicit_standalone_requests() {
        let mut turn = Turn {
            thread_id: "sample".into(),
            cursor: 1,
            text: "ツールを使わずに説明して".into(),
            attachments: Vec::new(),
            request_id: "example".into(),
            work: None,
            cancel: false,
            permission_mode: PermissionMode::Confirm,
        };
        let input = json!({"open_todos":[],"dispatch":{"jobs":[]}});
        assert!(eligible(&turn, &input));
        assert!(requested("No tools. Explain this text."));
        for example in [
            "ジョブを確認",
            "「ツール不要。」を含むファイルを検索",
            "Read this:\nNo tools.",
            "ツール不要という方針をやめて",
        ] {
            assert!(!requested(example));
        }
        for changed in [
            json!({"open_todos":[],"dispatch":{"jobs":[{}]}}),
            json!({"open_todos":[{}],"dispatch":{"jobs":[]}}),
            json!({"document":{},"open_todos":[],"dispatch":{"jobs":[]}}),
            json!({}),
        ] {
            assert!(!eligible(&turn, &changed));
        }
        turn.work = Some(json!({}));
        assert!(!eligible(&turn, &input));
        turn.work = None;
        for id in ["scheduled:1", "external:1", "worker:1"] {
            turn.request_id = id.into();
            assert!(!eligible(&turn, &input));
        }
    }
}
