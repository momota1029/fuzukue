//! An app command targets a handle observed in this post. The client also
//! checks that the post came from the active workspace's own composer.
use super::{protected, safe_path, Command, DocumentLocator, Receipt, Server, Status};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{is_environment_path, ui::Kind, ENVIRONMENT_DOCUMENT_ROOT};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Lives for one post. Clients issue a fresh handle for every new target.
/// In particular a document must never become a built-in app by changing kind.
#[derive(Default)]
pub(super) struct Handles {
    pub(super) active: Option<u32>,
    builtin: HashMap<u32, bool>,
}

impl Handles {
    pub(super) fn observe(&mut self, command: &Command, receipt: &Receipt) -> Result<()> {
        let previous = self.active.take();
        let mut seen = HashSet::new();
        let mut active = None;
        for tab in &receipt.tabs {
            ensure!(tab.tab != 0 && seen.insert(tab.tab), "Invalid UI handle");
            ensure!(
                self.builtin
                    .get(&tab.tab)
                    .is_none_or(|builtin| *builtin == (tab.kind == Kind::App)),
                "Built-in app and other tabs cannot share handles"
            );
            if tab.active && tab.kind == Kind::App {
                ensure!(!tab.source && active.is_none(), "Ambiguous active app");
                active = Some(tab.tab);
            }
        }
        // State reads have no request ID or rate budget. Bound the identity
        // history even if a broken peer reports a fresh handle on every read.
        let new = seen
            .iter()
            .filter(|&id| !self.builtin.contains_key(id))
            .count();
        ensure!(
            self.builtin.len() + new <= super::MAX_TABS * super::MAX_RECEIPTS,
            "Too many UI handles in one post"
        );
        self.builtin.extend(
            receipt
                .tabs
                .iter()
                .map(|tab| (tab.tab, tab.kind == Kind::App)),
        );
        if matches!(command, Command::State) {
            if receipt.status == Status::Applied && !receipt.blocked {
                self.active = active;
            }
        } else if previous == active {
            self.active = previous;
        }
        Ok(())
    }
}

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

pub(super) fn validate_receipt(
    command: &Command,
    receipt: &Receipt,
    expected: Option<Kind>,
) -> Result<()> {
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
                .any(|t| t.active && Some(t.kind) == expected && t.tab == *tab),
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
