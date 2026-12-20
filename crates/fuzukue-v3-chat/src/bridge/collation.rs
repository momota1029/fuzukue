//! Project existing identities onto an unreviewed section. Never scan a
//! filename from an import, run TeX, or create or confirm a Kyogo revision.
use anyhow::{bail, ensure, Context, Result};
use kyogo::{
    correspondence::{ArtifactKind, Correspondence, UnitKey},
    migration::V3State,
    ObjectId, Record, Store, StoreLimits,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) fn link(root: &Path, path: &str, source: &str, map: &mut Value) -> Result<()> {
    let store = Store::new(root);
    let inventory = store.verify_with_limits(StoreLimits::default())?;
    if inventory.events().is_empty() {
        return Ok(());
    }
    // Replay validates the typed group revisions and every imported map
    // against its patch. Retain only current heads from this inventory.
    let history = Correspondence::new(&store).replay()?;
    let mut matches = Matches::default();
    for (id, event) in inventory.events() {
        let heads = inventory.heads(&event.target);
        if heads.len() != 1 || !heads.contains(id) {
            continue;
        }
        if let Some(artifact) = event.target.strip_prefix("migration/tojihimo/") {
            let body = *event.bodies.first().context("Missing tracking base")?;
            let state = tracking_base(&store, body)?;
            // A pending split, merge or replacement has no single new identity.
            if state.patch.in_flight.is_some() || !state.patch.unkeyed.is_empty() {
                continue;
            }
            let pending: BTreeSet<_> = state.patch.entries.values().flat_map(|e| e.ids()).collect();
            for unit in state.map.units {
                if pending.contains(&unit.id) {
                    continue;
                }
                let [fragment] = unit.fragments.as_slice() else {
                    continue;
                };
                if fragment.source_path == path {
                    matches.add(source, &fragment.text, artifact, unit.id.as_str());
                }
            }
        } else if event.target.starts_with("group/") {
            let head = &history.get(id).context("Missing Kyogo group")?.revision;
            if head.retired {
                continue;
            }
            for side in head.sides.values().filter(|s| s.kind == ArtifactKind::Tex) {
                for member in side.members.values() {
                    matches
                        .groups
                        .entry(member.unit.clone())
                        .or_default()
                        .insert(head.group_id.clone());
                }
            }
        }
    }
    matches.attach(map, source)
}

#[derive(Default)]
struct Matches {
    // Two different source identities claiming a single span are ambiguous.
    spans: BTreeMap<(usize, usize), Option<UnitKey>>,
    groups: BTreeMap<UnitKey, BTreeSet<String>>,
}

impl Matches {
    fn add(&mut self, source: &str, text: &str, artifact: &str, unit: &str) {
        if text.trim().is_empty() {
            return;
        }
        let Some(start) = source.find(text) else {
            return;
        };
        let end = start + text.len();
        // Searching from both ends also detects overlapping matches. Do not
        // recover an old paragraph as a substring of a changed line.
        if source.rfind(text) != Some(start)
            || !source[..start]
                .rsplit('\n')
                .next()
                .unwrap()
                .trim()
                .is_empty()
            || !source[end..].split('\n').next().unwrap().trim().is_empty()
        {
            return;
        }
        self.spans
            .entry((start, end))
            .and_modify(|slot| *slot = None)
            .or_insert_with(|| {
                Some(UnitKey {
                    artifact: artifact.into(),
                    unit: unit.into(),
                })
            });
    }

    fn attach(&self, map: &mut Value, source: &str) -> Result<()> {
        // Discard overlapping candidates (e.g. multiple tracking bases with
        // different paragraph boundaries). The remaining intervals are
        // disjoint, so each item can seek directly to its first intersection.
        let mut until = 0;
        let mut candidates = self.spans.iter().peekable();
        let mut spans = Vec::new();
        while let Some((&(lo, hi), key)) = candidates.next() {
            let overlaps =
                lo < until || candidates.peek().is_some_and(|((start, _), _)| *start < hi);
            until = until.max(hi);
            if let Some(key) = key.as_ref().filter(|_| !overlaps) {
                spans.push((lo, hi, key));
            }
        }
        let items = map["items"]
            .as_array_mut()
            .context("Missing source ranges")?;
        for item in items {
            let start = usize::try_from(item["start"].as_u64().context("Missing range start")?)?;
            let end = usize::try_from(item["end"].as_u64().context("Missing range end")?)?;
            ensure!(source.get(start..end).is_some(), "Invalid TeX byte range");
            let mut units = vec![];
            let first = spans.partition_point(|&(_, hi, _)| hi <= start);
            for &(lo, hi, key) in &spans[first..] {
                if lo >= end || start == end {
                    break;
                }
                let groups = self.groups.get(key).cloned().unwrap_or_default();
                units.push(json!({
                    "start":lo, "end":hi, "artifact":key.artifact, "unit":key.unit, "groups":groups
                }));
            }
            if !units.is_empty() {
                item["tojihimo"] = Value::Array(units);
            }
        }
        Ok(())
    }
}

