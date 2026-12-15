use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};

use super::format::{self, ParsedYaml, YamlBudget};

const FILE_LIMIT: usize = 4 * 1024 * 1024;
const TOTAL_LIMIT: usize = 64 * 1024 * 1024;
const ENTRY_LIMIT: usize = 40_000;

pub(super) struct Input<'a> {
    root: &'a Path,
    bytes: usize,
    entries: usize,
    pub(super) yaml_budget: YamlBudget,
}

impl<'a> Input<'a> {
    pub(super) fn new(root: &'a Path) -> Result<Self> {
        ensure!(
            checked_metadata(Path::new("."), root)?.is_some_and(|m| m.is_dir()),
            "{}: expected a directory",
            root.display()
        );
        Ok(Self {
            root,
            bytes: 0,
            entries: 0,
            yaml_budget: YamlBudget::default(),
        })
    }

    pub(super) fn parse_yaml(&mut self, text: &str) -> Result<ParsedYaml> {
        format::parse_yaml(text, &mut self.yaml_budget)
    }

    pub(super) fn list(&mut self, relative: &Path, extension: &str) -> Result<Vec<PathBuf>> {
        let Some(metadata) = checked_metadata(self.root, relative)? else {
            return Ok(Vec::new());
        };
        ensure!(
            metadata.is_dir(),
            "{}: expected a directory",
            relative.display()
        );
        let mut paths = Vec::new();
        for entry in fs::read_dir(self.root.join(relative))
            .with_context(|| format!("{}: cannot list directory", relative.display()))?
        {
            self.entries += 1;
            ensure!(
                self.entries <= ENTRY_LIMIT,
                "too many directory entries (limit {ENTRY_LIMIT})"
            );
            let entry = entry
                .with_context(|| format!("{}: cannot read directory entry", relative.display()))?;
            let name = entry.file_name();
            let path = relative.join(name);
            let kind = entry
                .file_type()
                .with_context(|| format!("{}: cannot read entry type", path.display()))?;
            ensure!(
                !kind.is_symlink(),
                "{}: symbolic links are unsupported",
                path.display()
            );
            if path.extension().is_some_and(|ext| ext == extension) {
                ensure!(
                    kind.is_file(),
                    "{}: expected a regular file",
                    path.display()
                );
                paths.push(path);
            }
        }
        paths.sort();
        Ok(paths)
    }

    pub(super) fn read_optional(&mut self, relative: &Path) -> Result<Option<String>> {
        checked_metadata(self.root, relative)?
            .map(|metadata| self.read_file(relative, &metadata))
            .transpose()
    }

    pub(super) fn read(&mut self, relative: &Path) -> Result<String> {
        self.read_optional(relative)?
            .with_context(|| format!("{}: missing input file", relative.display()))
    }

    fn read_file(&mut self, relative: &Path, metadata: &Metadata) -> Result<String> {
        let name = relative.display();
        ensure!(metadata.is_file(), "{name}: expected a regular file");
        let remaining = TOTAL_LIMIT - self.bytes;
        let limit = FILE_LIMIT.min(remaining);
        ensure!(
            metadata.len() <= limit as u64,
            "{name}: input exceeds the byte budget ({limit} remaining for this file)"
        );
        let mut bytes = Vec::new();
        File::open(self.root.join(relative))
            .with_context(|| format!("{name}: cannot open file"))?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("{name}: cannot read file"))?;
        ensure!(
            bytes.len() <= limit,
            "{name}: input exceeds the byte budget ({limit} remaining for this file)"
        );
        self.bytes += bytes.len();
        String::from_utf8(bytes).with_context(|| format!("{name}: expected UTF-8"))
    }
}

fn checked_metadata(base: &Path, relative: &Path) -> Result<Option<Metadata>> {
    ensure!(
        !relative.as_os_str().is_empty()
            && relative.components().all(|c| match c {
                Component::CurDir => true,
                Component::Normal(name) => name.to_str().is_some_and(|s| {
                    !s.contains(['\\', ':'])
                        && !s.chars().any(char::is_control)
                        && !(cfg!(windows) && s.ends_with([' ', '.']))
                }),
                _ => false,
            }),
        "{}: expected a scoped relative path",
        relative.display()
    );
    let mut full = base.to_owned();
    let mut metadata = None;
    for component in relative.components() {
        full.push(component);
        let current = match fs::symlink_metadata(&full) {
            Ok(current) => current,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("{}: cannot inspect path", relative.display()));
            }
        };
        ensure!(
            !current.is_symlink(),
            "{}: symbolic links are unsupported",
            relative.display()
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                current.file_attributes() & 0x400 == 0, // FILE_ATTRIBUTE_REPARSE_POINT
                "{}: reparse points are unsupported",
                relative.display()
            );
        }
        metadata = Some(current);
    }
    Ok(metadata)
}
