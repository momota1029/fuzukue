//! Pin an earlier import before conversion. Use the entry's sibling names
//! only, including when a manuscript has moved together with its sources.
use super::{Outputs, Project};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{leaf, stamp, MigrationBase, MANUSCRIPT_BYTES, SOURCE_MAP_BYTES};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Deserialize)]
struct Record {
    format: String,
    version: u32,
    hash: String,
    offsets: String,
    draft: Draft,
    origin: Origin,
    project: Option<Manifest>,
}
#[derive(Deserialize)]
struct Draft {
    path: String,
    revision: String,
    source: String,
}
#[derive(Deserialize)]
struct Origin {
    path: String,
    revision: String,
}
#[derive(Deserialize)]
struct Manifest {
    entry: String,
    inputs: BTreeMap<String, String>,
    #[serde(default)]
    media_outputs: Vec<String>,
    #[serde(default)]
    bibliography: bool,
}

pub(super) fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                super::super::plain(&meta) && meta.is_file() && meta.len() <= limit as u64,
                "再移行先のファイル形式またはサイズを確認してください"
            );
            Ok(Some(fs::read(path)?))
        }
    }
}
impl Project {
    pub fn migration_base(&self, entry: &str) -> Result<Option<MigrationBase>> {
        Ok(self.previous_migration(entry)?.0)
    }

    pub(super) fn previous_migration(
        &self,
        entry: &str,
    ) -> Result<(Option<MigrationBase>, Vec<String>)> {
        let names = Outputs::new(entry, "")?;
        let dir = self.resolve(entry.rsplit_once('/').map_or("", |p| p.0))?;
        let name = leaf(&names.draft);
        let sidecar = format!("{name}.map.json");
        let source = read(&dir.join(name), MANUSCRIPT_BYTES)?;
        let map = read(&dir.join(&sidecar), SOURCE_MAP_BYTES)?;
        if source.is_none() && map.is_none() {
            return Ok((None, Vec::new()));
        }
        let source = source.context("対応表に対応する .yu がありません")?;
        let map = map.context("同名の .yu に対応表がないため上書きできません")?;
        let record: Record = serde_json::from_slice(&map).context("以前の対応表を読めません")?;
        let origin = record
            .project
            .as_ref()
            .map_or(&record.origin.path, |p| &p.entry);
        // A user may have selected a different project root since import.
        // Accept the pair only if both names in the old map were siblings.
        let old = Outputs::new(origin, "")?;
        let digest = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        ensure!(
            record.format == "yumark-tex-map"
                && record.version == 1
                && record.hash == "sha256"
                && record.offsets == "utf8-bytes"
                && leaf(origin) == leaf(entry)
                && record.draft.path == old.draft
                && record.draft.revision == stamp(&record.draft.source)
                && digest(&record.origin.revision)
                && record.project.as_ref().is_none_or(|p| {
                    record.origin.path == old.snapshot
                        && p.inputs.get(&p.entry).is_some_and(|d| digest(d))
                }),
            "この TeX から移行した原稿ではないため上書きできません"
        );
        let revision = stamp(&source);
        let edited = revision != record.draft.revision;
        let mut files = BTreeMap::from([(name.to_owned(), revision), (sidecar, stamp(map))]);
        let mut figures = Vec::new();
        if let Some(old) = record.project {
            figures = old.media_outputs;
            for (path, used) in [
                (leaf(&names.snapshot), true),
                (names.bibliography.as_str(), old.bibliography),
            ] {
                if used {
                    if let Some(bytes) = read(&dir.join(path), SOURCE_MAP_BYTES)? {
                        files.insert(path.to_string(), stamp(bytes));
                    }
                }
            }
        }
        Ok((Some(MigrationBase { files, edited }), figures))
    }
}
