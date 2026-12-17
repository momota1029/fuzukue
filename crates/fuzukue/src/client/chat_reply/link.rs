use std::{net::SocketAddr, ops::Range};

use fuzukue_server_protocol::{
    is_environment_path, DocumentLocator, DocumentRoot, Request, Response,
    ENVIRONMENT_DOCUMENT_ROOT,
};
use gpui_kit::{
    base::text::Link,
    component::{notification::Notification, WindowExt as _},
    Context, PromptButton, PromptLevel, Window,
};
use url::Url;

use crate::{
    document_browser::{document_roots, legacy_document_roots},
    document_content::DocumentFile,
    external, wire, Client,
};

#[derive(Debug, PartialEq)]
enum Target {
    Web(Url),
    File(String),
}

fn drive_path(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn target(raw: &str) -> Option<Target> {
    if raw.trim() != raw || raw.chars().any(char::is_control) {
        return None;
    }
    if let Some((scheme, rest)) = raw.split_once(':') {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            // Don't let URL parser recovery turn a malformed path into an external launch.
            let authority = rest.strip_prefix("//")?;
            if authority.starts_with('/') || raw.contains('\\') {
                return None;
            }
            let url = Url::parse(raw).ok()?;
            return url.has_host().then_some(Target::Web(url));
        }
    }

    let path = raw.split_once('#').map_or(raw, |(path, _)| path);
    let file_url = path
        .split_once(':')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("file"));
    let path = match file_url {
        Some((_, rest)) => local_file_url_path(rest)?,
        None => path,
    };
    host_path(path).map(Target::File)
}

// Url::to_file_path would apply the client OS's rules, and URL normalization
// would erase parent traversal before we can reject it.
fn local_file_url_path(rest: &str) -> Option<&str> {
    let path = if let Some(authority) = rest.strip_prefix("//") {
        let (host, path) = authority.split_at(authority.find('/')?);
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return None;
        }
        path
    } else {
        rest
    };
    let tail = path.strip_prefix('/')?;
    Some(if drive_path(tail) { tail } else { path })
}

fn host_path(path: &str) -> Option<String> {
    if path.contains('?')
        || path.split('%').skip(1).any(|escape| {
            let Some(pair) = escape.get(..2) else {
                return true;
            };
            !pair.bytes().all(|b| b.is_ascii_hexdigit())
                || pair.eq_ignore_ascii_case("2f")
                || pair.eq_ignore_ascii_case("5c")
        })
    {
        return None;
    }
    let decoded = fuzukue_view::decode_file_path(path)?;
    let path = decoded.as_ref();
    let windows = drive_path(path);
    let body = if windows { &path[3..] } else { path };
    if path.starts_with("//")
        || path.starts_with('\\')
        || path.starts_with("~/")
        || body.contains(':')
        || (windows && body.starts_with(['/', '\\']))
        || (!windows && path.contains('\\'))
        || path.chars().any(char::is_control)
        || path.ends_with(['/', '\\'])
    {
        return None;
    }
    let prefix = if windows { &path[..2] } else { "" };
    let mut parts = Vec::new();
    for part in body.split(['/', '\\']) {
        match part {
            "" | "." => (),
            ".." => return None,
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return None;
    }
    let slash = if windows || path.starts_with('/') {
        "/"
    } else {
        ""
    };
    Some(format!("{prefix}{slash}{}", parts.join("/")))
}

// GFM literal autolinks can absorb the Japanese prose after a URL. Only
// recognize supported schemes, keeping balanced delimiters in the path.
pub(super) fn bare_links(text: &str) -> Vec<(Range<usize>, Link)> {
    let mut links = Vec::new();
    let mut skip = 0;
    for (start, _) in text.match_indices(['h', 'H', 'f', 'F']) {
        if start < skip
            || text[..start].ends_with(|c: char| c.is_ascii_alphanumeric() || "_:/@".contains(c))
        {
            continue;
        }
        let rest = &text[start..];
        if !["https://", "http://", "file://"].iter().any(|prefix| {
            rest.get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        }) {
            continue;
        }
        let mut parens = 0;
        let mut brackets = 0;
        let end = rest
            .find(|c: char| {
                match c {
                    '(' => parens += 1,
                    '[' => brackets += 1,
                    ')' if parens > 0 => parens -= 1,
                    ']' if brackets > 0 => brackets -= 1,
                    ')' | ']' => return true,
                    _ => {
                        return c.is_whitespace()
                            || c.is_control()
                            || "<>\"`{}|、。，．！？：；（）［］【】「」『』〈〉《》“”‘’"
                                .contains(c)
                    }
                }
                false
            })
            .unwrap_or(rest.len());
        skip = start + end;
        let url = rest[..end].trim_end_matches(['.', ',', ':', ';', '!', '?', '\'']);
        if target(url).is_some() {
            links.push((start..start + url.len(), Link::new(url.to_owned())));
        }
    }
    links
}

const UNAVAILABLE: &str = "fuzukue-client-chat-file-unavailable";
const NO_BASE: &str = "fuzukue-client-chat-file-relative";

fn locator(root: &DocumentRoot, path: String) -> DocumentLocator {
    DocumentLocator {
        toryo_id: root.toryo_id.clone(),
        root_id: root.root_id.clone(),
        relative_path: path,
    }
}

fn project_root(roots: &[DocumentRoot]) -> Result<Option<&DocumentRoot>, &'static str> {
    let mut projects = roots
        .iter()
        .filter(|r| !r.root_id.is_empty() && r.root_id != ENVIRONMENT_DOCUMENT_ROOT);
    match (projects.next(), projects.next()) {
        (only, None) => Ok(only),
        _ => Err(NO_BASE),
    }
}

