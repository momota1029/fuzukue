//! Keep a small collection of already requested sheets after the last
//! reader disconnects. Never retain a renderer, database or source file.
use super::{Edition, PreviewSite, View};
use serde::{de::IgnoredAny, Deserialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

const LIMIT: usize = 64 << 20;
const PAGES: usize = 512;

// Outlines are deltas on the wire. Cache only the paths actually needed
// on this sheet, even if some were originally sent with a different one.
#[derive(Default)]
pub(super) struct Recorder {
    info: Arc<str>,
    paths: HashMap<u32, Arc<str>>,
    bytes: usize,
}

#[derive(Deserialize)]
struct Content {
    pages: Vec<Vec<Item>>,
    #[serde(default)]
    map: Option<Sources>,
}

#[derive(Deserialize)]
struct Sources {
    file: String,
    entries: Vec<Origin>,
}
#[derive(Deserialize)]
struct Origin {
    file: Option<String>,
    source: std::ops::Range<usize>,
    placement: PreviewSite,
    kind: String,
}
struct Span {
    source: std::ops::Range<usize>,
    site: PreviewSite,
    embedding: bool,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Item {
    Glyph(u32, IgnoredAny, IgnoredAny, IgnoredAny, IgnoredAny),
    Other(IgnoredAny),
}

struct Sheet {
    key: Edition,
    info: Arc<str>,
    page: usize,
    count: usize,
    frame: Vec<u8>,
    spans: Box<[Span]>,
    paths: Vec<(u32, Arc<str>)>,
    bytes: usize,
}

impl Recorder {
    fn record(&mut self, key: &Edition, view: &View) -> Option<Sheet> {
        if !view.info.is_empty() && &*self.info != view.info {
            self.info = Arc::from(&*view.info);
        }
        for item in view.frame.get("paths")?.as_array()? {
            let id = u32::try_from(item.get(0)?.as_u64()?).ok()?;
            let path = item.get(1)?.as_str()?;
            if self.paths.get(&id).is_some_and(|s| &**s == path) {
                continue;
            }
            self.bytes += path.len() + 64;
            // A pathological alphabet must not grow every live book indefinitely.
            if self.bytes > LIMIT / 4 {
                self.paths.clear();
                self.bytes = 0;
                return None;
            }
            self.paths.insert(id, Arc::from(path));
        }
        if self.info.is_empty() || view.frame.get("patch")? != false {
            return None;
        }
        let content: Content = serde_json::from_str(view.frame.get("view")?.as_str()?).ok()?;
        if content.pages.len() != 1 {
            return None;
        }
        let mut seen = HashSet::new();
        let mut paths = vec![];
        let frame = serde_json::to_vec(&view.frame).ok()?;
        let mut bytes = frame.len() + self.info.len() + key.file.len() + 512;
        for item in content.pages.into_iter().flatten() {
            if let Item::Glyph(id, ..) = item {
                if seen.insert(id) {
                    let path = self.paths.get(&id)?;
                    bytes += path.len() + 64;
                    paths.push((id, path.clone()));
                }
            }
        }
        // Keep a bounded index of entry-file spans. In particular, do not
        // interpret a byte offset into a child module as a hit in the root.
        let spans = content
            .map
            .into_iter()
            .flat_map(|map| {
                map.entries.into_iter().filter_map(move |entry| {
                    (entry.file.as_deref().unwrap_or(&map.file) == fuzukue_v3::leaf(&key.file)
                        && !entry.source.is_empty()
                        && entry.placement.page == view.page
                        && entry.placement.valid(view.count))
                    .then_some(Span {
                        source: entry.source,
                        site: entry.placement,
                        embedding: entry.kind == "embedding",
                    })
                })
            })
            .collect::<Box<[_]>>();
        bytes += std::mem::size_of_val(&*spans);
        (bytes <= LIMIT).then(|| Sheet {
            key: key.clone(),
            info: self.info.clone(),
            page: view.page,
            count: view.count,
            frame,
            spans,
            paths,
            bytes,
        })
    }
}

#[derive(Default)]
struct Recent {
    sheets: VecDeque<Arc<Sheet>>,
    bytes: usize,
}

impl Recent {
    fn insert(&mut self, sheet: Sheet, limit: usize) {
        if sheet.bytes > limit {
            return;
        }
        if let Some(i) = self
            .sheets
            .iter()
            .position(|v| v.key == sheet.key && v.page == sheet.page)
        {
            self.bytes -= self.sheets.remove(i).unwrap().bytes;
        }
        while self.sheets.len() >= PAGES || self.bytes + sheet.bytes > limit {
            self.bytes -= self.sheets.pop_front().unwrap().bytes;
        }
        self.bytes += sheet.bytes;
        self.sheets.push_back(Arc::new(sheet));
    }

    fn take_copy(&mut self, key: &Edition, page: usize) -> Option<Arc<Sheet>> {
        let i = self
            .sheets
            .iter()
            .rposition(|v| v.key == *key && page.min(v.count - 1) == v.page)?;
        let sheet = self.sheets.remove(i)?;
        self.sheets.push_back(sheet.clone());
        Some(sheet)
    }
}

#[derive(Clone, Default)]
pub(super) struct Archive(Arc<Mutex<Recent>>);

impl Archive {
    pub(super) fn locate(&self, key: &Edition, offset: usize) -> Option<PreviewSite> {
        let sheets: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .sheets
            .iter()
            .filter(|s| s.key == *key)
            .cloned()
            .collect();
        let complete = sheets.len() == sheets.first()?.count;
        // Match the compositor's nearest, then shortest rule. An enclosing
        // block alone is not proof of the right page in a partial cache.
        sheets
            .iter()
            .flat_map(|s| s.spans.iter())
            .filter(|span| complete || (!span.embedding && span.source.contains(&offset)))
            .min_by_key(|span| {
                let closest = offset.clamp(span.source.start, span.source.end - 1);
                (offset.abs_diff(closest), span.source.len(), span.site.page)
            })
            .map(|span| span.site)
    }

    pub(super) fn save(&self, recorder: &mut Recorder, key: &Edition, view: &View) {
        if let Some(sheet) = recorder.record(key, view) {
            self.0.lock().unwrap().insert(sheet, LIMIT);
        }
    }

    pub(super) fn read(
        &self,
        key: &Edition,
        page: usize,
        revision: u64,
        header: bool,
    ) -> Option<View> {
        // Deserialize and assemble the reply outside the shared lock.
        let sheet = self.0.lock().unwrap().take_copy(key, page)?;
        let mut frame: Value = serde_json::from_slice(&sheet.frame).ok()?;
        frame["paths"] = Value::Array(
            sheet
                .paths
                .iter()
                .map(|(key, path)| serde_json::json!([key, &**path]))
                .collect(),
        );
        Some(View {
            revision,
            page: sheet.page,
            count: sheet.count,
            cached: true,
            frame,
            info: if header {
                sheet.info.to_string()
            } else {
                String::new()
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Library, Reader, Status};
    use fuzukue_v3::Files;
    use serde_json::json;

    fn key() -> Edition {
        Edition {
            file: "demo.yu".into(),
            source: fuzukue_v3::stamp("hello"),
            inputs: crate::store::key(&Files::new()).unwrap(),
        }
    }

    fn frame(page: usize) -> View {
        let paths = if page == 0 {
            json!([[12, "path"], [13, "other"]])
        } else {
            json!([])
        };
        let data = json!({"first":page,"pages":[[[12,0,0,0,0],[-1,0,0,2,3,0]]]});
        View {
            revision: 12,
            page,
            count: 3,
            cached: true,
            info: if page == 0 {
                "header".into()
            } else {
                String::new()
            },
            frame: json!({"view":data.to_string(),"paths":paths,"patch":false}),
        }
    }

    #[test]
    fn navigate_reopened_pages_without_a_compositor_or_child_file_hits() {
        let library = Library::default();
        let mut recorder = Recorder::default();
        let k = key();
        for n in 0..3 {
            let mut view = frame(n);
            let rect = json!({"page":n,"left":8,"right":12,"top":26,"bottom":37});
            let mut content: Value =
                serde_json::from_str(view.frame["view"].as_str().unwrap()).unwrap();
            content["map"] = json!({"file":"demo.yu","entries":[
                {"source":{"start":2,"end":3},"placement":rect,"file":"child.yu","kind":"literal"},
                {"source":{"start":0,"end":5},"placement":rect,"kind":"embedding"},
                {"source":{"start":2*n,"end":2*n+2},"placement":rect,"kind":"literal"}
            ]});
            view.frame["view"] = Value::String(content.to_string());
            library.archive.save(&mut recorder, &k, &view);
            if n == 0 {
                assert!(library.archive.locate(&k, 2).is_none());
            }
        }
        let mut reader = Reader::default();
        let view = reader
            .view(
                &library,
                &k.file,
                &k.source,
                "hello",
                &Files::new(),
                0,
                None,
            )
            .unwrap();
        let loc =
            |base: &str, rev, offset| reader.locate(&library, &k.file, base, rev, offset).unwrap();
        assert!(loc("old", view.revision, 2).is_none());
        assert!(loc(&k.source, view.revision + 1, 2).is_none());
        assert_eq!(loc(&k.source, view.revision, 2).flatten().unwrap().page, 1);
        assert_eq!(loc(&k.source, view.revision, 6).flatten().unwrap().page, 2);
        assert!(
            reader
                .page(&library, &k.file, &k.source, view.revision, 1, None)
                .unwrap()
                .unwrap()
                .cached
        );
    }

    #[test]
    fn a_disconnected_book_reopens_without_starting_a_composer() {
        // This test never has a working manuscript or a typesetter.
        let library = Library::default();
        let mut recorder = Recorder::default();
        let k = key();
        for n in 0..2 {
            library.archive.save(&mut recorder, &k, &frame(n));
        }
        drop(recorder);
        let mut previous = 0;
        for _ in 0..2 {
            let mut reader = Reader::default();
            let v = reader
                .view(
                    &library,
                    &k.file,
                    &k.source,
                    "hello",
                    &Files::new(),
                    1,
                    None,
                )
                .unwrap();
            assert!(v.revision > previous);
            previous = v.revision;
            assert_eq!(v.info, "header");
            assert_eq!(v.frame["paths"], json!([[12, "path"]]));
            let page = reader
                .page(&library, &k.file, &k.source, v.revision, 0, None)
                .unwrap()
                .unwrap();
            assert!(page.info.is_empty());
            assert_eq!(page.frame["paths"], json!([[12, "path"]]));
            assert!(matches!(
                reader.open.as_ref().unwrap().1.lock().unwrap().state,
                Status::Archived(_)
            ));
            assert!(reader
                .page(&library, &k.file, "other", v.revision, 0, None)
                .unwrap()
                .is_none());
        }
        let other = Edition {
            inputs: "changed".into(),
            ..k.clone()
        };
        assert!(library.archive.read(&other, 1, 1, true).is_none());
        let mut patch = frame(2);
        patch.frame["patch"] = true.into();
        library.archive.save(&mut Recorder::default(), &k, &patch);
        assert!(library.archive.read(&k, 2, 1, true).is_none());
    }

    #[test]
    fn the_budget_evicts_old_pages_and_never_keeps_incomplete_outlines() {
        let k = key();
        let mut r = Recorder::default();
        let mut missing = frame(0);
        missing.frame["paths"] = json!([]);
        assert!(r.record(&k, &missing).is_none());
        let mut recent = Recent::default();
        let first = r.record(&k, &frame(0)).unwrap();
        let limit = first.bytes;
        recent.insert(first, limit);
        recent.insert(r.record(&k, &frame(1)).unwrap(), limit);
        assert!(recent.take_copy(&k, 0).is_none());
        assert!(recent.take_copy(&k, 1).is_some());
        recent.insert(r.record(&k, &frame(2)).unwrap(), 1);
        assert!(recent.take_copy(&k, 2).is_none());
        assert!(recent.bytes <= limit);
    }
}
