//! Unassigned questions have no scope, references, server revision or outbox.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Note {
    pub id: String,
    pub text: String,
    // Written before transferring to a board. A crash cannot enable retargeting.
    pub bound: Option<String>,
}

#[derive(Default)]
pub(super) struct Notebook {
    pub data: Local,
    storage: Option<Storage>,
    pub disk_error: bool,
    pub editor: Option<NoteEditor>,
    pub error: Option<&'static str>,
}

pub(super) struct NoteEditor {
    pub id: String,
    pub chat: Option<String>,
    pub input: Entity<TextareaState>,
    _subscription: Subscription,
}

impl Notebook {
    pub fn open(&mut self, address: SocketAddr) {
        if self.editor.is_some() {
            return;
        }
        let (storage, data) = Storage::notebook(&client_state_dir(), address);
        self.disk_error = storage.unreadable();
        self.storage = Some(storage);
        self.data = data;
    }

    fn persist(&mut self) -> bool {
        self.disk_error = !self
            .storage
            .as_mut()
            .is_some_and(|s| s.save(&self.data).is_ok());
        !self.disk_error
    }

    pub fn note(&self) -> Option<&Note> {
        let id = &self.editor.as_ref()?.id;
        self.data.notes.iter().find(|n| &n.id == id)
    }

    fn remove(&mut self, id: &str) -> bool {
        let old = self.data.notes.clone();
        self.data.notes.retain(|n| n.id != id);
        if !self.persist() {
            self.data.notes = old;
            return false;
        }
        self.editor = None;
        true
    }

    fn transfer(&mut self, thread: &str, board: &mut Board) -> Result<String, &'static str> {
        let note = self.note().cloned().ok_or("research-conflict")?;
        let id = note.id.clone();
        if note.text.trim().is_empty() || note.bound.as_deref().is_some_and(|t| t != thread) {
            return Err("research-conflict");
        }
        if board.writing.is_some()
            || board.local.draft.as_ref().is_some_and(|d| d.id != id)
            || board.preview.is_some()
        {
            return Err("desk-finish-draft");
        }
        if board.disk_error {
            return Err("research-disk");
        }
        if note.bound.is_none() {
            self.data
                .notes
                .iter_mut()
                .find(|n| n.id == id)
                .unwrap()
                .bound = Some(thread.to_owned());
            if !self.persist() {
                self.data
                    .notes
                    .iter_mut()
                    .find(|n| n.id == id)
                    .unwrap()
                    .bound = None;
                return Err("research-disk");
            }
        }
        if board.local.draft.is_none()
            && board.entry(&id).is_none()
            && !board.local.pending.contains_key(&id)
        {
            board.local.draft = Some(Draft {
                id: id.clone(),
                text: note.text,
                revision: 0,
                points: String::new(),
                sources: Some(vec![]),
                reviews: vec![],
            });
            if !board.persist() {
                board.local.draft = None;
                return Err("research-disk");
            }
        }
        if !self.remove(&id) {
            return Err("research-disk");
        }
        Ok(id)
    }
}

impl Client {
    pub(super) fn edit_note(
        &mut self,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let book = &mut self.research.notebook;
        if book.editor.is_some() {
            return;
        }
        let note = if let Some(id) = id {
            let Some(note) = book.data.notes.iter().find(|n| n.id == id) else {
                return;
            };
            note.clone()
        } else {
            let note = Note {
                id: new_id(),
                text: String::new(),
                bound: None,
            };
            book.data.notes.push(note.clone());
            note
        };
        self.local_selection_version += 1;
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(2, 7)
                .placeholder(self.locale.text("research-question"));
            input.set_value(note.text, window, cx);
            input
        });
        let key = note.id.clone();
        let subscription = cx.subscribe(&input, move |this, input, event, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let book = &mut this.research.notebook;
            if let Some(note) = book
                .data
                .notes
                .iter_mut()
                .find(|n| n.id == key && n.bound.is_none())
            {
                note.text = input.read(cx).value().to_string();
                book.persist();
                cx.notify();
            }
        });
        if note.bound.is_none() {
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        book.error = None;
        self.research.home_scroll.set_offset(Default::default());
        book.editor = Some(NoteEditor {
            id: note.id,
            chat: note.bound,
            input,
            _subscription: subscription,
        });
        self.load_threads(None, window, cx);
        cx.notify();
    }

    pub(super) fn finish_note(
        &mut self,
        discard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let book = &mut self.research.notebook;
        let Some(editor) = &book.editor else {
            return;
        };
        if composing(&editor.input, window, cx) {
            return;
        }
        let id = editor.id.clone();
        if discard || book.note().is_some_and(|n| n.text.trim().is_empty()) {
            if book.remove(&id) {
                let card = Card::Note { id };
                if self.research.pins.layout.find(&card).is_some() {
                    self.edit_desk(Change::Remove(card), window, cx);
                }
            }
        } else if book.persist() {
            book.editor = None;
        }
        self.local_selection_version += 1;
        cx.notify();
    }

    pub(super) fn assign_note(
        &mut self,
        thread: &str,
        id: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let book = &mut self.research.notebook;
        let Some(editor) = &book.editor else {
            return;
        };
        if self.research.questions
            || !self.research.active
            || editor.id != id
            || editor.chat.as_deref() != Some(thread)
            || !self.threads.iter().any(|t| t.id == thread)
            || composing(&editor.input, window, cx)
            || editor.input.read(cx).value().to_string() != text
            || book.note().is_none_or(|n| n.text != text)
        {
            return;
        }
        let board = self
            .research
            .boards
            .entry(thread.to_owned())
            .or_insert_with(|| Board::new(self.address, thread));
        match book.transfer(thread, board) {
            Err(error) => {
                book.error = Some(error);
                cx.notify();
            }
            Ok(id) => {
                board.archived = false;
                if self.research.pins.layout.find(&Card::Note { id: id.clone() }).is_some() {
                    self.edit_desk(Change::Bind(id.clone(), thread.to_owned()), window, cx);
                }
                self.research.thread = Some(thread.to_owned());
                self.show_questions(false, window, cx);
                self.remember_question(thread, &id, None, None);
            }
        }
    }
}

#[test]
fn unassigned_edits_and_frozen_destination_survive_restart_without_a_post() {
    let root = tempfile::tempdir().unwrap();
    let addr = "127.0.0.1:9".parse().unwrap();
    let (mut file, mut data) = Storage::notebook(root.path(), addr);
    let (mut other, stale) = Storage::notebook(root.path(), addr);
    data.notes.push(Note {
        id: new_id(),
        text: "Private".into(),
        bound: None,
    });
    file.save(&data).unwrap();
    assert!(other.save(&stale).is_err());
    assert!(
        Storage::notebook(root.path(), "127.0.0.1:10".parse().unwrap())
            .1
            .notes
            .is_empty()
    );
    assert!(Storage::open(root.path(), addr, "a").1.draft.is_none());
    data.notes[0].bound = Some("a".into());
    file.save(&data).unwrap();
    let restored = Storage::notebook(root.path(), addr).1;
    assert_eq!(restored, data);
    assert!(restored.pending.is_empty());
}