// A chat has no client-side working directory. Use the connected server's
// sole project, or its sole saved reference folder on an environment-only Dev.
async fn relative_locator(
    address: SocketAddr,
    path: String,
) -> Result<DocumentLocator, &'static str> {
    let roots = legacy_document_roots(address)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if let Some(root) = project_root(&roots)? {
        return Ok(locator(root, path));
    }
    let Ok(Response::ReferenceFolders { folders }) =
        wire::command(address, &Request::ListReferenceFolders).await
    else {
        return Err(NO_BASE);
    };
    let [folder] = folders.as_slice() else {
        return Err(NO_BASE);
    };
    if !is_environment_path(&folder.path) {
        return Err(NO_BASE);
    }
    let roots = document_roots(address).await.map_err(|_| UNAVAILABLE)?;
    let root = roots
        .iter()
        .find(|r| r.root_id == ENVIRONMENT_DOCUMENT_ROOT && r.toryo_id == folder.toryo_id)
        .ok_or(UNAVAILABLE)?;
    let base = folder.path.trim_end_matches('/');
    Ok(locator(root, format!("{base}/{path}")))
}

async fn resolve_file(
    address: SocketAddr,
    path: String,
    locale: fuzukue_i18n::Locale,
    cx: &mut gpui_kit::AsyncWindowContext,
) -> Result<Option<DocumentFile>, &'static str> {
    let location = if is_environment_path(&path) {
        let mut roots = document_roots(address).await.map_err(|_| UNAVAILABLE)?;
        roots.retain(|r| r.root_id == ENVIRONMENT_DOCUMENT_ROOT);
        // Never send the path to other hosts to guess which one owns it.
        let root = match roots.as_slice() {
            [] => return Err(UNAVAILABLE),
            [only] => only,
            _ => {
                let mut options = roots
                    .iter()
                    .map(|r| PromptButton::new(r.name.clone()))
                    .collect::<Vec<_>>();
                options.push(PromptButton::cancel(locale.text("fuzukue-client-cancel")));
                let answer = cx
                    .update(|window, cx| {
                        window.prompt(
                            PromptLevel::Info,
                            locale.text("fuzukue-client-chat-file-host"),
                            Some(&path),
                            &options,
                            cx,
                        )
                    })
                    .map_err(|_| UNAVAILABLE)?;
                let Some(root) = answer.await.ok().and_then(|choice| roots.get(choice)) else {
                    return Ok(None);
                };
                root
            }
        };
        locator(root, path)
    } else {
        relative_locator(address, path).await?
    };
    DocumentFile::resolve(address, location)
        .await
        .map(Some)
        .map_err(|_| UNAVAILABLE)
}

