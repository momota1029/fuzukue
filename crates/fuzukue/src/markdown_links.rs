use std::ops::RangeInclusive;

use fuzukue_proto::{ClientMsg, FilePage, ResolvedFile};
use gpui_kit::{
    component::{h_flex, ActiveTheme as _},
    div, prelude::*, Context, Div, Stateful, Window,
};

use crate::{MarkdownLink, Workbench};

pub(super) struct WorkspaceLink {
    workspace: String,
    path: String,
    lines: Option<RangeInclusive<usize>>,
}

pub(super) enum PendingWorkspaceLink {
    Switching(WorkspaceLink),
    Resolving { request: u64, link: WorkspaceLink },
    Listing { request: u64, link: WorkspaceLink, hidden: bool },
}

fn split_line_suffix(destination: &str) -> (&str, Option<RangeInclusive<usize>>) {
    let (path, lines) = fuzukue_view::parse_file_ref(destination);
    if lines.is_some() {
        return (path, lines);
    }
    if let Some((path, number)) = destination.rsplit_once(':') {
        if !path.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
            if let Ok(line) = number.parse::<usize>() {
                if line > 0 {
                    return (path, Some(line..=line));
                }
            }
        }
    }
    (destination, None)
}

pub(super) fn is_external(destination: &str) -> bool {
    let (path, _) = split_line_suffix(destination);
    let Some((scheme, _)) = destination.split_once(':') else { return false };
    if ["http", "https", "mailto"].iter().any(|known| scheme.eq_ignore_ascii_case(known)) {
        return true;
    }
    !scheme.eq_ignore_ascii_case("file")
        && path.contains(':')
        && scheme.starts_with(|ch: char| ch.is_ascii_alphabetic())
        && scheme.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(&byte))
}

/// Turn a Markdown destination into a server workspace-relative path. Workspace
/// paths come from the server and use forward slashes on every client platform.
fn workspace_file_link(
    destination: &str,
    workspace_root: &str,
) -> Option<(String, Option<RangeInclusive<usize>>)> {
    let (raw, lines) = split_line_suffix(destination);
    let uri = raw.split_once("://").filter(|(scheme, _)| scheme.eq_ignore_ascii_case("file"));
    let raw_path = if let Some((_, rest)) = uri {
        let (host, path) = rest.split_at(rest.find('/')?);
        if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) || path.contains(['?', '#']) {
            return None;
        }
        path
    } else if raw.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:")) {
        return None;
    } else {
        raw
    };
    let path = fuzukue_view::decode_file_path(raw_path)?;
    if path.is_empty() {
        return None;
    }
    if path.contains(['\\', '\0']) {
        return None;
    }
    let relative = if path.starts_with('/') {
        let root = workspace_root.trim_end_matches('/');
        if !workspace_root.starts_with('/') {
            return None;
        }
        if path == root {
            ""
        } else {
            path.strip_prefix(root)?.strip_prefix('/')?
        }
    } else {
        path.as_ref()
    };
    let mut components = Vec::new();
    for part in relative.split('/') {
        match part {
            "" | "." => (),
            // Preserve the server's path rules, including resolution through symlinks.
            ".." => return None,
            _ => components.push(part),
        }
    }
    Some((components.join("/"), lines))
}

impl WorkspaceLink {
    fn target(&self) -> String {
        let mut target = fuzukue_view::encode_file_path(&self.path);
        if let Some(lines) = &self.lines {
            target.push_str(&format!("#L{}-L{}", lines.start(), lines.end()));
        }
        target
    }
}

impl Workbench {
    pub(super) fn handle_markdown_link(
        &mut self, link: MarkdownLink, window: &mut Window, cx: &mut Context<Self>,
    ) {
        match link {
            MarkdownLink::Workspace { workspace, destination } => {
                self.request_workspace_link(workspace, &destination, cx);
            }
            MarkdownLink::Directory { path, hidden } => {
                self.open_workspace_link_directory(path, hidden, window, cx);
            }
            MarkdownLink::Card(id) => self.open_card_link(id, cx),
            MarkdownLink::File(target) => {
                if let Some((path, lines)) = fuzukue_view::decode_file_link(&target) {
                    self.open_conversation_file(path.into_owned(), lines, window, cx);
                }
            }
        }
    }

