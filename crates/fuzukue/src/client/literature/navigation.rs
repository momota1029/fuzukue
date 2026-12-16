use super::*;

#[derive(Deserialize)]
pub(super) struct Descriptor {
    pub id: String,
    pub title: String,
}

#[derive(Deserialize)]
pub(super) struct Facet {
    pub label: String,
    pub values: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Sidecar<T> {
    id: String,
    generation: String,
    #[serde(flatten)]
    pub data: T,
}

impl<T: serde::de::DeserializeOwned> Sidecar<T> {
    pub(super) fn parse(text: &str, id: &str, generation: &str) -> Result<T> {
        let sidecar: Self = serde_json::from_str(text)?;
        ensure!(
            sidecar.id == id && sidecar.generation == generation,
            "Mismatched literature navigation"
        );
        Ok(sidecar.data)
    }
}

#[derive(Deserialize)]
pub(super) struct Map {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub regions: Vec<Region>,
    pub region_of: String,
}

#[derive(Deserialize)]
pub(super) struct Node {
    pub id: String,
    pub label: String,
    pub xy: Option<[f32; 2]>,
    pub sub: String,
    pub desc: String,
    pub region: String,
}

#[derive(Deserialize)]
pub(super) struct Edge {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub basis: String,
    pub label: String,
    pub status: String,
    pub claims: Vec<String>,
    pub evidence: Vec<String>,
    pub maps: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Region {
    pub id: String,
    pub label: String,
    pub xy: Option<[f32; 2]>,
    pub size: Option<[f32; 2]>,
    pub maps: Vec<String>,
    pub jump: String,
}

#[derive(Deserialize)]
pub(super) struct Route {
    pub sections: Vec<Section>,
}

impl Route {
    pub(super) fn ordered_sections(&self, selected: &HashSet<usize>) -> Vec<Section> {
        self.sections
            .iter()
            .enumerate()
            .filter(|(i, _)| selected.contains(i))
            .map(|(_, section)| section.clone())
            .collect()
    }
}

#[derive(Clone, Deserialize)]
pub(super) struct Section {
    pub id: String,
    pub title: String,
    pub lead: String,
    pub diagram: String,
    pub claims: Vec<String>,
    pub after: String,
}

impl Location {
    pub(super) fn navigation(
        &self,
        generation: &str,
        route: bool,
        index: usize,
    ) -> DocumentLocator {
        let kind = if route { "routes" } else { "maps" };
        self.at(&format!(
            "{}.literature-{generation}/{kind}-{index}.json",
            self.project
        ))
    }
}

pub(super) async fn load<T: serde::de::DeserializeOwned>(
    address: SocketAddr,
    locator: DocumentLocator,
    id: &str,
    generation: &str,
) -> Result<T> {
    let file = resolve(address, locator).await?;
    let data = file.read_bounded_text(address, DETAIL_LIMIT).await?;
    Sidecar::parse(&data.text, id, generation)
}

pub(super) fn matches_tags(entry: &Entry, filters: &[(usize, usize)]) -> bool {
    filters
        .iter()
        .all(|&(facet, value)| entry.tags.contains(&[facet, value]))
}

impl Map {
    pub(super) fn edges_for<'a>(&'a self, node: Option<&'a str>) -> impl Iterator<Item = &'a Edge> {
        self.edges
            .iter()
            .filter(move |edge| node.is_none_or(|node| edge.from == node || edge.to == node))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literature_tags_intersect_and_node_links_are_explicit() {
        let entry: Entry = serde_json::from_str(
            r#"{"id":"r","kind":"record",
            "title":"Record", "tags":[[0,1],[1,2]]}"#,
        )
        .unwrap();
        assert!(matches_tags(&entry, &[(0, 1), (1, 2)]));
        assert!(!matches_tags(&entry, &[(0, 1), (1, 1)]));
        let map: Map = serde_json::from_str(
            r#"{"nodes":[],"regions":[],"region_of":"",
            "edges":[{"id":"x","from":"a","to":"b","type":"","basis":"r",
            "label":"Record","status":"unconfirmed","claims":[],"evidence":[],"maps":[]} ]}"#,
        )
        .unwrap();
        assert_eq!(map.edges_for(Some("a")).count(), 1);
        assert_eq!(map.edges_for(Some("other")).count(), 0);
        assert!(map
            .edges_for(Some("a"))
            .all(|edge| edge.evidence.is_empty()));
    }

    #[test]
    fn literature_route_preserves_authored_section_order() {
        let section = |id: &str| Section {
            id: id.into(),
            title: String::new(),
            lead: String::new(),
            diagram: String::new(),
            claims: Vec::new(),
            after: String::new(),
        };
        let route = Route {
            sections: vec![section("z"), section("skip"), section("a")],
        };
        let ordered = route.ordered_sections(&HashSet::from([2, 0]));
        assert_eq!(
            ordered.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["z", "a"]
        );
    }

    #[test]
    fn literature_navigation_validates_identity_and_generation() {
        let text = r#"{"id":"r","generation":"g","sections":[]}"#;
        assert!(Sidecar::<Route>::parse(text, "r", "g").is_ok());
        assert!(Sidecar::<Route>::parse(text, "r", "old").is_err());
        assert!(Sidecar::<Route>::parse(text, "other", "g").is_err());
        assert!(Sidecar::<Map>::parse(text, "r", "g").is_err());
    }
}
