use std::{collections::HashMap, path::PathBuf, sync::Arc};

use fuzukue_proto::{
    DECK_PAGE_BYTES, MathMacro, SourceCardBlock, SourceCardBody, SourceCardBodyChunk, SourceCardDiagnostic,
    SourceCardIndex, SourceCardMissing, SourceCardResources, SourceCardsChange, SourceCardsDetailsChanged,
    SourceCardsIssueKind as Issue, SourceCardsList, SourceCardsPage, SourceCardsRows, SourceCardsSummary,
};

use super::PAGE_ROWS;
const MAX_INDEX_ROWS: usize = 1024;
const PREVIEW_ROWS: usize = 16;
const PREVIEW_BODIES: usize = 8;
const PAGE_PAYLOAD: usize = DECK_PAGE_BYTES - 16 * 1024
    - super::manuscript_macros::WIRE_BUDGET - super::resources::WIRE_BUDGET;

#[derive(PartialEq, Eq)]
pub(super) struct View {
    pub(super) units: Vec<Unit>,
    pub(super) missing: Vec<SourceCardMissing>,
    pub(super) blocked: Vec<SourceCardBlock>,
    pub(super) diagnostics: Vec<SourceCardDiagnostic>,
    pub(super) math_macros: Arc<[MathMacro]>,
    pub(super) resources: Arc<SourceCardResources>,
    pub(super) pending_count: usize,
    pub(super) initial_additions: bool,
    pub(super) source_revisions: HashMap<String, SourceRevision>,
    pub(super) repository: PathBuf,
}

#[derive(PartialEq, Eq)]
pub(super) struct SourceRevision {
    pub(super) bytes: usize,
    pub(super) hash: [u8; 32],
}

#[derive(PartialEq, Eq)]
pub(super) struct Unit {
    pub(super) index: Arc<SourceCardIndex>,
    pub(super) body: Arc<SourceCardBody>,
}

pub(super) struct Snapshot {
    pub(super) summary: SourceCardsSummary,
    pub(super) view: View,
    changes: Vec<SourceCardsChange>,
}

impl Snapshot {
    pub(super) fn advance(old: Option<&Self>, view: View) -> Option<Self> {
        if old.is_some_and(|old| old.view == view) {
            return None;
        }
        let (delta_from, changes, details_changed) = if let Some(old) = old {
            (
                Some(old.summary.generation),
                changes(&old.view.units, &view.units),
                SourceCardsDetailsChanged {
                    missing: old.view.missing != view.missing,
                    blocked: old.view.blocked != view.blocked,
                    diagnostics: old.view.diagnostics != view.diagnostics,
                },
            )
        } else {
            (None, Vec::new(), SourceCardsDetailsChanged::default())
        };
        let summary = SourceCardsSummary {
            // A reconnect must distinguish a fresh server snapshot from its old cache.
            generation: delta_from.map_or_else(|| rand::random_range(1..1_u64 << 52), |generation| generation + 1),
            units: view.units.len(),
            pending_count: view.pending_count,
            initial_additions: view.initial_additions,
            missing: view.missing.len(),
            blocked: view.blocked.len(),
            diagnostics: view.diagnostics.len(),
            delta_from,
            delta_count: changes.len(),
            details_changed,
            math_macros: Some(view.math_macros.clone()),
            resources: Some(view.resources.clone()),
        };
        Some(Self { summary, view, changes })
    }

