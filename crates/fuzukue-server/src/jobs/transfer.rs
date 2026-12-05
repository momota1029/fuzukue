use super::{Server, Toryo, Turn};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_server_protocol::ATTACHMENT_CHUNK_SIZE;
use serde_json::{json, Value};
use tokio::{fs::File, io::AsyncReadExt as _};
use toryo_core::AgentAttachment;

pub(super) fn describe(server: &Server, turn: &Turn) -> Result<Vec<AgentAttachment>> {
    turn.attachments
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
    turn: &Turn,
    route: &Toryo,
    input: &Value,
) -> Result<()> {
    let Some(files) = input.get("attachments") else {
        return Ok(());
    };
    let files: Vec<AgentAttachment> = serde_json::from_value(files.clone())?;
    ensure!(
        files.len() == turn.attachments.len(),
        "Incomplete job attachment manifest"
    );
    let mut buffer = vec![0; ATTACHMENT_CHUNK_SIZE];
    for (source, target) in turn.attachments.iter().zip(files) {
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
