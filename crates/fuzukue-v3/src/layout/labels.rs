//! Original TeX spellings are export metadata, independent of the page
//! coordinates that are invalidated by the first edit to the manuscript.
use crate::{leaf, stamp, SOURCE_MAP_BYTES};
use serde::{de::SeqAccess, de::Visitor, Deserialize, Deserializer};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct TexNames {
    pub labels: Vec<(String, String)>,
    pub aliases: Vec<(String, String)>,
}

#[derive(Deserialize, Default)]
struct Project {
    #[serde(default)]
    label_aliases: BTreeMap<String, String>,
    #[serde(default)]
    label_points: Vec<String>,
}

fn safe(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 200
        && !key.starts_with("yu:")
        && key != "-"
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":-._/=".contains(&b))
}

#[derive(Deserialize)]
struct Map {
    format: String,
    version: u32,
    hash: String,
    draft: Draft,
    #[serde(default)]
    project: Project,
    #[serde(deserialize_with = "read_items")]
    items: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct Draft {
    path: String,
    revision: String,
    source: Option<String>,
}

#[derive(Deserialize)]
struct Anchor {
    target: Option<String>,
    label: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    target: Option<String>,
    label: Option<String>,
    #[serde(default)]
    equations: Vec<Anchor>,
}

fn read_items<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<(String, String)>, D::Error> {
    struct Items;
    impl<'de> Visitor<'de> for Items {
        type Value = Vec<(String, String)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of mapped manuscript items")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut pairs = Vec::new();
            while let Some(item) = seq.next_element::<Item>()? {
                let head = Anchor {
                    target: item.target,
                    label: item.label,
                };
                for anchor in std::iter::once(head).chain(item.equations) {
                    if let (Some(target), Some(label)) = (anchor.target, anchor.label) {
                        if !target.is_empty()
                            && target.len() <= 96
                            && target
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                            && safe(&label)
                        {
                            pairs.push((target, label));
                        }
                    }
                }
            }
            Ok(pairs)
        }
    }
    input.deserialize_seq(Items)
}

/// Read a versioned sibling map. Before an edit the current revision is
/// sufficient. Afterwards the saved migration baseline must be intact.
/// The renderer checks the live label set and rejects ambiguous pairs.
pub fn tex_names(map: &[u8], file: &str, revision: &str) -> TexNames {
    if map.len() > SOURCE_MAP_BYTES {
        return TexNames::default();
    }
    let Ok(map) = serde_json::from_slice::<Map>(map) else {
        return TexNames::default();
    };
    let draft = map.draft;
    if map.format != "yumark-tex-map"
        || map.version != 1
        || map.hash != "sha256"
        || leaf(&draft.path) != leaf(file)
        || !file.ends_with(".yu")
        || draft.revision.len() != 64
        || !draft.revision.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return TexNames::default();
    }
    match draft.source {
        Some(source) if stamp(&source) == draft.revision => {}
        None if draft.revision == revision => {}
        _ => return TexNames::default(),
    }
    let mut labels = map.items;
    // std::mark::print::anchor and algorithm put these handles in a
    // private namespace. Only restore points declared in this map.
    for point in map.project.label_points.into_iter().filter(|p| safe(p)) {
        labels.push((format!("point-{point}"), point));
    }
    let aliases = map
        .project
        .label_aliases
        .into_iter()
        .filter(|(alias, primary)| safe(alias) && safe(primary))
        .collect();
    TexNames { labels, aliases }
}

pub fn tex_labels(map: &[u8], file: &str, revision: &str) -> Vec<(String, String)> {
    tex_names(map, file, revision).labels
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn map() -> Value {
        json!({
            "format":"yumark-tex-map", "version":1, "hash":"sha256",
            "draft":{"path":"papers/論文.yu","source":"original","revision":stamp("original")},
            "items":[
                {"target":"sec_a","label":"ch:01","original":"Not a label"},
                {"kind":"align","equations":[
                    {"target":"eq_x","label":"eq:a.b-2"},
                    {"target":"eq_y","label":"x}\\input{p"},
                    {"target":"eq_z","label":"yu:00"}
                ]},
                {"target":"invalid-key","label":"thm:test"},
                {"target":"caption"},
                {"label":"only"}
            ]
        })
    }

    #[test]
    fn labels_survive_local_edits_without_reading_old_positions() {
        let mut m = map();
        let read = |m: &Value, rev: &str| {
            tex_labels(&serde_json::to_vec(m).unwrap(), "論文.yu", &stamp(rev))
        };
        let expected = vec![
            ("sec_a".into(), "ch:01".into()),
            ("eq_x".into(), "eq:a.b-2".into()),
        ];
        assert_eq!(read(&m, "original"), expected);
        assert_eq!(read(&m, "edited"), expected);
        m["draft"]["source"] = json!("damaged");
        assert!(read(&m, "edited").is_empty());
        m["draft"].as_object_mut().unwrap().remove("source");
        assert!(read(&m, "edited").is_empty());
        assert_eq!(read(&m, "original"), expected);
    }

    #[test]
    fn keeps_only_explicit_safe_point_names_and_aliases() {
        let mut m = map();
        m["project"] = json!({
            "label_points":["ch/one:p=5","bad!"],
            "label_aliases": {"sec:also":"ch:01", "broken]":"ch:01", "bad":"a%"}
        });
        let names = tex_names(m.to_string().as_bytes(), "論文.yu", &stamp("edited"));
        assert_eq!(names.labels.len(), 3);
        assert!(names
            .labels
            .contains(&("point-ch/one:p=5".into(), "ch/one:p=5".into())));
        assert_eq!(names.aliases, [("sec:also".into(), "ch:01".into())]);
    }

    #[test]
    fn unsupported_or_unrelated_maps_never_block_export() {
        let mut m = map();
        assert!(tex_labels(m.to_string().as_bytes(), "other.yu", &stamp("original")).is_empty());
        m["version"] = json!(2);
        assert!(tex_labels(m.to_string().as_bytes(), "論文.yu", &stamp("original")).is_empty());
        assert!(tex_labels(b"{", "論文.yu", &stamp("original")).is_empty());
    }
}
