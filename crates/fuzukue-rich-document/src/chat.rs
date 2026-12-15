//! Read-only diagrams embedded in chat replies.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::{lines, Document, Element, Part};

pub enum ReplyPart<'a> {
    Markdown(&'a str),
    Raw(&'a str),
    Diagram(Diagram),
}

#[derive(Clone)]
pub struct Diagram {
    pub range: std::ops::Range<usize>,
    pub title: Option<String>,
    pub labels: Vec<String>,
    pub edges: Vec<(usize, usize)>,
    pub layers: Vec<Vec<usize>>,
}

/// Split a reply into Markdown, literal source, and complete diagrams.
pub fn reply_parts(reply: &str) -> Vec<ReplyPart<'_>> {
    if !reply.contains("<f") && !reply.contains("</f") {
        return vec![ReplyPart::Markdown(reply)];
    }
    let mut document = Document::parse(reply);
    // A streaming chunk may end before the namespace separator arrives.
    if let Some(last) = reply.split_inclusive('\n').last() {
        let tag = last.trim();
        let partial = !last.ends_with('\n')
            && (tag.starts_with("<f") && "<fuzukue:".starts_with(tag)
                || tag.starts_with("</f") && "</fuzukue:".starts_with(tag));
        let start = reply.len() - last.len();
        if partial
            && lines(reply).last().is_some_and(|line| line.active)
            && !document.opaque_ranges.iter().any(|range| range.end > start)
        {
            document.opaque_ranges.push(start..reply.len());
        }
    }
    document
        .parts(0..reply.len(), &document.elements)
        .into_iter()
        .map(|part| match part {
            Part::Markdown(range) => ReplyPart::Markdown(&reply[range]),
            Part::Opaque(range) => ReplyPart::Raw(&reply[range]),
            Part::Element(element) => Diagram::parse(&document, element, reply)
                .map(ReplyPart::Diagram)
                .unwrap_or_else(|| ReplyPart::Raw(element.raw(reply))),
        })
        .collect()
}

impl Diagram {
    fn parse(document: &Document, element: &Element, reply: &str) -> Option<Self> {
        if element.name != "mechanism" || !has_attributes(element, &["id", "title"]) {
            return None;
        }
        if document
            .parts(element.content_range.clone(), &element.children)
            .into_iter()
            .any(|part| match part {
                Part::Markdown(range) => !reply[range].trim().is_empty(),
                Part::Opaque(_) => true,
                Part::Element(child) => {
                    !child.children.is_empty() || !child.content(reply).trim().is_empty()
                }
            })
        {
            return None;
        }
        let mut ids = BTreeSet::new();
        let mut nodes = BTreeMap::new();
        let mut labels = Vec::new();
        let mut edge_elements = Vec::new();
        for child in &element.children {
            let id = child.id();
            if let Some(id) = id {
                if id.trim().is_empty() || !ids.insert(id) {
                    return None;
                }
            }
            match child.name.as_str() {
                "node" if has_attributes(child, &["id", "label"]) => {
                    let id = id?;
                    nodes.insert(id, labels.len());
                    labels.push(
                        child
                            .attributes
                            .get("label")
                            .cloned()
                            .unwrap_or_else(|| id.to_owned()),
                    );
                }
                "edge" if has_attributes(child, &["id", "from", "to"]) => edge_elements.push(child),
                _ => return None,
            }
        }
        if labels.is_empty() {
            return None;
        }
        let edges: Vec<_> = edge_elements
            .into_iter()
            .map(|edge| {
                let from = *nodes.get(edge.attributes.get("from")?.as_str())?;
                let to = *nodes.get(edge.attributes.get("to")?.as_str())?;
                (from != to).then_some((from, to))
            })
            .collect::<Option<_>>()?;
        let layers = layout(labels.len(), &edges);
        Some(Self {
            range: element.range.clone(),
            title: element.attributes.get("title").cloned(),
            labels,
            edges,
            layers,
        })
    }
}

fn has_attributes(element: &Element, allowed: &[&str]) -> bool {
    element
        .attributes
        .keys()
        .all(|name| allowed.contains(&name.as_str()))
}

