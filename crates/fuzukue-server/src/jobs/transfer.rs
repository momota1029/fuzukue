use super::{Server, Toryo};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use fuzukue_server_protocol::{ATTACHMENT_CHUNK_SIZE, Attachment};
use serde_json::{Value, json};
use tokio::{fs::File, io::AsyncReadExt as _};
use toryo_core::AgentAttachment;

pub(super) fn describe(
    server: &Server,
    attachments: &[Attachment],
) -> Result<Vec<AgentAttachment>> {
    attachments
        .iter()
        .map(|attachment| {
            Ok(AgentAttachment {
                id: server.store.new_attachment_id()?,
                name: attachment.name.clone(),
                media_type: attachment.media_type.clone(),
                size: attachment.size,
            })
        })
        .collect()
}

pub(super) async fn stage(
    server: &Server,
    attachments: &[Attachment],
    route: &Toryo,
    input: &Value,
) -> Result<()> {
    let Some(files) = input.get("attachments") else {
        return Ok(());
    };
    let files: Vec<AgentAttachment> = serde_json::from_value(files.clone())?;
    ensure!(
        files.len() == attachments.len(),
        "Incomplete job attachment manifest"
    );
    let mut buffer = vec![0; ATTACHMENT_CHUNK_SIZE];
    for (source, target) in attachments.iter().zip(files) {
        let mut file = File::open(crate::attachments::path(&server.home, source)).await?;
        ensure!(
            file.metadata().await?.len() == target.size,
            "Stored attachment length changed"
        );
        let mut offset = 0;
        loop {
            let bytes =
                &mut buffer[..(target.size - offset).min(ATTACHMENT_CHUNK_SIZE as u64) as usize];
            file.read_exact(bytes).await?;
            route
                .agent(
                    json!({
                        "op":"stage_attachment", "id":target.id, "size":target.size,
                        "offset":offset, "data":STANDARD.encode(&*bytes),
                    }),
                    "attachment_staged",
                )
                .await?;
            offset += bytes.len() as u64;
            if offset == target.size {
                break;
            }
        }
    }
    Ok(())
}
