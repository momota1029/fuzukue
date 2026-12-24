//! Readers can share a composed edition, but never each other's canvas
//! baseline or list of downloaded outlines. Keep the heavy process alive
//! only while at least one connection has the book open.
mod archive;
use crate::store;
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{layout::Composer, Files, PreviewSite, View};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

#[derive(Eq, Hash, PartialEq, Clone)]
struct Edition {
    file: String,
    source: String,
    inputs: String,
}

#[derive(Default)]
struct Book {
    composer: Composer,
    last_reader: Weak<()>,
    recorder: archive::Recorder,
    state: Status,
}

#[derive(Default)]
enum Status {
    #[default]
    New,
    Archived(Replay),
    Live,
}

// Hold these inputs only for readers of a reopened book. A cache miss
// must not mix in a changed file even if the client is now offline.
struct Replay {
    revision: u64,
    info: String,
    source: String,
    inputs: Files,
}

// The header also contains process-specific timings and counters for
// incremental layout. The editor only needs a stable document geometry,
// logical slide index and set of source insertion sites.
fn same_book(a: &str, b: &str) -> bool {
    fn header(s: &str) -> Option<serde_json::Value> {
        let mut info: serde_json::Value = serde_json::from_str(s).ok()?;
        let fields = info.as_object_mut()?;
        for name in [
            "compile",
            "execute",
            "layout",
            "reused",
            "paragraphs",
            "columns",
        ] {
            fields.remove(name);
        }
        Some(info)
    }
    a == b || matches!((header(a),header(b)), (Some(left), Some(right)) if left == right)
}

impl Book {
    fn activate(&mut self, key: &Edition, page: usize) -> Result<Option<View>> {
        let Status::Archived(replay) = std::mem::replace(&mut self.state, Status::Live) else {
            return Ok(None);
        };
        self.last_reader = Weak::new();
        let result = self
            .composer
            .view(&key.file, &replay.source, &replay.inputs, page, None);
        let view = match result {
            Ok(view) if view.revision == replay.revision && same_book(&view.info, &replay.info) => {
                view
            }
            other => {
                // A failed restart must invalidate the old canvas baseline.
                self.composer = Composer::default();
                other?;
                anyhow::bail!("preview changed while restoring the book")
            }
        };
        Ok(Some(view))
    }
}

type Shared = Arc<Mutex<Book>>;

#[derive(Clone, Default)]
pub struct Library {
    live: Arc<Mutex<HashMap<Edition, Weak<Mutex<Book>>>>>,
    archive: archive::Archive,
}

#[derive(Default)]
pub struct Reader {
    id: Arc<()>,
    open: Option<(Edition, Shared)>,
    accepted: Option<u64>,
}

impl Reader {
    fn select(&mut self, library: &Library, edition: Edition) {
        if self
            .open
            .as_ref()
            .is_some_and(|(current, _)| *current == edition)
        {
            return;
        }
        self.accepted = None;
        // Hold this lock only while moving references. A build or an
        // export should never make unrelated manuscripts wait.
        let mut live = library.live.lock().unwrap();
        live.retain(|_, book| book.strong_count() > 0);
        let book = if let Some(found) = live.get(&edition).and_then(Weak::upgrade) {
            found
        } else {
            // Keep the incremental session on a normal single-writer edit.
            // If anyone else still reads the previous edition, start a new
            // one and let them continue scrolling the frozen old pages.
            let previous = self.open.as_ref().and_then(|(key, old)| {
                if key.file == edition.file && Arc::strong_count(old) == 1 {
                    live.remove(key);
                    let mut book = old.lock().unwrap();
                    if matches!(book.state, Status::Archived(_)) {
                        return None;
                    }
                    book.recorder = Default::default();
                    Some(old.clone())
                } else {
                    None
                }
            });
            let book = previous.unwrap_or_default();
            live.insert(edition.clone(), Arc::downgrade(&book));
            book
        };
        drop(live);
        self.open = Some((edition, book));
    }

    pub fn export<T>(
        &mut self,
        library: &Library,
        file: &str,
        base: &str,
        inputs: &str,
        run: impl FnOnce(&mut Composer) -> Result<T>,
    ) -> Result<T> {
        self.select(
            library,
            Edition {
                file: file.into(),
                source: base.into(),
                inputs: inputs.into(),
            },
        );
        let (key, open) = self.open.as_ref().unwrap();
        let mut book = open.lock().unwrap();
        book.activate(key, 0)?;
        run(&mut book.composer)
    }

