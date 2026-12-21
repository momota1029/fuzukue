//! Local, review-first editor for the Markdown under an author's cards/.
//! The server owns paths, metadata, revision checks and status transitions.
use super::*;
use fuzukue_v3::{
    cards::{CardPage, CardQuery, CardRow},
    ProjectEdit,
};

mod panel;
struct Document {
    row: CardRow,
    revision: String,
    body: Input,
    initial: String,
    meta: Input,
    show_meta: bool,
    review: Option<(ProjectEdit, Input)>,
    discard: bool,
}
impl Document {
    fn dirty(&self, cx: &Cx) -> bool {
        self.body.read(cx).text() != self.initial.as_str()
    }
}

pub(crate) struct WritingCards {
    project: String,
    filter: Entity<InputState>,
    decks: Vec<String>,
    index: Option<(String, Vec<CardRow>)>,
    doc: Option<Document>,
    note: String,
    error: bool,
}

fn load(
    remote: &mut fuzukue_v3::wire::Remote,
    file: String,
    project: String,
    query: CardQuery,
) -> Result<CardPage> {
    let mut get = |query| -> Result<CardPage> {
        let Reply::Cards { page } = remote.call(Request::ProjectCards {
            file: file.clone(),
            project: project.clone(),
            query,
        })?
        else {
            bail!("{}", tr!("v3-action-failed"))
        };
        Ok(*page)
    };
    let mut page = get(query)?;
    if let CardPage::Decks { decks } = &page {
        if let [deck] = decks.as_slice() {
            page = get(CardQuery::Index {
                deck: deck.clone(),
                offset: 0,
            })?;
        }
    }
    if let CardPage::Index {
        deck,
        rows,
        next,
        total,
    } = &mut page
    {
        ensure!(*total <= 4096, "{}", tr!("v3-card-invalid"));
        while let Some(offset) = *next {
            let CardPage::Index {
                deck: other,
                total: n,
                rows: extra,
                next: more,
            } = get(CardQuery::Index {
                deck: deck.clone(),
                offset,
            })?
            else {
                bail!("{}", tr!("v3-card-invalid"))
            };
            ensure!(
                other == *deck
                    && *total == n
                    && offset == rows.len()
                    && !extra.is_empty()
                    && rows.len() + extra.len() <= n,
                "{}",
                tr!("v3-card-invalid")
            );
            rows.extend(extra);
            *next = more;
        }
        ensure!(rows.len() == *total, "{}", tr!("v3-card-invalid"));
    }
    Ok(page)
}

impl Desk {
    pub(crate) fn card_dirty(&self, cx: &Cx) -> bool {
        self.writing_cards
            .as_ref()
            .and_then(|c| c.doc.as_ref())
            .is_some_and(|d| d.dirty(cx))
    }
    pub(crate) fn open_cards(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy() || self.special() || self.project().is_empty() || w.has_marked_text(cx) {
            return;
        }
        let filter = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-card-find")));
        cx.subscribe(&filter, |_, _, _: &SearchEvent, cx| cx.notify())
            .detach();
        self.writing_cards = Some(WritingCards {
            project: self.project().into(),
            filter,
            decks: vec![],
            index: None,
            doc: None,
            note: String::new(),
            error: false,
        });
        self.card_query(CardQuery::Decks, None, w, cx)
    }
    pub(crate) fn preview_card(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(d) = self.writing_cards.as_ref().and_then(|c| c.doc.as_ref()) else {
            return;
        };
        if d.review.is_some() || d.show_meta || !d.dirty(cx) {
            return;
        }
        self.card_query(
            CardQuery::Preview {
                path: d.row.path.clone(),
                revision: d.revision.clone(),
                body: text(&d.body, cx),
            },
            None,
            w,
            cx,
        )
    }

    fn card_query(
        &mut self,
        query: CardQuery,
        save: Option<ProjectEdit>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        let project = self.project().to_string();
        let Some(cards) = self.writing_cards.as_mut() else {
            return;
        };
        if project != cards.project {
            cards.note = tr!("v3-card-invalid").into();
            cards.error = true;
            return;
        }
        cards.note = tr!("v3-loading").into();
        cards.error = false;
        if let Some(d) = cards.doc.as_mut() {
            d.discard = false;
        }
        let file = self.file.clone();
        let room = self.room_key();
        let endpoint = self.config.endpoint.clone();
        self.exporting = true;
        w.blur(cx);
        cx.spawn_in(w, async move |desk, cx| {
            let saved = save.is_some();
            let result = smol::unblock(move || -> Result<CardPage> {
                let mut remote = endpoint.connection();
                let expected = if let Some(edit) = save {
                    let Reply::Saved { revision } = remote.call(Request::ApplyProjectEdit {
                        key: None,
                        file: file.clone(),
                        workspace: project.clone(),
                        edit,
                    })?
                    else {
                        bail!("{}", tr!("v3-card-invalid"))
                    };
                    Some(revision)
                } else {
                    None
                };
                let page = load(&mut remote, file, project, query);
                if let Some(expected) = expected {
                    ensure!(
                        matches!(&page,Ok(CardPage::Document{revision,..}) if *revision==expected),
                        "{}",
                        tr!("v3-card-reread")
                    );
                }
                page
            })
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                let same = room == s.room_key();
                let Some(cards) = s.writing_cards.as_mut().filter(|_| same) else {
                    return;
                };
                cards.note.clear();
                match result {
                    Ok(CardPage::Decks { decks }) => {
                        cards.decks = decks;
                        cards.index = None;
                        cards.doc = None;
                    }
                    Ok(CardPage::Index { deck, rows, .. }) => {
                        cards.index = Some((deck, rows));
                        cards.doc = None;
                    }
                    Ok(CardPage::Document {
                        row,
                        revision,
                        header,
                        body,
                    }) => {
                        let initial = body.replace("\r\n", "\n");
                        let editor = input(w, cx, &initial);
                        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
                        let details =
                            format!("{}\n{}\n\n{}", row.path, row.warnings.join("\n"), header);
                        cards.doc = Some(Document {
                            row,
                            revision,
                            body: editor,
                            initial,
                            meta: input(w, cx, &details),
                            show_meta: false,
                            review: None,
                            discard: false,
                        });
                        if saved {
                            cards.note = tr!("v3-card-saved").into();
                        }
                    }
                    Ok(CardPage::Preview { edit, lines }) => {
                        if let Some(d) = cards.doc.as_mut() {
                            let preview = edit_review(&cards.project, &edit, &lines);
                            d.review = Some((edit, input(w, cx, &preview)));
                        }
                    }
                    Err(e) => {
                        cards.note = e.to_string();
                        cards.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn leave_card(&mut self, close: bool, w: &mut Window, cx: &mut Cx) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        let Some(cards) = &mut self.writing_cards else {
            return;
        };
        if let Some(d) = &mut cards.doc {
            if d.dirty(cx) {
                d.discard = true;
                d.review = None;
                d.show_meta = false;
                cards.note = tr!("v3-card-dirty").into();
                cards.error = true;
                return;
            }
        }
        if close {
            self.writing_cards = None;
            w.blur(cx);
        } else if let Some((deck, _)) = &cards.index {
            let deck = deck.clone();
            self.card_query(CardQuery::Index { deck, offset: 0 }, None, w, cx)
        }
    }

    fn card_toggle(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        if let Some(c) = &mut self.writing_cards {
            if let Some(doc) = &mut c.doc {
                if doc.review.take().is_none() {
                    doc.show_meta = !doc.show_meta;
                }
                doc.discard = false;
                c.note.clear();
                c.error = false;
                w.blur(cx);
            }
        }
    }
}