// migration::read_v3 re-verifies the whole store on every call. Use the
// validated manifest addresses from one replay for all artifacts instead.
fn tracking_base(store: &Store, body: ObjectId) -> Result<V3State> {
    #[derive(Deserialize)]
    struct Manifest {
        map: ObjectId,
        patch: ObjectId,
    }
    fn read<T: DeserializeOwned>(store: &Store, id: ObjectId) -> Result<T> {
        let Record::Blob(data) = store.read(id)? else {
            bail!("Expected Kyogo blob")
        };
        Ok(serde_json::from_str(&data.0)?)
    }
    let Record::Body(body) = store.read(body)? else {
        bail!("Expected Kyogo tracking base")
    };
    ensure!(
        body.fields.get("schema").is_some_and(|v| v == "1"),
        "Unsupported tracking schema"
    );
    let id = body
        .fields
        .get("payload")
        .context("Missing Kyogo payload")?
        .parse()?;
    let manifest: Manifest = read(store, id)?;
    Ok(V3State {
        map: read(store, manifest.map)?,
        patch: read(store, manifest.patch)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_store_leaves_the_workspace_and_mapping_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let mut map = json!({"items":[{"start":0, "end":3}]});
        let old = map.clone();
        link(root.path(), "a.tex", "abc", &mut map).unwrap();
        assert_eq!(map, old);
        assert!(!root.path().join(".kyogo").exists());
    }

    #[test]
    fn only_unambiguous_whole_lines_match() {
        let mut m = Matches::default();
        let s = "old title\nrepeat\nrepeat\naba\naba\naba\nshared\n";
        for (i, text) in [
            "old", "repeat", "missing", "aba\naba", "shared", "shared", "",
        ]
        .iter()
        .enumerate()
        {
            m.add(s, text, "a", &format!("p{i}"));
        }
        let mut map = json!({"items":[{"start":0,"end":s.len()}]});
        m.attach(&mut map, s).unwrap();
        assert!(map["items"][0].get("tojihimo").is_none());
    }

    #[test]
    fn overlapping_tracking_bases_do_not_guess_an_identity() {
        let mut m = Matches::default();
        let s = "first\nsecond\nthird";
        m.add(s, "first\nsecond", "a", "p1");
        m.add(s, "second", "b", "p2");
        m.add(s, "third", "b", "p3");
        let mut map = json!({"items":[{"start":0,"end":s.len()}]});
        m.attach(&mut map, s).unwrap();
        assert_eq!(
            map["items"][0]["tojihimo"],
            json!([{"artifact":"b","unit":"p3","start":13,"end":18,"groups":[]}])
        );
    }

    #[test]
    fn original_ids_survive_splitting_without_transferring_review() {
        let mut m = Matches::default();
        let source = "題\n本\n文\n次";
        m.add(source, "本\n文", "ja", "p1");
        m.groups.insert(
            UnitKey {
                artifact: "ja".into(),
                unit: "p1".into(),
            },
            BTreeSet::from(["g".into()]),
        );
        m.groups.insert(
            UnitKey {
                artifact: "en".into(),
                unit: "p1".into(),
            },
            BTreeSet::from(["other".into()]),
        );
        let mut map = json!({"items":[{"start":0,"end":4},{"start":4,"end":8},{"start":8,"end":11},{"start":11,"end":15}]});
        m.attach(&mut map, source).unwrap();
        let items = map["items"].as_array().unwrap();
        for item in [&items[1], &items[2]] {
            assert_eq!(
                item["tojihimo"],
                json!([{"start":4, "end":11, "artifact":"ja","unit":"p1", "groups":["g"]}])
            );
        }
        assert!(items[0].get("tojihimo").is_none());
        assert!(items[3].get("tojihimo").is_none());
    }
}