    fn request_workspace_link(
        &mut self, workspace: Option<String>, destination: &str, cx: &mut Context<Self>,
    ) {
        self.pending_workspace_link = None;
        if self.workspace_link_error.take().is_some() {
            cx.notify();
        }
        let Some(info) = self.workspaces.entries.iter().find(|entry| Some(&entry.id) == workspace.as_ref()) else {
            self.workspace_link_notice("file-browser-link-unavailable", cx);
            return;
        };
        let Some((path, lines)) = workspace_file_link(destination, &info.path) else {
            self.workspace_link_notice("file-browser-link-outside", cx);
            return;
        };
        let link = WorkspaceLink { workspace: info.id.clone(), path, lines };
        if self.workspaces.active.as_ref() == Some(&link.workspace) && !self.workspaces.pending {
            self.resolve_workspace_link(link, cx);
        } else if !self.workspaces.pending {
            self.switch_workspace(link.workspace.clone(), cx);
            if self.workspaces.pending {
                self.pending_workspace_link = Some(PendingWorkspaceLink::Switching(link));
            }
        } else {
            self.workspace_link_notice("file-browser-link-unavailable", cx);
        }
    }

    pub(super) fn resume_workspace_link(&mut self, workspace: &str, cx: &mut Context<Self>) {
        if let Some(PendingWorkspaceLink::Switching(link)) = self.pending_workspace_link.take() {
            if link.workspace == workspace {
                self.resolve_workspace_link(link, cx);
            }
        }
    }

    fn resolve_workspace_link(&mut self, link: WorkspaceLink, cx: &mut Context<Self>) {
        if !self.file_browser_supported() {
            self.workspace_link_notice("file-browser-link-unavailable", cx);
            return;
        }
        let request = self.files.request();
        if link.path.is_empty() {
            self.check_workspace_link_directory(request, link, self.files.hidden, cx);
        } else if self.out.send(ClientMsg::ResolveFile {
            request, path: link.path.clone(), lookup_deck: false,
        }).is_ok() {
            self.pending_workspace_link = Some(PendingWorkspaceLink::Resolving { request, link });
        } else {
            self.workspace_link_notice("file-browser-link-unavailable", cx);
        }
    }

    pub(super) fn workspace_link_resolved(
        &mut self, request: u64, result: &Result<ResolvedFile, String>,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(&self.pending_workspace_link,
            Some(PendingWorkspaceLink::Resolving { request: pending, .. }) if *pending == request)
        {
            return false;
        }
        let Some(PendingWorkspaceLink::Resolving { link, .. }) = self.pending_workspace_link.take() else {
            unreachable!();
        };
        if self.workspaces.pending || self.workspaces.active.as_ref() != Some(&link.workspace) {
            return true;
        }
        if result.is_ok() {
            self.handle_markdown_link(MarkdownLink::File(link.target()), window, cx);
        } else {
            self.check_workspace_link_directory(request, link, self.files.hidden, cx);
        }
        true
    }

    fn check_workspace_link_directory(
        &mut self, request: u64, link: WorkspaceLink, hidden: bool, cx: &mut Context<Self>,
    ) {
        if self.out.send(ClientMsg::ListFiles { request, dir: link.path.clone(), hidden }).is_ok() {
            self.pending_workspace_link = Some(PendingWorkspaceLink::Listing { request, link, hidden });
        } else {
            self.workspace_link_notice("file-browser-link-unavailable", cx);
        }
    }