    pub fn place(
        &self,
        revision: u64,
        run: impl FnOnce(&mut Composer) -> Result<View>,
    ) -> Result<View> {
        ensure!(self.accepted == Some(revision), "outdated slide preview");
        let (key, open) = self.open.as_ref().context("missing preview")?;
        let mut book = open.lock().unwrap();
        book.activate(key, 0)?;
        run(&mut book.composer)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn view(
        &mut self,
        library: &Library,
        file: &str,
        base: &str,
        source: &str,
        inputs: &Files,
        page: usize,
        previous: Option<u64>,
    ) -> Result<View> {
        self.select(
            library,
            Edition {
                file: file.into(),
                source: base.into(),
                inputs: store::key(inputs)?,
            },
        );
        self.accepted = None;
        let (key, open) = self.open.as_ref().unwrap();
        let mut book = open.lock().unwrap();
        let id = Arc::downgrade(&self.id);
        if !matches!(book.state, Status::Live) {
            if let Some(mut view) = library.archive.read(key, page, 0, true) {
                if let Status::Archived(replay) = &book.state {
                    view.revision = replay.revision;
                } else {
                    let (composer, revision) = Composer::deferred();
                    view.revision = revision;
                    book.composer = composer;
                    book.state = Status::Archived(Replay {
                        revision,
                        info: view.info.clone(),
                        source: source.to_owned(),
                        inputs: inputs.clone(),
                    });
                }
                self.accepted = Some(view.revision);
                return Ok(view);
            }
        }
        let previous = previous.filter(|_| book.last_reader.ptr_eq(&id));
        book.last_reader = Weak::new();
        let view = match book.activate(key, page)? {
            Some(view) => view,
            None => book.composer.view(file, source, inputs, page, previous)?,
        };
        library.archive.save(&mut book.recorder, key, &view);
        book.last_reader = id;
        self.accepted = Some(view.revision);
        Ok(view)
    }

    /// As with page(), a locator belongs to the reader's accepted snapshot.
    /// Some(None) means the book is valid but has no mapped content.
    pub fn locate(
        &self,
        library: &Library,
        file: &str,
        base: &str,
        revision: u64,
        offset: usize,
    ) -> Result<Option<Option<PreviewSite>>> {
        let Some((key, open)) = &self.open else {
            return Ok(None);
        };
        if self.accepted != Some(revision) || key.file != file || key.source != base {
            return Ok(None);
        }
        let mut book = open.lock().unwrap();
        if let Status::Archived(replay) = &book.state {
            if replay.revision != revision {
                return Ok(None);
            }
            if let Some(site) = library.archive.locate(key, offset) {
                return Ok(Some(Some(site)));
            }
            // The target is outside the pages retained by the cache.
            // Restore exactly this edition, preserving per-reader outline delivery.
            if let Some(view) = book.activate(key, 0)? {
                library.archive.save(&mut book.recorder, key, &view);
            }
        }
        if !book.composer.has_view(file, base, revision) {
            return Ok(None);
        }
        book.composer.locate_current(revision, offset).map(Some)
    }

    pub fn page(
        &self,
        library: &Library,
        file: &str,
        base: &str,
        revision: u64,
        page: usize,
        previous: Option<u64>,
    ) -> Result<Option<View>> {
        let Some((key, open)) = &self.open else {
            return Ok(None);
        };
        if self.accepted != Some(revision) || key.file != file || key.source != base {
            return Ok(None);
        }
        let mut book = open.lock().unwrap();
        if let Status::Archived(replay) = &book.state {
            if replay.revision != revision {
                return Ok(None);
            }
            if let Some(view) = library.archive.read(key, page, revision, false) {
                return Ok(Some(view));
            }
            if let Some(mut view) = book.activate(key, page)? {
                library.archive.save(&mut book.recorder, key, &view);
                view.info.clear();
                book.last_reader = Arc::downgrade(&self.id);
                return Ok(Some(view));
            }
        }
        if !book.composer.has_view(file, base, revision) {
            return Ok(None);
        }
        let id = Arc::downgrade(&self.id);
        let reset = !book.last_reader.ptr_eq(&id);
        book.last_reader = Weak::new();
        let page = book
            .composer
            .read_current(revision, page, previous, reset)?;
        library.archive.save(&mut book.recorder, key, &page);
        book.last_reader = id;
        Ok(Some(page))
    }
}