    pub(super) fn page(&self, list: SourceCardsList, offset: usize, limit: usize) -> Result<SourceCardsPage, Issue> {
        let max_rows = match list {
            SourceCardsList::Index | SourceCardsList::Changes => MAX_INDEX_ROWS,
            _ => PAGE_ROWS,
        };
        let limit = limit.clamp(1, max_rows);
        let view = &self.view;
        let (rows, next) = match list {
            SourceCardsList::Index => page(view.units.iter().skip(offset).map(|unit| unit.index.clone()), offset, limit, SourceCardsRows::Index),
            SourceCardsList::Bodies => page(view.units.iter().skip(offset).map(|unit| unit.body.clone()), offset, limit, SourceCardsRows::Bodies),
            SourceCardsList::Missing => page(view.missing.iter().skip(offset).cloned(), offset, limit, SourceCardsRows::Missing),
            SourceCardsList::Blocked => page(view.blocked.iter().skip(offset).cloned(), offset, limit, SourceCardsRows::Blocked),
            SourceCardsList::Diagnostics => page(view.diagnostics.iter().skip(offset).cloned(), offset, limit, SourceCardsRows::Diagnostics),
            SourceCardsList::Changes => page(self.changes.iter().skip(offset).cloned(), offset, limit, SourceCardsRows::Changes),
            SourceCardsList::BodyChunk { unit, text_offset, span_offset } => {
                return self.body_chunk(unit, text_offset, span_offset, limit);
            }
        }.map_err(|()| Issue::TooLarge)?;
        Ok(SourceCardsPage { offset, next, rows })
    }

    pub(super) fn preview(&self, bookmark: Option<&fuzukue_proto::SourceCardsBookmark>) -> Result<SourceCardsPage, Issue> {
        let units = &self.view.units;
        let offset = bookmark.map_or(0, |bookmark| {
            units.iter().position(|unit| unit.index.key == bookmark.key)
                .unwrap_or_else(|| bookmark.item.min(units.len().saturating_sub(1)))
        });
        let mut page = self.page(SourceCardsList::Index, offset, PREVIEW_ROWS)?;
        let Some(index_bytes) = crate::bounded_json_len(&page, PAGE_PAYLOAD) else { return Ok(page) };
        let budget = PAGE_PAYLOAD.saturating_sub(index_bytes).min(64 * 1024);
        let bodies = units.iter().skip(offset).take(PREVIEW_BODIES).map(|unit| unit.body.clone());
        if let Ok((bodies, _)) = bounded_rows(bodies, offset, PREVIEW_BODIES, budget) {
            if let SourceCardsRows::Index(index) = page.rows {
                page.rows = SourceCardsRows::Preview { index, bodies };
            }
        }
        Ok(page)
    }

    fn body_chunk(&self, unit: usize, text_offset: usize, span_offset: usize, limit: usize) -> Result<SourceCardsPage, Issue> {
        let body = &self.view.units.get(unit).ok_or(Issue::InvalidRange)?.body;
        if !body.text.is_char_boundary(text_offset) || span_offset > body.spans.len() {
            return Err(Issue::InvalidRange);
        }
        // Even with six bytes of JSON escaping per input byte, this leaves
        // room for a bounded page of source spans.
        let end = body.text.floor_char_boundary((text_offset + 64 * 1024).min(body.text.len()));
        let text = &body.text[text_offset..end];
        let remaining = PAGE_PAYLOAD - 6 * text.len();
        let (spans, next_span) = bounded_rows(
            body.spans.iter().skip(span_offset).cloned(), span_offset, limit, remaining,
        ).map_err(|()| Issue::TooLarge)?;
        let rows = SourceCardsRows::BodyChunk(SourceCardBodyChunk {
            key: body.key.clone(), text_offset, text: text.to_owned(),
            next_text: (end < body.text.len()).then_some(end),
            span_offset, spans, next_span,
        });
        Ok(SourceCardsPage { offset: unit, next: None, rows })
    }
}

fn page<T: serde::Serialize>(
    rows: impl Iterator<Item = T>, offset: usize, limit: usize, pack: impl FnOnce(Vec<T>) -> SourceCardsRows,
) -> Result<(SourceCardsRows, Option<usize>), ()> {
    let (items, next) = bounded_rows(rows, offset, limit, PAGE_PAYLOAD)?;
    Ok((pack(items), next))
}