/// Assign each node after its predecessors. Break a directed cycle at the
/// first remaining node in source order, keeping its backward edge for display.
fn layout(count: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut successors = vec![Vec::new(); count];
    let mut incoming = vec![0; count];
    for &(from, to) in edges {
        successors[from].push(to);
        incoming[to] += 1;
    }
    let mut pending: BTreeSet<_> = (0..count).collect();
    let mut ready: VecDeque<_> = (0..count).filter(|&node| incoming[node] == 0).collect();
    let mut depths = vec![0; count];
    let mut layers = Vec::<Vec<_>>::new();
    while let Some(node) = ready.pop_front().or_else(|| pending.first().copied()) {
        pending.remove(&node);
        let depth = depths[node];
        layers.resize_with(layers.len().max(depth + 1), Vec::new);
        layers[depth].push(node);
        for &next in &successors[node] {
            if pending.contains(&next) {
                depths[next] = depths[next].max(depth + 1);
                incoming[next] -= 1;
                if incoming[next] == 0 {
                    ready.push_back(next);
                }
            }
        }
    }
    layers
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAPH: &str = r#"<fuzukue:mechanism title="処理 &amp; 結果">
<fuzukue:node id="finish" label="結果"/>
<fuzukue:node id="left" label="集計"/>
<fuzukue:node id="right" label="検証"/>
<fuzukue:node id="start" label="入力"/>
<fuzukue:edge from="start" to="left"/>
<fuzukue:edge from="start" to="right"/>
<fuzukue:edge from="left" to="finish"/>
<fuzukue:edge from="right" to="finish"/>
</fuzukue:mechanism>"#;

    #[test]
    fn places_complete_diagram_between_markdown_parts() {
        let reply = format!("**処理の流れ**\n\n{GRAPH}\n\n続き。");
        let parts = reply_parts(&reply);
        let [ReplyPart::Markdown(before), ReplyPart::Diagram(diagram), ReplyPart::Markdown(after)] =
            parts.as_slice()
        else {
            panic!("expected Markdown, a diagram, and Markdown");
        };
        assert_eq!(*before, "**処理の流れ**\n\n");
        assert_eq!(*after, "\n続き。");
        assert_eq!(diagram.title.as_deref(), Some("処理 & 結果"));
        assert_eq!(diagram.labels, ["結果", "集計", "検証", "入力"]);
        assert_eq!(diagram.layers, [vec![3], vec![1, 2], vec![0]]);
    }

    #[test]
    fn every_streamed_prefix_remains_source_until_the_close_is_complete() {
        for (end, _) in GRAPH.char_indices().skip(2) {
            let prefix = &GRAPH[..end];
            assert!(
                matches!(reply_parts(prefix).as_slice(), [ReplyPart::Raw(raw)] if *raw == prefix),
                "unexpected rendering for {prefix:?}"
            );
        }
        assert!(matches!(
            reply_parts(GRAPH).as_slice(),
            [ReplyPart::Diagram(_)]
        ));
    }

    #[test]
    fn preserves_invalid_diagrams_and_code_examples() {
        for invalid in [
            GRAPH.replace("to=\"finish\"", "to=\"unknown\""),
            GRAPH.replace("to=\"finish\"", "to=\"left\""),
            GRAPH.replace("id=\"right\"", "id=\"left\""),
            GRAPH.replace("id=\"right\"", "id=\"right\" x=\"1\""),
            GRAPH.replace(
                "<fuzukue:node id=\"left\" label=\"集計\"/>",
                "Unexpected body",
            ),
            GRAPH.replace("label=\"集計\"", "label=\"an unescaped &\""),
            "<fuzukue:mechanism/>".to_owned(),
        ] {
            assert!(
                matches!(reply_parts(&invalid).as_slice(), [ReplyPart::Raw(raw)] if *raw == invalid),
                "unexpected rendering for {invalid:?}"
            );
        }
        let fenced = format!("~~~~xml\n{GRAPH}\n~~~~");
        assert!(
            matches!(reply_parts(&fenced).as_slice(), [ReplyPart::Markdown(text)] if *text == fenced)
        );
    }

    #[test]
    fn permits_reuse_of_node_ids_in_separate_diagrams() {
        let reply = format!("{GRAPH}\n{GRAPH}");
        assert!(matches!(
            reply_parts(&reply).as_slice(),
            [ReplyPart::Diagram(_), ReplyPart::Diagram(_)]
        ));
    }

    #[test]
    fn lays_out_wide_layers_and_keeps_cyclic_edges() {
        let fan_out: Vec<_> = (1..64).map(|node| (0, node)).collect();
        assert_eq!(layout(64, &fan_out), [vec![0], (1..64).collect()]);
        assert_eq!(
            layout(4, &[(0, 1), (1, 2), (2, 0)]),
            [vec![3, 0], vec![1], vec![2]]
        );
    }
}