    pub(super) fn workspace_link_listed(
        &mut self, request: u64, result: &Result<FilePage, String>,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(&self.pending_workspace_link,
            Some(PendingWorkspaceLink::Listing { request: pending, .. }) if *pending == request)
        {
            return false;
        }
        let Some(PendingWorkspaceLink::Listing { link, hidden, .. }) = self.pending_workspace_link.take() else {
            unreachable!();
        };
        if self.workspaces.pending || self.workspaces.active.as_ref() != Some(&link.workspace) {
            return true;
        }
        if result.is_ok() {
            self.handle_markdown_link(MarkdownLink::Directory { path: link.path, hidden }, window, cx);
        } else if hidden {
            self.workspace_link_notice("file-browser-link-missing", cx);
        } else {
            self.check_workspace_link_directory(request, link, true, cx);
        }
        true
    }

    fn workspace_link_notice(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.workspace_link_error = Some(key);
        cx.notify();
    }

    pub(super) fn render_workspace_link_notice(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let message = tr!(self.workspace_link_error?);
        let theme = cx.theme();
        Some(h_flex().id("workspace-link-notice").flex_none().items_center()
            .px_3().py_1().gap_2().bg(theme.secondary).border_b_1().border_color(theme.border)
            .child(div().flex_1().text_sm().text_color(theme.foreground).child(message))
            .child(crate::sidebar::row_button("dismiss-workspace-link-notice", crate::icons::Symbol::X, tr!("editor-close-tab"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace_link_error = None;
                    cx.notify();
                }))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/srv/project";

    #[test]
    fn resolves_workspace_link_forms() {
        for (destination, path, line) in [
            ("target/progress/spec.md", "target/progress/spec.md", None),
            ("./target/openrule/shots/", "target/openrule/shots", None),
            ("./target/y/a.png", "target/y/a.png", None),
            ("docs/a%20b%23c%25.md#L12", "docs/a b#c%.md", Some(12)),
            ("README.md:12", "README.md", Some(12)),
            ("docs/chapter.pdf:31", "docs/chapter.pdf", Some(31)),
            ("docs/a%3A12", "docs/a:12", None),
            ("docs/a#L9:12", "docs/a#L9", Some(12)),
            ("/srv/project/./docs/x#L9", "docs/x", Some(9)),
            ("file:///srv/project/docs/a%20b:2", "docs/a b", Some(2)),
            ("FILE://localhost/srv/project/docs/a#L7", "docs/a", Some(7)),
            ("./", "", None),
            ("/srv/project", "", None),
        ] {
            assert!(!is_external(destination), "{destination}");
            assert_eq!(
                workspace_file_link(destination, ROOT),
                Some((path.into(), line.map(|line| line..=line))),
                "{destination}",
            );
        }
        assert_eq!(workspace_file_link("docs/a#L2-L9", ROOT), Some(("docs/a".into(), Some(2..=9))));
    }

    #[test]
    fn accepts_absolute_paths_only_in_the_origin_workspace() {
        let destination = "/srv/other/docs/a";
        assert_eq!(workspace_file_link(destination, ROOT), None);
        assert_eq!(workspace_file_link(destination, "/srv/other"), Some(("docs/a".into(), None)));
        for destination in [
            "/srv/project-sibling/a", "file:///etc/a", "file://other/srv/project/a",
            "../outside", "%2e%2e/outside", "/srv/project/%2e%2e/outside", "%FF", "a%00",
        ] {
            assert_eq!(workspace_file_link(destination, ROOT), None, "{destination}");
        }
    }

    #[test]
    fn detects_external_urls_before_workspace_paths() {
        for destination in [
            "http://example.com:12", "https://example.com/a#L12", "mailto:person@example.com",
            "HTTPS://example.com", "custom://example.com",
        ] {
            assert!(is_external(destination), "{destination}");
        }
    }

    #[test]
    fn feeds_the_existing_file_link_decoder() {
        let (path, lines) = workspace_file_link("a%23L9%25.md:12", ROOT).unwrap();
        let target = WorkspaceLink { workspace: "project".into(), path, lines }.target();
        let (path, lines) = fuzukue_view::decode_file_link(&target).unwrap();
        assert_eq!(path, "a#L9%.md");
        assert_eq!(lines, Some(12..=12));
    }
}