fn bounded_rows<T: serde::Serialize>(
    rows: impl Iterator<Item = T>, offset: usize, limit: usize, mut remaining: usize,
) -> Result<(Vec<T>, Option<usize>), ()> {
    let mut items = Vec::new();
    for row in rows {
        if items.len() == limit {
            let next = offset + items.len();
            return Ok((items, Some(next)));
        }
        let size = crate::bounded_json_len(&row, remaining.saturating_sub(1)).map(|size| size + 1);
        match size {
            Some(size) => remaining -= size,
            None if items.is_empty() => return Err(()),
            None => {
                let next = offset + items.len();
                return Ok((items, Some(next)));
            }
        }
        items.push(row);
    }
    Ok((items, None))
}

fn changes(old: &[Unit], new: &[Unit]) -> Vec<SourceCardsChange> {
    let old_by_key: HashMap<_, _> = old.iter().enumerate().map(|(pos, unit)| (unit.index.key.as_str(), pos)).collect();
    let mut retained = vec![false; old.len()];
    let old_positions: Vec<_> = new.iter().map(|unit| {
        let position = old_by_key.get(unit.index.key.as_str()).copied();
        if let Some(pos) = position {
            retained[pos] = true;
        }
        position
    }).collect();
    let anchors = ordered_anchors(&old_positions);
    let mut changes: Vec<_> = old.iter().zip(retained).filter(|(_, retained)| !retained)
        .map(|(unit, _)| SourceCardsChange::Remove { key: unit.index.key.clone() }).collect();

    let mut predecessor: Option<&str> = None;
    for (pos, unit) in new.iter().enumerate() {
        let previous = old_positions[pos].map(|pos| &old[pos]);
        if previous.is_none_or(|old| old.index != unit.index) {
            changes.push(SourceCardsChange::Put { unit: unit.index.clone() });
        }
        if !anchors[pos] {
            changes.push(SourceCardsChange::Place {
                key: unit.index.key.clone(), after: predecessor.map(str::to_owned),
            });
        }
        if previous.is_none_or(|old| old.index.content_hash != unit.index.content_hash) {
            let body = SourceCardsChange::Body { body: unit.body.clone() };
            if crate::bounded_json_len(&body, PAGE_PAYLOAD - 1).is_some() {
                changes.push(body);
            } else {
                changes.push(SourceCardsChange::BodyChanged { key: unit.index.key.clone() });
            }
        } else if previous.is_some_and(|old| old.index.revision != unit.index.revision) {
            changes.push(SourceCardsChange::BodyChanged { key: unit.index.key.clone() });
        }
        predecessor = Some(&unit.index.key);
    }
    changes
}

// The longest increasing subsequence of old positions gives the retained keys
// that can stay in place. Everything else can be inserted in new document order.
fn ordered_anchors(positions: &[Option<usize>]) -> Vec<bool> {
    let mut tails: Vec<(usize, usize)> = Vec::new();
    let mut predecessors = vec![None; positions.len()];
    for (index, &position) in positions.iter().enumerate() {
        let Some(position) = position else { continue };
        let len = tails.partition_point(|&(tail, _)| tail < position);
        if len > 0 {
            predecessors[index] = Some(tails[len - 1].1);
        }
        if len == tails.len() {
            tails.push((position, index));
        } else {
            tails[len] = (position, index);
        }
    }
    let mut keep = vec![false; positions.len()];
    let mut tail = tails.last().map(|&(_, index)| index);
    while let Some(index) = tail {
        keep[index] = true;
        tail = predecessors[index];
    }
    keep
}

#[cfg(test)]
mod tests {
    use fuzukue_proto::{SourceCardKind, SourceCardsChange::*};

    use super::*;

    fn unit(key: &str, text: &str) -> Unit {
        Unit {
            index: Arc::new(SourceCardIndex {
                key: key.into(), id: Some(key.into()), kind: SourceCardKind::Paragraph,
                section_path: Vec::new(), statuses: Vec::new(), entry_key: None,
                content_hash: text.into(), bytes: text.len(),
                revision: text.into(), first_span: None, extra_spans: Vec::new(), numbers: Default::default(),
            }),
            body: Arc::new(SourceCardBody { key: key.into(), text: text.into(), spans: Vec::new() }),
        }
    }

