//! A [`FileProvider`](crate::FileProvider) backed by `std::fs`, behind the `fs` feature.
//! The resolver itself never touches the file system.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::FileProvider;

const MAX_WALK_DEPTH: usize = 16;
const MAX_LISTED: usize = 2_000;

/// Reads regular files below a workspace root. Symbolic links are never
/// followed, and files over `max_bytes` are treated as missing.
#[derive(Clone, Debug)]
pub struct FsProvider {
    root: PathBuf,
    max_bytes: u64,
}

impl FsProvider {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            max_bytes: 512 * 1024,
        }
    }

    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// The file below the root, if no component is a link, `..` or absolute.
    fn locate(&self, path: &str) -> Option<PathBuf> {
        let mut full = self.root.clone();
        for part in path.split('/') {
            if part.is_empty() || part == "." || part == ".." || part.contains('\\') {
                return None;
            }
            full.push(part);
            if fs::symlink_metadata(&full).ok()?.file_type().is_symlink() {
                return None;
            }
        }
        Some(full)
    }
}

impl FileProvider for FsProvider {
    fn read(&self, path: &str) -> Option<String> {
        let full = self.locate(path)?;
        let meta = fs::symlink_metadata(&full).ok()?;
        if !meta.is_file() || meta.len() > self.max_bytes {
            return None;
        }
        fs::read_to_string(full).ok()
    }

    fn tex_files(&self) -> Vec<String> {
        fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) {
            if depth > MAX_WALK_DEPTH {
                return;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                if out.len() >= MAX_LISTED {
                    return;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let rel = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                if kind.is_dir() {
                    walk(&entry.path(), &rel, depth + 1, out);
                } else if kind.is_file() && name.ends_with(".tex") {
                    out.push(rel);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, "", 0, &mut out);
        out
    }
}