impl Client {
    pub(super) fn open_chat_link(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chat_link_task = None;
        window.remove_notification::<Target>(cx);
        let locale = self.locale;
        let address = self.address;
        let warn = move |key, window: &mut Window, cx: &mut gpui_kit::App| {
            window.push_notification(Notification::warning(locale.text(key)).id::<Target>(), cx);
        };
        match target(raw) {
            Some(Target::Web(url)) => {
                #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                if let Some(links) = cx.try_global::<crate::shot::SidebarResizeLinks>() {
                    links.record(url.as_str());
                    return;
                }
                // GPUI's open_url logs ShellExecuteW failures without notifying the caller.
                cx.spawn_in(window, async move |_, cx| {
                    if smol::unblock(move || external::open(url.as_str().as_ref()))
                        .await
                        .is_err()
                    {
                        let _ = cx.update(|window, cx| {
                            warn("fuzukue-client-chat-browser-error", window, cx)
                        });
                    }
                })
                .detach();
            }
            Some(Target::File(path)) => {
                self.chat_link_task = Some(cx.spawn_in(window, async move |view, cx| {
                    let result = resolve_file(address, path, locale, cx).await;
                    let _ = view.update_in(cx, |this, window, cx| {
                        if this.close_request.is_some() || this.address != address {
                            return;
                        }
                        match result {
                            Ok(Some(file)) => this.preview_chat_file(file, window, cx),
                            Ok(None) => (),
                            Err(key) => warn(key, window, cx),
                        }
                    });
                }));
            }
            None => warn("fuzukue-client-chat-link-unsupported", window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_urls_keep_balanced_delimiters_and_stop_at_japanese_punctuation() {
        let text = "参照：https://a.example/資料(1)。続きは「HTTP://[::1]:8080/a?b=1&c=2」、
           (https://example.invalid/a(b)). file:///home/u/target/job-123/ja/comment-review.png！";
        let urls = bare_links(text)
            .into_iter()
            .map(|(range, link)| {
                assert_eq!(&text[range.clone()], link.url.as_ref());
                &text[range]
            })
            .collect::<Vec<_>>();
        assert_eq!(
            urls,
            [
                "https://a.example/資料(1)",
                "HTTP://[::1]:8080/a?b=1&c=2",
                "https://example.invalid/a(b)",
                "file:///home/u/target/job-123/ja/comment-review.png",
            ]
        );
        assert!(bare_links("nothttp://x https:///x file://other/doc file:///a/../b").is_empty());
    }

    #[test]
    fn relative_paths_require_one_registered_project() {
        let root = |host: &str, id: &str| DocumentRoot {
            toryo_id: host.into(),
            root_id: id.into(),
            name: host.into(),
        };
        let mut roots = vec![root("dev", ""), root("dev", ENVIRONMENT_DOCUMENT_ROOT)];
        assert_eq!(project_root(&roots), Ok(None));
        roots.push(root("wsl", "project"));
        let location = locator(project_root(&roots).unwrap().unwrap(), "notes/a.md".into());
        assert_eq!(location.toryo_id, "wsl");
        assert_eq!(location.root_id, "project");
        assert_eq!(location.relative_path, "notes/a.md");
        roots.push(root("windows", "project"));
        assert_eq!(project_root(&roots), Err(NO_BASE));
    }

    #[test]
    fn only_http_and_https_are_dispatched_externally() {
        for (input, expected) in [
            (
                "http://example.com:8080/note",
                "http://example.com:8080/note",
            ),
            (
                "HTTPS://Example.COM/a%20b?x=1&y=2#L5",
                "https://example.com/a%20b?x=1&y=2#L5",
            ),
        ] {
            let Some(Target::Web(url)) = target(input) else {
                panic!("{input}")
            };
            assert_eq!(url.as_str(), expected);
        }
        for input in [
            "javascript:alert(1)",
            "data:text/html,something",
            "mailto:test@example.com",
            "ms-settings:privacy",
            "shell:AppsFolder",
            "x://other/target",
            "https:README",
            "https://",
            "http:///a",
            "https://a\nb",
            r"http:\\host\path",
            " https://a",
            "https://example.com:invalid",
        ] {
            assert_eq!(target(input), None, "{input}");
        }
    }

    #[test]
    fn paths_use_the_hosts_syntax_on_any_client() {
        for (input, expected) in [
            (
                "/home/user/delivery/DELIVERY.md",
                "/home/user/delivery/DELIVERY.md",
            ),
            (
                "file:///home/u/%E5%9B%B3%201%23a.png#L2",
                "/home/u/図 1#a.png",
            ),
            ("FILE://localhost/home/a+b.png", "/home/a+b.png"),
            ("file:/home/u/test.txt", "/home/u/test.txt"),
            ("./notes/./a%2520b.md#part", "notes/a%20b.md"),
            ("DELIVERY.md", "DELIVERY.md"),
            (r"C:\Users\dev\shot.png", "C:/Users/dev/shot.png"),
            ("file:///D:/Project%20A/file.md", "D:/Project A/file.md"),
            ("C:/Downloads/run.cmd", "C:/Downloads/run.cmd"),
            ("/tmp/run.exe", "/tmp/run.exe"),
        ] {
            assert_eq!(
                target(input),
                Some(Target::File(expected.into())),
                "{input}"
            );
        }
    }

    #[test]
    fn rejects_network_authorities_malformed_paths_and_traversal() {
        for input in [
            "",
            "#only",
            "/",
            ".",
            "C:foo",
            r"\\server\share\a",
            "//server/share",
            "file://server/path",
            "file:////server/share",
            "file://user@localhost/home/a",
            "file:relative",
            "file:///home/a?query",
            "~/file",
            "../other",
            "a/../b",
            "file:///home/%2e%2e/other",
            "%2E%2E/other",
            "a%2fb",
            "%5C%5Cserver",
            "a%00b",
            "%ff",
            "%zz",
            "a%0Db",
            "file:///C:/ads:name",
            "docs/",
        ] {
            assert_eq!(target(input), None, "{input}");
        }
    }
}
