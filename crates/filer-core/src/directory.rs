use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    Folder,
    File,
}

/// Folder size supplied by an external index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderSizeFact {
    pub bytes: u64,
    pub provenance: FolderSizeProvenance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderSizeProvenance {
    EverythingIndex,
}

/// Raw facts for one directory row. The host supplies its own stable key and
/// keeps any path, source identity, and link information in that host model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry<K> {
    pub key: K,
    pub name: String,
    pub kind: EntryKind,
    /// Exact byte count for a file.
    pub size: Option<u64>,
    pub folder_size: Option<FolderSizeFact>,
    pub modified: Option<SystemTime>,
}
