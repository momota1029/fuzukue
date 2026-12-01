//! Recover parked IDs when a literal TeX label gives a unique correspondence.

use std::{collections::{BTreeMap, HashMap, HashSet}, path::Path};

use tojihimo::{
    ContentHash, Heading, PermanentId, UnitKind,
    tex::ScanOptions,
    v3::{self, BlockReason, ConfirmedMap, CurrentView, EntryKind, Patch, PatchEntry, UnitRecord},
};

fn record_labels(unit: &UnitRecord) -> impl Iterator<Item = &str> {
    unit.heading.iter().flat_map(|heading| heading.labels.iter().map(String::as_str))
        .chain(unit.annotations.get("tojihimo.tex.theorem_labels")
            .and_then(serde_json::Value::as_array).into_iter().flatten()
            .filter_map(serde_json::Value::as_str))
}

fn heading_role(heading: Option<&Heading>) -> Option<(tojihimo::HeadingLevel, bool)> {
    heading.map(|heading| (heading.level, heading.starred))
}

pub(super) fn refresh(
    map: &ConfirmedMap, saved: &Patch, current: &CurrentView, root: &Path, options: &ScanOptions,
) -> Option<CurrentView> {
    let patch = &current.patch;
    if !patch.entries.values().any(|entry| !entry.blocks.is_empty()) {
        return None;
    }

    let mut prior_labels = HashMap::<_, HashSet<_>>::new();
    for unit in map.units.iter().chain(saved.entries.values().flat_map(|entry| &entry.after))
        .chain(patch.entries.values().flat_map(|entry| &entry.blocks).flat_map(|block| &block.retained))
    {
        for label in record_labels(unit) {
            prior_labels.entry(label).or_default().insert(&unit.id);
        }
    }
    let mut live_labels = HashMap::<_, Vec<_>>::new();
    for (position, unit) in current.snapshot.units.iter().enumerate() {
        for label in unit.heading.iter().flat_map(|heading| heading.labels.iter().map(String::as_str))
            .chain(unit.theorem_labels()).chain(unit.figure_labels())
        {
            live_labels.entry(label).or_default().push(position);
        }
    }

    let mut seed = patch.clone();
    let mut recovered = HashMap::new();
    let mut additions = Vec::new();
    for (key, entry) in &patch.entries {
        if entry.kind != EntryKind::Blocked || !entry.after.is_empty() || !entry.merged_into.is_empty() {
            continue;
        }
        let mut remaining = entry.clone();
        for block in &mut remaining.blocks {
            if block.reason != BlockReason::Unresolved || block.observed.is_empty()
                || block.observed_details.len() != block.observed.len()
            {
                continue;
            }
            let mut observed_indices = HashMap::new();
            for (index, details) in block.observed_details.iter().enumerate() {
                observed_indices.insert(details.position, index);
            }
            let mut changed = false;
            block.retained.retain(|unit| {
                if !matches!(unit.kind, UnitKind::Heading | UnitKind::Theorem)
                    || patch.decisions.contains_key(&unit.id)
                    || patch.decisions.values().any(|decision| decision.output_id == unit.id)
                {
                    return true;
                }
                let mut labels = record_labels(unit);
                let Some(label) = labels.next() else { return true };
                if labels.next().is_some() || prior_labels[label].len() != 1 {
                    return true;
                }
                let Some(&[position]) = live_labels.get(label).map(Vec::as_slice) else { return true };
                let Some(&index) = observed_indices.get(&position) else { return true };
                let live = &current.snapshot.units[position];
                if live.id.is_some() || live.is_damaged() || live.kind != unit.kind
                    || heading_role(live.heading.as_ref()) != heading_role(unit.heading.as_ref())
                {
                    return true;
                }

                let mut unit = unit.clone();
                let observed = &block.observed[index];
                let details = &block.observed_details[index];
                unit.content_hash = ContentHash::of_fragments(observed.fragments.iter().map(|part| part.text.as_str()));
                unit.fragments.clone_from(&observed.fragments);
                unit.heading.clone_from(&details.heading);
                unit.frame.clone_from(&details.frame);
                unit.nested_blocks.clone_from(&details.nested_blocks);
                let (before, kept): (Vec<_>, Vec<_>) =
                    remaining.before.drain(..).partition(|before| before.id == unit.id);
                remaining.before = kept;
                let kind = if before.is_empty() { EntryKind::Add } else { EntryKind::Change };
                recovered.insert(position, unit.id.clone());
                seed.target_positions.insert(unit.id.clone(), position);
                additions.push((unit.id.clone(), PatchEntry {
                    kind, before, after: vec![unit], after_anchor: None,
                    merged_into: BTreeMap::new(), blocks: Vec::new(),
                }));
                changed = true;
                false
            });
            if changed {
                // The next scan rebuilds this evidence from the retained IDs.
                block.observed.clear();
                block.observed_details.clear();
                block.candidates.clear();
            }
        }
        if remaining == *entry {
            continue;
        }
        seed.entries.remove(key);
        remaining.blocks.retain(|block| !block.retained.is_empty());
        if let Some(key) = remaining.ids().first() {
            seed.entries.insert((*key).clone(), remaining);
        }
    }
    if recovered.is_empty() {
        return None;
    }
    seed.entries.extend(additions);
    seed.target_order.extend(recovered.values().cloned());
    seed.target_order.sort_by_key(|id| seed.target_positions[id]);
    let mut predecessor = None;
    let anchors: HashMap<_, _> = seed.target_order.iter().map(|id| {
        let anchor = (id, predecessor);
        predecessor = Some(id);
        anchor
    }).collect();
    for entry in seed.entries.values_mut() {
        entry.after_anchor = entry.after.first().and_then(|unit| anchors[&unit.id]).cloned();
    }
    if parked_ids(&seed).is_empty() {
        seed.retained_order.clear();
    }

    // Let Tojihimo reconstruct the view and the patch from the adjusted matching
    // baseline. Publish only if the re-scan preserves the other identities and
    // decisions and reads the same source.
    let repaired = v3::current_with_options(map, &seed, root, options).ok()?;
    if repaired.snapshot.sources.len() != current.snapshot.sources.len()
        || !repaired.snapshot.sources.iter().zip(&current.snapshot.sources).all(|(new, old)| {
            new.path == old.path && new.original_text == old.original_text
        })
        || repaired.snapshot.traversal != current.snapshot.traversal
        || repaired.units.len() != current.units.len()
        || repaired.patch.decisions != patch.decisions
        || !current.units.iter().zip(&repaired.units).enumerate().all(|(position, (old, new))| {
            old.id.as_ref().or_else(|| recovered.get(&position)).is_none_or(|id| new.id.as_ref() == Some(id))
        })
        || !parked_ids(&seed).is_subset(&parked_ids(&repaired.patch))
    {
        return None;
    }
    Some(repaired)
}

fn parked_ids(patch: &Patch) -> HashSet<&PermanentId> {
    patch.entries.values().flat_map(|entry| &entry.blocks)
        .flat_map(|block| &block.retained).map(|unit| &unit.id).collect()
}