    #[test]
    fn changes_move_keys_and_send_only_changed_bodies() {
        let old = [unit("a", "a"), unit("b", "b"), unit("c", "c"), unit("d", "d"), unit("e", "e")];
        let new = [unit("c", "c"), unit("d", "revised"), unit("f", "new"), unit("a", "a"), unit("b", "b")];
        let delta = changes(&old, &new);
        let mut order = vec!["a", "b", "c", "d", "e"];
        let mut bodies = Vec::new();
        for op in &delta {
            match op {
                Remove { key } => order.retain(|item| *item != key),
                Place { key, after } => {
                    order.retain(|item| *item != key);
                    let pos = after.as_ref().map_or(0, |after| order.iter().position(|item| item == after).unwrap() + 1);
                    order.insert(pos, key);
                }
                Body { body } => bodies.push(body.key.as_str()),
                Put { .. } => {}
                _ => panic!("{op:?}"),
            }
        }
        assert_eq!(order, ["c", "d", "f", "a", "b"]);
        assert_eq!(bodies, ["d", "f"]);
    }

    #[test]
    fn numbering_changes_only_send_an_index_update() {
        let old = [unit("a", r"\ref{thm:a}")];
        let mut new = [unit("a", r"\ref{thm:a}")];
        Arc::make_mut(&mut new[0].index).numbers.push((0, "2.1".into()));
        let updates = changes(&old, &new);
        assert_eq!(updates, [Put { unit: new[0].index.clone() }]);
        let json = serde_json::to_string(&updates).unwrap();
        assert_eq!(serde_json::from_str::<Vec<SourceCardsChange>>(&json).unwrap(), updates);
    }

    #[test]
    fn an_oversized_body_can_be_read_in_utf8_chunks() {
        let text = "a\u{03bb}".repeat(PAGE_PAYLOAD / 2);
        let snapshot = Snapshot::advance(None, View {
            units: vec![unit("large", &text)], missing: vec![], blocked: vec![], diagnostics: vec![], pending_count: 1,
            initial_additions: false,
            source_revisions: HashMap::new(), repository: PathBuf::new(),
            math_macros: Arc::default(),
            resources: Arc::default(),
        }).unwrap();
        assert_eq!(snapshot.page(SourceCardsList::Bodies, 0, 1), Err(Issue::TooLarge));
        let mut reconstructed = String::new();
        let mut offset = 0;
        loop {
            let page = snapshot.page(SourceCardsList::BodyChunk {
                unit: 0, text_offset: offset, span_offset: 0,
            }, 0, 1).unwrap();
            let SourceCardsRows::BodyChunk(chunk) = page.rows else { panic!("expected body chunk") };
            assert_eq!(chunk.text_offset, offset);
            reconstructed.push_str(&chunk.text);
            let Some(next) = chunk.next_text else { break };
            offset = next;
        }
        assert_eq!(reconstructed, text);
        assert_eq!(snapshot.page(SourceCardsList::BodyChunk {
            unit: 0, text_offset: 2, span_offset: 0,
        }, 0, 1), Err(Issue::InvalidRange));
    }

    #[test]
    fn page_stops_at_byte_budget_and_reports_an_oversized_row() {
        let rows = [unit("a", &"a".repeat(PAGE_PAYLOAD / 2)), unit("b", &"b".repeat(PAGE_PAYLOAD / 2))];
        let (first, next) = page(rows.iter().map(|unit| unit.body.clone()), 0, PAGE_ROWS, SourceCardsRows::Bodies).unwrap();
        assert!(matches!(first, SourceCardsRows::Bodies(bodies) if bodies.len() == 1));
        assert_eq!(next, Some(1));
        let large = unit("c", &"x".repeat(PAGE_PAYLOAD));
        assert!(page(std::iter::once(large.body), 0, PAGE_ROWS, SourceCardsRows::Bodies).is_err());
    }
}
