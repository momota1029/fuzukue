//! Use the Literature graph's reference grammar. Only explicit mappings
//! select corpora, and local prerequisites must still resolve locally.
use super::{passages::local_workspace, Root};
use anyhow::{ensure, Context, Result};
use fuzukue_cards::literature::{index::split_reference, Harness};
use std::collections::HashMap;

pub(in crate::research_harness::native::method) fn external<'a>(
    field: &str,
    target: &'a str,
) -> Option<(&'a str, &'a str)> {
    if matches!(field, "references" | "evidence") {
        split_reference(target)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct Corpora(HashMap<String, Harness>);

impl Corpora {
    pub(super) fn contains(
        &mut self,
        root: &Root,
        config: &toml::Table,
        namespace: &str,
        key: &str,
    ) -> Result<Option<bool>> {
        use super::super::reader::paths::local;
        let Some(mapping) = config.get("literature_harnesses") else {
            return Ok(None);
        };
        let Some(entry) = mapping
            .as_table()
            .context("invalid literature_harnesses")?
            .get(namespace)
        else {
            return Ok(None);
        };
        if !self.0.contains_key(namespace) {
            let workspace = local_workspace(root);
            let relative = entry
                .as_str()
                .context("expected a relative Literature directory")?;
            let path = local(workspace, &root.path, relative)?;
            ensure!(
                path.is_dir() && !root.path.starts_with(&path),
                "invalid Literature directory"
            );
            local(workspace, &path, "harness.toml")?;
            self.0.insert(namespace.to_owned(), Harness::load(&path)?);
        }
        let corpus = &self.0[namespace];
        Ok(Some(
            corpus.claims.contains_key(key)
                || corpus.sources.contains_key(key)
                || corpus.records.contains_key(key)
                || corpus.searches.contains_key(key),
        ))
    }
}
