//! Device-local activity, independent of server tab order and conversations.
//! A visit owns a random ticket. Delayed position updates can neither recreate
//! a dismissed row nor overwrite a subsequent visit from another window.
use super::{client_state_dir, Client, Context, Resource, SocketAddr, Task};
use crate::{document_content::DocumentFile, tabs::Tab};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const PER_LIST: usize = 12;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Offset {
    x: f32,
    y: f32,
}

impl From<gpui_kit::Point<gpui_kit::Pixels>> for Offset {
    fn from(value: gpui_kit::Point<gpui_kit::Pixels>) -> Self {
        Self {
            x: value.x.into(),
            y: value.y.into(),
        }
    }
}

impl Offset {
    pub fn point(self) -> gpui_kit::Point<gpui_kit::Pixels> {
        use gpui_kit::{point, px};
        point(px(self.x.clamp(-1e8, 0.)), px(self.y.clamp(-1e8, 0.)))
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pdf {
    page: usize,
    x: f32,
    y: f32,
    zoom: Option<f32>,
    fit_page: bool,
}

impl From<gpui_pdf::ReadingPosition> for Pdf {
    fn from(p: gpui_pdf::ReadingPosition) -> Self {
        Self {
            page: p.page,
            x: p.x,
            y: p.y,
            zoom: p.zoom,
            fit_page: p.fit_page,
        }
    }
}

impl Pdf {
    pub fn position(self) -> gpui_pdf::ReadingPosition {
        gpui_pdf::ReadingPosition {
            page: self.page.min(1_000_000),
            x: self.x.clamp(0., 1.),
            y: self.y.clamp(-1., 1.),
            zoom: self.zoom,
            fit_page: self.fit_page,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "view", rename_all = "snake_case")]
pub(crate) enum Spot {
    Text {
        caret: usize,
        offset: Offset,
        // Display only. The exact UTF-8 caret is authoritative on a matching edition.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    Manuscript {
        caret: usize,
        offset: Offset,
        projection: String,
    },
    Body {
        offset: Offset,
    },
    Pdf {
        anchor: Pdf,
    },
    Reader {
        study: Option<DocumentFile>,
        anchor: Option<Pdf>,
        note: Option<u64>,
        slide: Option<(u64, usize)>,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub version: String,
    pub spot: Spot,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub resource: Resource,
    pub writing: bool,
    pub visited: i64,
    ticket: u64,
    pub(super) place: Option<Place>,
}

fn path(profile: &Path, address: SocketAddr) -> PathBuf {
    let endpoint = Sha256::digest(address.to_string());
    profile
        .join("research-desk")
        .join(format!("recent-{endpoint:x}.json"))
}

fn read(path: &Path) -> anyhow::Result<Vec<Entry>> {
    match fs::read(path) {
        Ok(bytes) => {
            let items: Vec<Entry> = serde_json::from_slice(&bytes)?;
            anyhow::ensure!(items.len() <= 2 * PER_LIST);
            let written = items.iter().filter(|e| e.writing).count();
            anyhow::ensure!(written <= PER_LIST && items.len() - written <= PER_LIST);
            anyhow::ensure!(!items
                .iter()
                .any(|e| matches!(e.resource, Resource::Folder { .. })));
            Ok(items)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

enum Change<'a> {
    Visit(&'a Resource, bool, u64),
    Position(&'a Resource, u64, Place),
    Forget(Option<&'a Resource>),
}

fn change(path: &Path, op: Change<'_>) -> anyhow::Result<Vec<Entry>> {
    fs::create_dir_all(path.parent().unwrap())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut items = read(path)?;
    match op {
        Change::Visit(resource, edit, ticket) => {
            // An alias suppresses a duplicate suggestion, but only an exact
            // binding may inherit a saved location.
            let old = items.iter().find(|e| e.resource == *resource);
            let writing = edit || old.is_some_and(|e| e.writing);
            let place = old.and_then(|e| e.place.clone());
            items.retain(|e| !e.resource.same(resource));
            items.insert(
                0,
                Entry {
                    resource: resource.clone(),
                    visited: chrono::Utc::now().timestamp(),
                    writing,
                    ticket,
                    place,
                },
            );
            let mut counts = [0; 2];
            items.retain(|e| {
                let n = &mut counts[e.writing as usize];
                *n += 1;
                *n <= PER_LIST
            });
        }
        Change::Position(resource, ticket, place) => {
            let Some(item) = items
                .iter_mut()
                .find(|e| e.ticket == ticket && e.resource == *resource)
            else {
                return Ok(items);
            };
            if item.place.as_ref() == Some(&place) {
                return Ok(items);
            }
            item.place = Some(place);
        }
        Change::Forget(Some(resource)) => items.retain(|e| !e.resource.same(resource)),
        Change::Forget(None) => items.clear(),
    }
    crate::preferences::save(path, &items)?;
    Ok(items)
}

fn lookup(items: &[Entry], resource: &Resource, version: &str) -> Option<Spot> {
    let place = items
        .iter()
        .find(|e| e.resource == *resource)?
        .place
        .as_ref()?;
    (place.version == version).then(|| place.spot.clone())
}

/// Call only after a successful read through the ordinary editor or reader.
pub(crate) fn lookup_position(
    address: SocketAddr,
    resource: &Resource,
    version: &str,
) -> Option<Spot> {
    lookup(
        &read(&path(&client_state_dir(), address)).ok()?,
        resource,
        version,
    )
}

#[derive(Default)]
pub(super) struct History {
    pub items: Vec<Entry>,
    pub disk_error: bool,
    write_failed: bool,
    delayed: Option<Task<()>>,
}

impl History {
    pub fn reload(&mut self, address: SocketAddr) {
        let items = read(&path(&client_state_dir(), address));
        self.disk_error = self.write_failed || items.is_err();
        self.items = items.unwrap_or_default();
    }

    pub(super) fn reader_position(&self, item: &Resource, revision: &str) -> Option<Spot> {
        match lookup(&self.items, item, revision)? {
            s @ (Spot::Reader { note: Some(_), .. } | Spot::Reader { slide: Some(_), .. }) => {
                Some(s)
            }
            _ => None,
        }
    }

    fn apply(&mut self, address: SocketAddr, op: Change<'_>) {
        let result = change(&path(&client_state_dir(), address), op);
        self.write_failed = result.is_err();
        self.disk_error = self.write_failed;
        if let Ok(items) = result {
            self.items = items;
        }
    }
}

#[derive(Default)]
pub(crate) struct Activity {
    pending: bool,
    dirty: bool,
    editing: bool,
    ticket: Option<u64>,
    last: Option<Place>,
}

impl Activity {
    fn visit(&mut self, history: &mut History, address: SocketAddr, item: &Resource, edit: bool) {
        let ticket = rand::random();
        self.pending = false;
        self.editing = edit;
        self.ticket = Some(ticket);
        self.last = None;
        history.apply(address, Change::Visit(item, edit, ticket));
    }

    fn save(&mut self, history: &mut History, address: SocketAddr, item: &Resource, place: Place) {
        if let Some(ticket) = self.ticket {
            if self.last.as_ref() != Some(&place) {
                self.last = Some(place.clone());
                history.apply(address, Change::Position(item, ticket, place));
            }
        }
    }
}

impl Tab {
    fn desk_place(&self, cx: &Context<Client>) -> Option<Place> {
        if self.is_saving(cx) || self.has_unsaved_changes(cx) {
            return None;
        }
        if let Some(memo) = &self.memo {
            return Some(memo.desk_place(cx));
        }
        self.viewer.as_ref()?.read(cx).desk_place(cx)
    }
}

impl Client {
    pub(super) fn forget_recent(&mut self, resource: Option<&Resource>, cx: &mut Context<Self>) {
        self.research
            .history
            .apply(self.address, Change::Forget(resource));
        self.research.pins.opening = None;
        self.research.pins.unavailable = None;
        cx.notify();
    }

    pub(crate) fn desk_reader_visit(
        &mut self,
        activity: &mut Activity,
        item: &Resource,
        edit: bool,
    ) {
        activity.visit(&mut self.research.history, self.address, item, edit);
    }

    pub(crate) fn desk_reader_position(
        &mut self,
        activity: &mut Activity,
        item: &Resource,
        place: Place,
    ) {
        activity.save(&mut self.research.history, self.address, item, place);
    }

    pub(crate) fn desk_visit(&mut self, index: usize, cx: &Context<Self>) {
        self.tabs[index].activity.pending = true;
        self.desk_editor_changed(index, cx);
    }

    // Loading a tab, re-rendering, or receiving new bytes from a watch isn't
    // user activity. Only a requested visit or a transition into a draft is.
    pub(crate) fn desk_editor_changed(&mut self, index: usize, cx: &Context<Self>) {
        let active = self.active_tab == Some(index) && !self.local_tab_active();
        let tab = &mut self.tabs[index];
        let Some(item) = Resource::from_tab(tab) else {
            return;
        };
        let dirty = tab.has_unsaved_changes(cx) || (tab.activity.dirty && tab.is_saving(cx));
        let changed = dirty != tab.activity.dirty;
        tab.activity.dirty = dirty;
        if !active {
            tab.activity.pending = false;
        }
        if (changed && dirty && !tab.activity.editing)
            || (tab.activity.pending
                && (tab.memo.is_some()
                    || tab.viewer.as_ref().is_some_and(|v| v.read(cx).desk_ready())))
        {
            tab.activity
                .visit(&mut self.research.history, self.address, &item, dirty);
        }
        if changed && !dirty && (!active || self.research.history.delayed.is_none()) {
            self.save_desk_position(index, cx);
        }
    }

    fn save_desk_position(&mut self, index: usize, cx: &Context<Self>) {
        let tab = &mut self.tabs[index];
        if tab.activity.ticket.is_none() {
            return;
        }
        if let (Some(item), Some(place)) = (Resource::from_tab(tab), tab.desk_place(cx)) {
            tab.activity
                .save(&mut self.research.history, self.address, &item, place);
        }
    }

    pub(crate) fn flush_desk_position(&mut self, cx: &Context<Self>) {
        self.research.history.delayed = None;
        if let Some(index) = self.active_tab.filter(|_| !self.local_tab_active()) {
            self.tabs[index].activity.pending = false;
            self.save_desk_position(index, cx);
        }
    }

    pub(crate) fn desk_window_blur(&mut self, cx: &Context<Self>) {
        self.flush_desk_position(cx);
        if let Some(index) = self.active_tab {
            let activity = &mut self.tabs[index].activity;
            activity.editing = false;
            if !activity.dirty {
                activity.ticket = None;
            }
        }
    }

    pub(crate) fn desk_interaction(&mut self, cx: &mut Context<Self>) {
        if self.local_tab_active() {
            return;
        }
        let Some(index) = self.active_tab else { return };
        let tab = &self.tabs[index];
        if tab.viewer.is_none() && tab.memo.is_none() {
            return;
        }
        if self.tabs[index].activity.ticket.is_none() {
            self.desk_visit(index, cx);
        }
        self.research.history.delayed = Some(cx.spawn(async move |view, cx| {
            smol::Timer::after(Duration::from_millis(300)).await;
            let _ = view.update(cx, |this, cx| {
                this.research.history.delayed = None;
                if let Some(index) = this.active_tab.filter(|_| !this.local_tab_active()) {
                    this.save_desk_position(index, cx);
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::DocumentLocator;

    fn file(id: u64, parent: &str) -> Resource {
        file_at(id, &format!("{parent}/Notes.md"))
    }

    fn file_at(id: u64, path: &str) -> Resource {
        Resource::File {
            file: DocumentFile {
                id: id.to_string(),
                locator: DocumentLocator {
                    toryo_id: "fixture".into(),
                    root_id: "papers".into(),
                    relative_path: path.into(),
                },
            },
        }
    }

    fn page(n: usize) -> Place {
        Place {
            version: "a".repeat(64),
            spot: Spot::Pdf {
                anchor: Pdf {
                    page: n,
                    x: 0.03,
                    y: 0.45,
                    zoom: Some(1.4),
                    fit_page: false,
                },
            },
        }
    }

    #[test]
    fn independent_limits_and_promotions_survive_restart() -> anyhow::Result<()> {
        let profile = tempfile::tempdir()?;
        let endpoint = "127.0.0.1:3401".parse()?;
        let path = path(profile.path(), endpoint);
        for i in 0..(PER_LIST * 3) as u64 {
            let resource = file(i, &i.to_string());
            change(&path, Change::Visit(&resource, i % 2 == 0, i))?;
        }
        let older = file(0, "0");
        let items = read(&path)?;
        assert_eq!(items.len(), 2 * PER_LIST);
        assert_eq!(items.iter().filter(|e| e.writing).count(), PER_LIST);
        assert!(!items.iter().any(|i| i.resource.same(&older)));
        let last = &items[0].resource;
        assert!(!items[0].writing);
        change(&path, Change::Visit(last, true, 50))?;
        change(&path, Change::Visit(last, false, 51))?;
        let items = read(&path)?;
        assert!(items[0].writing && &items[0].resource == last);
        assert_eq!(items.iter().filter(|e| e.resource.same(last)).count(), 1);
        assert_eq!(items.len(), PER_LIST * 2 - 1);
        Ok(())
    }

    #[test]
    fn adding_a_line_hint_keeps_earlier_carets_readable() -> anyhow::Result<()> {
        let old = serde_json::json!({
            "view": "text", "caret": 31, "offset": {"x": 0., "y": -42.}
        });
        let mut spot = serde_json::from_value::<Spot>(old)?;
        let Spot::Text { caret, line, .. } = &mut spot else {
            panic!("missing text position")
        };
        assert_eq!((*caret, *line), (31, None));
        *line = Some(5);
        let saved = serde_json::to_vec(&spot)?;
        assert!(serde_json::from_slice::<Spot>(&saved)? == spot);
        Ok(())
    }

    #[test]
    fn positions_require_the_exact_binding_endpoint_and_edition() -> anyhow::Result<()> {
        let profile = tempfile::tempdir()?;
        let address = "127.0.0.1:3401".parse()?;
        let storage = path(profile.path(), address);
        let a = file(1, "one");
        let b = file(2, "two");
        let alias = file(3, "one");
        let mut place = page(2);
        place.spot = Spot::Text {
            caret: 7,
            offset: Offset { x: 0., y: -280. },
            line: Some(2),
        };
        change(&storage, Change::Visit(&a, true, 1))?;
        change(&storage, Change::Position(&a, 1, place.clone()))?;
        change(&storage, Change::Visit(&b, false, 2))?;
        let items = read(&storage)?;
        assert_eq!(items.len(), 2);
        assert!(lookup(&items, &a, &place.version).as_ref() == Some(&place.spot));
        assert!(lookup(&items, &a, "different").is_none());
        for other in [b.clone(), alias.clone(), file(1, "moved")] {
            assert!(lookup(&items, &other, &place.version).is_none());
        }
        let changed = change(&storage, Change::Visit(&alias, false, 3))?;
        assert_eq!(changed.len(), 2);
        assert!(lookup(&changed, &alias, &place.version).is_none());
        assert!(read(&path(profile.path(), "127.0.0.1:3402".parse()?))?.is_empty());
        assert!(read(&path(&profile.path().join("another"), address))?.is_empty());
        Ok(())
    }

    #[test]
    fn identical_chapters_keep_separate_positions_after_reading_a_reference() -> anyhow::Result<()>
    {
        let profile = tempfile::tempdir()?;
        let storage = profile.path().join("history.json");
        let first = file_at(1, "part-a/drafts/chapter.md");
        let second = file_at(2, "part-b/drafts/chapter.md");
        let pdf = file_at(3, "references/table.pdf");
        let version = format!("{:x}", Sha256::digest("Part\n\nReading\n\nExercise\n"));
        let text = |caret, line| Place {
            version: version.clone(),
            spot: Spot::Text {
                caret,
                line: Some(line),
                offset: Offset { x: 0., y: 0. },
            },
        };
        for (ticket, resource, writing, place) in [
            (1, &first, true, text(13, 3)),
            (2, &pdf, false, page(1)),
            (3, &second, true, text(23, 5)),
        ] {
            change(&storage, Change::Visit(resource, writing, ticket))?;
            change(&storage, Change::Position(resource, ticket, place))?;
        }
        change(&storage, Change::Visit(&first, false, 4))?;
        let items = read(&storage)?;
        assert_eq!(items.len(), 3);
        assert!(items[0].writing && items[1].writing && !items[2].writing);
        assert!(lookup(&items, &first, &version) == Some(text(13, 3).spot));
        assert!(lookup(&items, &second, &version) == Some(text(23, 5).spot));
        let items = change(&storage, Change::Forget(Some(&first)))?;
        assert!(lookup(&items, &first, &version).is_none());
        assert!(lookup(&items, &second, &version) == Some(text(23, 5).spot));
        assert!(lookup(&items, &pdf, &page(1).version) == Some(page(1).spot));
        Ok(())
    }

    #[test]
    fn two_windows_merge_but_late_updates_cannot_undo_dismiss_or_clear() -> anyhow::Result<()> {
        let profile = tempfile::tempdir()?;
        let storage = profile.path().join("history.json");
        let a = file(1, "one");
        let b = Resource::Memo { id: "2".into() };
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for (resource, ticket) in [(&a, 1), (&b, 2)] {
                let (storage, barrier) = (&storage, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    change(storage, Change::Visit(resource, false, ticket)).unwrap();
                });
            }
        });
        assert_eq!(read(&storage)?.len(), 2);
        change(&storage, Change::Visit(&a, false, 3))?;
        change(&storage, Change::Position(&a, 3, page(5)))?;
        change(&storage, Change::Position(&a, 1, page(4)))?;
        assert!(lookup(&read(&storage)?, &a, &page(5).version) == Some(page(5).spot));
        change(&storage, Change::Forget(Some(&a)))?;
        let remaining = change(&storage, Change::Position(&a, 3, page(7)))?;
        assert!(remaining.len() == 1 && remaining[0].resource == b);
        change(&storage, Change::Forget(None))?;
        assert!(change(&storage, Change::Position(&b, 2, page(8)))?.is_empty());
        Ok(())
    }

    #[test]
    fn notes_and_slides_retain_identifiers_only_and_corrupt_data_is_preserved() -> anyhow::Result<()>
    {
        let profile = tempfile::tempdir()?;
        let storage = profile.path().join("history.json");
        let resource = file(1, "one");
        let mut place = page(2);
        place.spot = Spot::Reader {
            study: None,
            anchor: None,
            note: Some(7),
            slide: Some((52, 3)),
        };
        change(&storage, Change::Visit(&resource, true, 1))?;
        change(&storage, Change::Position(&resource, 1, place.clone()))?;
        assert!(lookup(&read(&storage)?, &resource, &place.version) == Some(place.spot));
        let json = fs::read_to_string(&storage)?;
        for key in [
            "text",
            "body",
            "quote",
            "thread_id",
            "title",
            "content",
            "grant",
        ] {
            assert!(!json.contains(&format!("\"{key}\"")));
        }
        fs::write(&storage, "incomplete")?;
        assert!(change(&storage, Change::Visit(&resource, true, 2)).is_err());
        assert_eq!(fs::read_to_string(&storage)?, "incomplete");
        Ok(())
    }
}
