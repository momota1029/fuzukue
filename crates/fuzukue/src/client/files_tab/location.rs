use std::{
    net::SocketAddr,
    time::{Duration, UNIX_EPOCH},
};

use filer_core::{Entry, EntryKind};
use fuzukue_server_protocol::{DocumentRoot, FileEntry, ENVIRONMENT_DOCUMENT_ROOT};

use super::super::document_browser::{list_environment_files, list_folder};

// None represents the list of roots, which is also a valid history entry.
pub(super) struct History {
    pub current: Option<Folder>,
    pub back: Vec<Option<Folder>>,
    pub forward: Vec<Option<Folder>>,
}

impl History {
    pub fn new(current: Option<Folder>) -> Self {
        Self {
            current,
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    pub fn visit(&mut self, next: Option<Folder>) {
        if self.current != next {
            self.back.push(std::mem::replace(&mut self.current, next));
            self.forward.clear();
        }
    }

    pub fn travel(&mut self, forward: bool) -> bool {
        let (from, to) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let Some(next) = from.pop() else { return false };
        to.push(std::mem::replace(&mut self.current, next));
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Folder {
    pub root: DocumentRoot,
    pub path: String,
}

impl Folder {
    pub fn name(&self) -> String {
        breadcrumbs(&self.path)
            .pop()
            .map_or_else(|| self.root.name.clone(), |(name, _)| name)
    }

    pub fn display_path(&self) -> String {
        let mut name = self.root.name.clone();
        if name != self.root.toryo_id {
            name.push_str(&format!(" · {}", self.root.toryo_id));
        }
        if self.is_environment() {
            let path = if self.path.is_empty() {
                "~"
            } else {
                &self.path
            };
            format!("{name} · {path}")
        } else if self.path.is_empty() {
            name
        } else {
            format!("{name} / {}", self.path)
        }
    }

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

// Keep the distinguishing parent visible even if a long shared prefix
// would be truncated. Identical locations (including the roots page) get
// an ordinal as a display hint only; actions always use the entity ID.
pub(super) fn folder_hints(folders: &[Option<&Folder>]) -> Vec<Option<String>> {
    let paths: Vec<_> = folders
        .iter()
        .map(|folder| {
            let Some(folder) = folder else {
                return Vec::new();
            };
            let mut parts = vec![
                folder.root.toryo_id.clone(),
                folder.root.root_id.clone(),
                folder.root.name.clone(),
            ];
            parts.extend(breadcrumbs(&folder.path).into_iter().map(|(name, _)| name));
            parts
        })
        .collect();
    paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let mut depth = 0;
            let mut copies = 0;
            let mut ordinal = 1;
            for (i, other) in paths.iter().enumerate() {
                if index == i {
                    continue;
                }
                if path == other {
                    copies += 1;
                    ordinal += usize::from(i < index);
                } else {
                    let common = path
                        .iter()
                        .rev()
                        .zip(other.iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    depth = depth.max(common);
                }
            }
            let mut hint = if copies > 0 {
                format!("#{ordinal}")
            } else {
                String::new()
            };
            if depth > 0 {
                if !hint.is_empty() {
                    hint.push_str(" · ");
                }
                hint.push_str(
                    &path[path.len().saturating_sub(depth + 1)..path.len() - 1].join("/"),
                );
            }
            (!hint.is_empty()).then_some(hint)
        })
        .collect()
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
    use super::*;

    fn folder(path: &str) -> Folder {
        Folder {
            root: DocumentRoot {
                toryo_id: "desk".into(),
                root_id: "work".into(),
                name: "Lab".into(),
            },
            path: path.into(),
        }
    }

    #[test]
    fn history_includes_roots_and_branches_only_in_the_navigating_tab() {
        let mut first = History::new(None);
        let mut other = History::new(Some(folder("notes")));
        first.visit(Some(folder("notes")));
        first.visit(Some(folder("notes/archive")));
        assert!(first.travel(false));
        assert!(other.back.is_empty());
        other.visit(Some(folder("papers")));
        assert!(other.travel(false));
        first.visit(Some(folder("notes")));
        assert!(first.travel(true));
        assert_eq!(first.current, Some(folder("notes/archive")));
        assert!(first.travel(false));
        assert!(first.travel(false));
        assert_eq!(first.current, None);
        assert!(!first.travel(false));
        first.visit(Some(folder("figures")));
        assert!(!first.travel(true));
        assert!(other.travel(true));
        assert_eq!(other.current, Some(folder("papers")));
    }

    #[test]
    fn sidebar_distinguishes_shared_suffixes_and_repeated_locations() {
        let a = folder("group/north/2026/Drafts");
        let b = folder("group/south/2026/Drafts");
        let unique = folder("papers");
        let hints = folder_hints(&[Some(&a), Some(&b), Some(&a), None, None, Some(&unique)]);
        assert_eq!(a.name(), "Drafts");
        assert_eq!(
            hints,
            [
                Some("#1 · north/2026".into()),
                Some("south/2026".into()),
                Some("#2 · north/2026".into()),
                Some("#1".into()),
                Some("#2".into()),
                None,
            ]
        );
        let mut remote = a.clone();
        remote.root.toryo_id = "remote".into();
        let hints = folder_hints(&[Some(&a), Some(&remote)]);
        assert!(hints[0].as_ref().unwrap().starts_with("desk"));
        assert!(hints[1].as_ref().unwrap().starts_with("remote"));
        let mut windows = folder(r"C:\Study\Drafts");
        windows.root.root_id = ENVIRONMENT_DOCUMENT_ROOT.into();
        assert_eq!(windows.name(), "Drafts");
        assert!(windows.display_path().ends_with(r"C:\Study\Drafts"));
    }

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
