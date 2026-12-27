//! File names worth watching after an incomplete import. A hint is not an
//! input revision and never grants permission to import or edit a path.
use super::{input_extension, listing_extension, project_component, Project, Value};
use std::collections::BTreeSet;

// A paper can move from writing/topic to papers/topic. Keep the entire
// remainder of the name, never matching an unrelated file by basename.
pub(in super::super) fn moved_topic(base: &str, name: &str) -> Option<String> {
    let (old, tail) = name.split_once('/')?;
    if !project_component(old) || old.eq_ignore_ascii_case("reference") {
        return None;
    }
    let (topic, _) = tail.split_once('/')?;
    let mut parts = base.split('/');
    let root = parts.next()?;
    (parts.next()? == topic).then(|| format!("{root}/{tail}"))
}

fn dependency(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "tex" | "inc" | "bib" | "sty" | "def" | "cls" | "png" | "jpg" | "jpeg" | "pdf"
    ) || listing_extension(&ext)
}

#[derive(Default)]
pub(in super::super) struct Waiting {
    pub(in super::super) paths: BTreeSet<String>,
    bytes: usize,
}

impl Waiting {
    pub(in super::super) fn from_map(project: &Project, entry: &str, map: &Value) -> Self {
        let mut out = Self::default();
        let values = |key: &str| {
            map[key]
                .as_array()
                .into_iter()
                .flatten()
                .take(512)
                .filter_map(Value::as_str)
        };
        if map.get("awaiting_inputs").is_some() {
            for key in values("awaiting_inputs") {
                out.insert(key);
            }
            return out;
        }
        // Older maps only kept the literal spelling of absent includes
        // and pending figures. Recover simple names without opening TeX.
        let entry = map["parent"].as_str().unwrap_or(entry);
        if entry.len() > 4096 || !entry.split('/').all(project_component) {
            return out;
        }
        let base = entry.rsplit_once('/').map_or("", |(dir, _)| dir);
        for raw in values("missing_inputs") {
            let name = raw.trim().trim_start_matches("./");
            if name.len() > 4096 || !name.split('/').all(project_component) {
                continue;
            }
            let ext = input_extension(name);
            let file = if name.to_ascii_lowercase().ends_with(ext) {
                name.to_owned()
            } else {
                format!("{name}{ext}")
            };
            out.insert(&file);
            if !base.is_empty() {
                out.insert(&format!("{base}/{file}"));
                if let Some(path) = moved_topic(base, &file) {
                    out.insert(&path);
                }
            }
        }
        for name in values("missing_bibliographies") {
            out.insert(name);
        }
        let search = super::super::media::Search::new(project, entry, "");
        for raw in values("pending").filter(|s| s.len() <= 4096) {
            if let Some((_, choices)) = search.choices(raw) {
                for name in choices {
                    out.insert(&name);
                }
            } else if let Some(tail) = raw.strip_prefix(r"\lstinputlisting") {
                let tail = super::super::syntax::option(tail).map_or(tail, |(_, s)| s);
                if let Some((name, "")) = super::group(tail) {
                    let name = name.trim_start_matches("./");
                    if name
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| listing_extension(&ext.to_ascii_lowercase()))
                    {
                        if !base.is_empty() {
                            out.insert(&format!("{base}/{name}"));
                        }
                        out.insert(name);
                    }
                }
            }
        }
        out
    }

    pub(in super::super) fn insert(&mut self, name: &str) {
        if self.paths.len() < 512
            && name.len() <= 4096
            && self.bytes + name.len() <= 128 * 1024
            && dependency(name)
            && !name.contains(['{', '}', '#', '%'])
            && name.split('/').all(|part| {
                project_component(part) && !part.eq_ignore_ascii_case("Fuzukue-backups")
            })
            && !name
                .split('/')
                .next()
                .unwrap()
                .eq_ignore_ascii_case("reference")
            && self.paths.insert(name.to_owned())
        {
            self.bytes += name.len();
        }
    }

    pub(in super::super) fn absent(&mut self, project: &Project, name: &str) {
        if self.paths.contains(name) || self.paths.len() >= 512 || self.bytes >= 128 * 1024 {
            return;
        }
        if project.attachment(name).is_err_and(|e| {
            e.downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
        }) {
            self.insert(name);
        }
    }

    pub(super) fn extend(&mut self, other: Self) {
        for name in other.paths {
            self.insert(&name);
        }
    }
}
