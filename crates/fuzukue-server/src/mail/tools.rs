//! Tools are advertised only when the desk has a configured mail store.
use super::*;
use crate::{desk, service::Server, store::Turn};

const NAMES: &[&str] = &[
    "search_mail",
    "read_mail",
    "mail_thread",
    "save_attachment",
    "draft_mail",
    "mail_journal",
    "mail_folders",
];

pub(crate) fn handles(name: &str) -> bool {
    NAMES.contains(&name)
}

pub(crate) fn definitions() -> Vec<Value> {
    NAMES.iter().map(|&name| {
        let (description, properties, required): (&str, Value, &[&str]) = match name {
            "search_mail" => (
                harness_text!("Search the configured mail sources for headers and flags. Use read_mail for individual messages. Pass an empty query to search by filters alone.", "設定済みのメールソースで検索し、ヘッダーとフラグを返す。本文は read_mail で一通ずつ読む。query を空にすると条件だけで検索する。"),
                json!({
                    "query": { "type": "string" },
                    "account": { "type": "string" },
                    "folder": { "type": "string", "default": "INBOX" },
                    "from": { "type": "string" },
                    "subject": { "type": "string" },
                    "since": { "type": "string", "description": harness_text!("Inclusive date in YYYY-MM-DD or a relative period such as 7d, 4w, or 3m.", "YYYY-MM-DD または 7d / 4w / 3m。指定日を含む。") },
                    "until": { "type": "string", "description": harness_text!("Inclusive date in YYYY-MM-DD or a relative period such as 7d, 4w, or 3m.", "YYYY-MM-DD または 7d / 4w / 3m。指定日を含む。") },
                    "unseen": { "type": "boolean" },
                    "gmail": { "type": "string", "description": harness_text!("X-GM-RAW search expression for a Gmail account.", "Gmail アカウント用の X-GM-RAW 検索式。") },
                    "has_attachment": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT },
                }),
                &["query"],
            ),
            "read_mail" => (
                harness_text!("Return headers, body, and attachments for a search-result ID. The user checks review invitations in their mail client.", "検索結果の ID からメールのヘッダー、本文と添付一覧を返す。査読依頼は本人がメールクライアントで確認する。"),
                json!({
                    "id": { "type": "string" },
                    "max_chars": { "type": "integer", "minimum": 1, "maximum": MAX_CHARS, "default": MAX_CHARS },
                }),
                &["id"],
            ),
            "mail_thread" => (
                harness_text!("From a search-result ID, return up to 50 messages in the same account’s conversation, oldest first. Review invitations include headers only.", "検索で得た ID を起点に、同じアカウント内の会話を最大 50 通、古い順で返す。査読依頼はヘッダーのみ。"),
                json!({ "id": { "type": "string" } }),
                &["id"],
            ),
            "save_attachment" => (
                harness_text!("Save the attachment identified by its read_mail part number to inbox/ in the project or chosen deck. Review invitation attachments are unavailable.", "read_mail の part 番号で添付を指定し、プロジェクトまたは指定デッキの inbox/ に保存する。査読依頼の添付は取得できない。"),
                json!({
                    "id": { "type": "string" },
                    "part": { "type": "integer", "minimum": 1 },
                    "deck": { "type": "string", "description": harness_text!("Project-relative deck. Defaults to the project root.", "プロジェクト相対のデッキ。省略時はプロジェクト直下。") },
                }),
                &["id", "part"],
            ),
            "draft_mail" => (
                harness_text!("Create an EML draft in the project’s outbox/ and open Thunderbird compose for IMAP accounts when available. The user sends the message.", "プロジェクトの outbox/ に EML を作り、IMAP アカウントでは試験機能として Thunderbird の作成画面を開く。送信は利用者本人が行う。"),
                json!({
                    "account": { "type": "string" },
                    "to": { "type": "string" },
                    "cc": { "type": "string" },
                    "subject": { "type": "string" },
                    "body": { "type": "string" },
                    "in_reply_to_id": { "type": "string" },
                    "attach": { "type": "array", "items": { "type": "string" }, "description": harness_text!("Project-relative file paths.", "プロジェクト相対のファイルパス。") },
                }),
                &["account", "to", "subject", "body"],
            ),
            "mail_journal" => (
                harness_text!("Check editorial system mail by headers and mark new messages NEW. The first run for each account records a baseline.", "編集システムのメールをヘッダーで確認し、新着に NEW を付ける。各アカウントの初回は基準を記録する。"),
                json!({
                    "account": { "type": "string" },
                    "since": { "type": "string", "default": "180d" },
                    "new_only": { "type": "boolean", "default": false },
                }),
                &[],
            ),
            "mail_folders" => (
                harness_text!("List readable folders and their available special-use flags for the given account.", "指定アカウントの読み取り可能なフォルダーと、利用できる特殊用途フラグを返す。"),
                json!({ "account": { "type": "string" } }),
                &["account"],
            ),
            _ => unreachable!(),
        };
        json!({
            "name": name, "description": format!("{description} {}", content_notice()),
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint": !matches!(name,"draft_mail" | "save_attachment" | "mail_journal"),
                "openWorldHint":true}
        })
    }).collect()
}

pub(crate) async fn call(
    server: &Server,
    turn: Option<&Turn>,
    name: &str,
    args: Value,
) -> Result<Value> {
    let store = server.mail.as_ref().context("Mail is not configured")?;
    let turn = turn
        .filter(|t| t.source() == "user" && !t.cancel)
        .context("Mail requires an active user turn")?;
    ensure!(server.store.desk_turn_active(turn)?, "Mail requires a live conversation");
    // The desk's working directory also holds its database and service configuration.
    // Do not allow draft attachments to be read from that directory.
    let project = server.home.join("mail-files");
    if matches!(name, "save_attachment" | "draft_mail") {
        let prompt = format!("mail-{}", auth::nonce());
        let details = if name == "draft_mail" {
            format!("Create a draft for {} (Cc {}) with attachments {}? This may open Thunderbird. No mail will be sent.", args["to"], args["cc"], args["attach"])
        } else {
            format!(
                "Save mail attachment {} under mail-files (deck {})?",
                args["part"], args["deck"]
            )
        };
        ensure!(
            desk::ask_approval(server, turn, &prompt, details).await? == "accept",
            "Mail operation declined"
        );
        ensure!(server.store.desk_turn_active(turn)?, "Mail turn ended");
        fs::create_dir_all(&project)?;
    }
    let mut data = match name {
        "search_mail" => Box::pin(store.search(serde_json::from_value(args)?)).await?,
        "read_mail" => Box::pin(store.read(serde_json::from_value(args)?)).await?,
        "mail_thread" => Box::pin(store.thread(serde_json::from_value(args)?)).await?,
        "save_attachment" => Box::pin(store.save(project, serde_json::from_value(args)?)).await?,
        "draft_mail" => Box::pin(store.draft(project, serde_json::from_value(args)?)).await?,
        "mail_journal" => Box::pin(store.journal(serde_json::from_value(args)?)).await?,
        "mail_folders" => Box::pin(store.folders(serde_json::from_value(args)?)).await?,
        _ => bail!("Unknown mail tool"),
    };
    data["notice"] = json!(content_notice());
    Ok(data)
}
