//! The desk can query an explicitly shared, running app. It cannot turn on
//! sharing, load a source, or inject an arbitrary action into the editor.
use super::{protected, safe_path, Command, DocumentLocator, Receipt, Server, Status};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{is_environment_path, ui::Kind, ENVIRONMENT_DOCUMENT_ROOT};
use serde_json::Value;

pub(super) fn parse(name: &str, mut args: Value) -> Result<Command> {
    let kind = match name {
        "yumark_app_view" => "app_view",
        "yumark_app_call" => "app_call",
        _ => anyhow::bail!("Unknown app request"),
    };
    // Use the wire type to enforce exact fields and integer bounds. Never
    // accept the command tag itself from the MCP caller.
    let fields = args.as_object_mut().context("Expected app arguments")?;
    ensure!(
        fields.insert("kind".into(), kind.into()).is_none(),
        "Unexpected kind"
    );
    let command: Command = serde_json::from_value(args).context("Invalid app arguments")?;
    match &command {
        Command::AppView { tab } => ensure!(*tab > 0, "Invalid app tab"),
        Command::AppCall {
            tab,
            session,
            revision,
            name,
            ..
        } => {
            ensure!(
                *tab > 0 && valid_session(session) && *revision > 0,
                "Invalid app target"
            );
            ensure!(
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "Invalid app operation"
            );
        }
        _ => anyhow::bail!("Invalid app command"),
    }
    Ok(command)
}

fn valid_session(session: &str) -> bool {
    !session.trim().is_empty() && session.len() <= 128 && !session.chars().any(char::is_control)
}

pub(super) fn check_target(server: &Server, locator: &DocumentLocator) -> Result<()> {
    let route = server
        .settings
        .host(&locator.toryo_id)
        .context("Workspace unavailable")?;
    let path = &locator.relative_path;
    let root_matches = if locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
        is_environment_path(path)
    } else {
        !locator.root_id.is_empty() && locator.root_id == route.project_workspace
    };
    ensure!(
        root_matches
            && safe_path(path)
            && std::path::Path::new(path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("yu"))
            && !route
                .protected_paths
                .iter()
                .any(|rule| protected(path, rule.as_ref())),
        "Expected an unprotected .yu file opened in this post"
    );
    Ok(())
}

pub(super) fn validate_receipt(command: &Command, receipt: &Receipt) -> Result<()> {
    let tab = match command {
        Command::AppView { tab } | Command::AppCall { tab, .. } => tab,
        _ => {
            ensure!(receipt.app.is_none(), "Unexpected app content");
            return Ok(());
        }
    };
    if receipt.status != Status::Applied {
        ensure!(
            receipt.app.is_none()
                && receipt.status != Status::Confirmation
                && (receipt.status != Status::Queued || matches!(command, Command::AppCall { .. })),
            "Invalid app failure"
        );
        return Ok(());
    }
    ensure!(
        !receipt.blocked
            && receipt
                .tabs
                .iter()
                .any(|t| t.active && t.kind == Kind::Document && t.tab == *tab),
        "Shared app is not active"
    );
    let app = receipt.app.as_ref().context("Missing app receipt")?;
    ensure!(
        valid_session(&app.session) && app.revision > 0,
        "Invalid app receipt"
    );
    if let Command::AppCall {
        session, revision, ..
    } = command
    {
        ensure!(
            &app.session == session
                && app.revision > *revision
                && app.tools.is_empty()
                && app.screen.is_empty(),
            "Invalid app acknowledgement"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
