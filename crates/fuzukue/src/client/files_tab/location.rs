use std::{
    net::SocketAddr,
    time::{Duration, UNIX_EPOCH},
};

use filer_core::{Entry, EntryKind};
use fuzukue_server_protocol::{DocumentRoot, FileEntry, ENVIRONMENT_DOCUMENT_ROOT};

use super::super::document_browser::{list_environment_files, list_folder};

#[derive(Clone)]
pub(super) struct Folder {
    pub root: DocumentRoot,
    pub path: String,
}

impl Folder {
    pub fn is_environment(&self) -> bool {
        self.root.root_id == ENVIRONMENT_DOCUMENT_ROOT
    }

    pub fn at(&self, path: String) -> Self {
        Self {
            root: self.root.clone(),
            path,
        }
    }

    pub async fn entries(&self, address: SocketAddr) -> anyhow::Result<Vec<Row>> {
        let entries = if self.is_environment() {
            list_environment_files(address, &self.root.toryo_id, &self.path).await?
        } else {
            list_folder(address, &self.root.toryo_id, &self.path).await?
        };
        Ok(entries.into_iter().map(row).collect())
    }
}

#[derive(Clone, Debug)]
pub(super) struct FileKey {
    pub path: String,
    pub document_id: Option<String>,
}

pub(super) type Row = Entry<FileKey>;

pub(super) fn row(entry: FileEntry) -> Row {
    Row {
        key: FileKey {
            path: entry.relative_path,
            document_id: entry.document_id,
        },
        name: entry.name,
        kind: if entry.is_directory {
            EntryKind::Folder
        } else {
            EntryKind::File
        },
        size: entry.size,
        folder_size: None,
        modified: entry.modified.and_then(|seconds| {
            chrono::DateTime::from_timestamp(seconds, 0)?;
            let delta = Duration::from_secs(seconds.unsigned_abs());
            if seconds < 0 {
                UNIX_EPOCH.checked_sub(delta)
            } else {
                UNIX_EPOCH.checked_add(delta)
            }
        }),
    }
}

/// The wire uses slash-delimited workspace paths, Unix paths, and Windows
/// drive/UNC paths. A Unix filename can contain a literal backslash.
pub(super) fn breadcrumbs(path: &str) -> Vec<(String, String)> {
    let windows = path.starts_with("\\\\")
        || matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
    let path = if windows {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let mut crumbs = Vec::new();
    let mut parent = String::new();
    let mut parts = path
        .trim_start_matches('/')
        .split('/')
        .filter(|part| !part.is_empty());
    if path.starts_with("//") {
        let (Some(server), Some(share)) = (parts.next(), parts.next()) else {
            return crumbs;
        };
        parent = format!("//{server}/{share}");
    } else if path.starts_with('/') {
        parent.push('/');
    } else if windows {
        if let Some(drive) = parts.next() {
            parent = format!("{drive}/");
        }
    }
    if !parent.is_empty() {
        crumbs.push((parent.clone(), parent.clone()));
    }
    for part in parts {
        if !parent.is_empty() && !parent.ends_with('/') {
            parent.push('/');
        }
        parent.push_str(part);
        crumbs.push((part.to_owned(), parent.clone()));
    }
    crumbs
}

#[cfg(test)]
mod tests {
    use super::breadcrumbs;

    #[test]
    fn breadcrumbs_preserve_host_roots_and_names() {
        let paths = |path| {
            breadcrumbs(path)
                .into_iter()
                .map(|(_, path)| path)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths("/mnt/c/日本 語"),
            ["/", "/mnt", "/mnt/c", "/mnt/c/日本 語"]
        );
        assert_eq!(
            paths(r"/home/literal\slash"),
            ["/", "/home", r"/home/literal\slash"]
        );
        assert_eq!(
            paths(r"C:\Users\日本 語"),
            ["C:/", "C:/Users", "C:/Users/日本 語"]
        );
        assert_eq!(
            paths("//server/share/Notes"),
            ["//server/share", "//server/share/Notes"]
        );
        assert_eq!(
            paths(r"\\server\share\Notes"),
            ["//server/share", "//server/share/Notes"]
        );
        assert_eq!(paths("notes/2026"), ["notes", "notes/2026"]);
    }
}
