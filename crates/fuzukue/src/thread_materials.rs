use std::{cell::Cell, collections::{HashMap, HashSet}, rc::Rc};

use fuzukue_proto::{ClientMsg, LibraryHit, LibraryKind, LibraryLocation, LibrarySort, ThreadView};
use gpui_kit::{
    base::ElementExt as _,
    component::{h_flex, v_flex, ActiveTheme as _},
    div, prelude::*, px, AnyElement, Bounds, Context, Pixels, Window,
};

use crate::{
    icons::Symbol, materials::{self, Material}, sidebar::tree_row_button,
    sidebar_flyout::{column_height, flyout_row_height, root_column, FlyoutScroll}, Workbench,
};

#[derive(Default)]
pub(super) struct ThreadMaterials {
    session: String,
    anchor: Bounds<Pixels>,
    scroll: FlyoutScroll,
    requests: HashMap<u64, (String, usize)>,
    hits: Vec<LibraryHit>,
}

impl Workbench {
    pub(super) fn thread_materials_open(&self, session: &str) -> bool {
        self.sidebar.thread_materials.as_ref().is_some_and(|menu| menu.session == session)
    }

    pub(super) fn thread_materials_button(&self, thread: &ThreadView, workspace: Option<String>, cx: &Context<Self>) -> impl IntoElement {
        let session = thread.id.clone();
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let record = bounds.clone();
        h_flex().flex_none().self_stretch().on_prepaint(move |anchor, _, _| record.set(anchor))
            .child(tree_row_button(format!("thread-materials-{session}"), Symbol::Plus, tr!("thread-documents"), cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let session = session.clone();
                    let anchor = bounds.get();
                    this.navigate_workspace(workspace.clone(), move |this, _, cx| {
                        this.open_thread_materials(session, anchor, cx);
                    }, window, cx);
                })))
    }

    fn open_thread_materials(&mut self, session: String, anchor: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.sidebar.thread_materials.as_ref().is_some_and(|menu| menu.session == session) {
            self.close_sidebar_menu(cx);
            return;
        }
        self.close_sidebar_menu(cx);
        let Some(thread) = self.threads.iter().find(|thread| thread.id == session) else { return };
        let decks = thread.attached.clone();
        self.sidebar.thread_materials = Some(ThreadMaterials { session, anchor, ..ThreadMaterials::default() });
        if self.protocol >= fuzukue_proto::LIBRARY_PROTOCOL {
            for deck in decks.into_iter().filter(|deck| !deck.contains(':')) {
                self.request_thread_material_page(crate::wire_deck(&deck).into(), 0);
            }
        }
        cx.notify();
    }

    fn request_thread_material_page(&mut self, deck: String, offset: usize) {
        let Some(menu) = &mut self.sidebar.thread_materials else { return };
        self.sidebar.material_search = self.sidebar.material_search.wrapping_add(1);
        let request = (1 << 62) | self.sidebar.material_search;
        if self.out.send(ClientMsg::SearchLibrary {
            request, deck: Some(deck.clone()), kinds: vec![LibraryKind::Card],
            query: String::new(), sort: LibrarySort::Relevance, offset,
            limit: fuzukue_proto::LIBRARY_PAGE_SIZE,
        }).is_ok() {
            menu.requests.insert(request, (deck, offset));
        }
    }

    pub(super) fn on_thread_materials(&mut self, request: u64, hits: Vec<LibraryHit>, more: bool) {
        let Some(menu) = &mut self.sidebar.thread_materials else { return };
        let Some((deck, offset)) = menu.requests.remove(&request) else { return };
        let count = hits.len();
        menu.hits.extend(hits);
        if more && count > 0 {
            self.request_thread_material_page(deck, offset + count);
        }
    }

    pub(super) fn render_thread_materials_flyout(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let menu = self.sidebar.thread_materials.as_ref()?;
        let thread = self.threads.iter().find(|thread| thread.id == menu.session)?;
        let mut items = self.open_thread_material_items(&menu.session);
        for path in &thread.artifacts {
            let Some(path) = materials::relative_path(path) else { continue };
            let item = if materials::is_tex(&path) { Material::tex(&path) }
                else if materials::is_pdf(&path) { Material::pdf(&path) }
                else { Material::File { path } };
            items.push((item.name().to_owned(), item));
        }
        for entry in self.thread_manuscript_entries(thread) {
            let item = Material::tex(&entry.tex);
            items.push((item.name().to_owned(), item));
        }
        if thread.attached.iter().any(|deck| crate::wire_deck(deck) == self.deck) {
            items.extend(self.cards.iter().map(|card| (card.title.clone(), Material::Card {
                deck: self.deck.clone(), id: card.id.clone(),
            })));
        }
        for hit in &menu.hits {
            if let (Some(deck), LibraryLocation::Card { card }) = (&hit.deck, &hit.location) {
                items.push((hit.title.clone(), Material::Card { deck: crate::wire_deck(deck).into(), id: card.clone() }));
            }
        }
        let mut added = HashSet::new();
        items.retain(|(_, item)| added.insert(item.clone()));
        let open = self.file_browser_supported();
        let create = self.protocol >= fuzukue_proto::NEW_DOCUMENT_PROTOCOL;
        let total = items.len().max(1) + usize::from(open) + usize::from(create);
        let theme = cx.theme();
        let viewport = window.viewport_size();
        let row_height = flyout_row_height(window, cx);
        let content_height = row_height * total as f32 + px(2.);
        let height = column_height(content_height, viewport);
        let bounds = root_column(menu.anchor, height, viewport);
        let session = menu.session.clone();
        let panel = v_flex().id("thread-materials-flyout").relative().occlude()
            .w(bounds.size.width).max_h(height).rounded_sm().bg(theme.background)
            .border_1().border_color(theme.border).shadow_lg()
            .child(v_flex().id("thread-materials-list").w_full().min_h_0().flex_1()
                .overflow_y_scroll().track_scroll(&menu.scroll.handle)
                .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                .when(create, |list| {
                    let session = session.clone();
                    list.child(h_flex().id("thread-new-document").h(row_height).flex_none().px_2().gap_2().rounded_sm()
                        .line_height(crate::appearance::UI_LINE_HEIGHT)
                        .cursor_pointer().hover(|row| row.bg(theme.accent))
                        .child(Symbol::Plus.tinted(theme.muted_foreground).size(px(16.)))
                        .child(div().text_sm().child(tr!("thread-new-document")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_sidebar_menu(cx);
                            this.start_new_document(session.clone(), window, cx);
                        })))
                })
                .when(open, |list| {
                    let session = session.clone();
                    list.child(h_flex().id("thread-open-document").h(row_height).flex_none().px_2().gap_2().rounded_sm()
                        .line_height(crate::appearance::UI_LINE_HEIGHT)
                        .cursor_pointer().hover(|row| row.bg(theme.accent))
                        .child(Symbol::Folder.tinted(theme.muted_foreground).size(px(16.)))
                        .child(div().text_sm().child(tr!("menu-open-file")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_sidebar_menu(cx);
                            this.open_thread_document(session.clone(), window, cx);
                        })))
                })
                .when(items.is_empty(), |list| list.child(h_flex().min_h(row_height).flex_none().px_2().text_sm()
                    .text_color(theme.muted_foreground).child(if menu.requests.is_empty() {
                        tr!("thread-materials-empty")
                    } else {
                        tr!("workbench-loading")
                    })))
                .children(items.into_iter().enumerate().map(|(index, (label, item))| {
                    let session = session.clone();
                    h_flex().id(format!("thread-material-choice-{index}")).w_full().min_w_0()
                        .min_h(row_height).flex_none().px_2().gap_2().rounded_sm().cursor_pointer()
                        .line_height(crate::appearance::UI_LINE_HEIGHT)
                        .hover(|row| row.bg(theme.accent))
                        .child(Symbol::FileText.tinted(theme.muted_foreground).size(px(16.)).flex_none())
                        .child(div().min_w_0().truncate().text_sm().child(label))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_sidebar_menu(cx);
                            this.select_thread(session.clone(), cx);
                            this.sidebar.closed_threads.remove(&session);
                            this.open_sidebar_material(item.clone(), window, cx);
                            this.assign_material_to_thread(&item, cx);
                        }))
                })));
        let panel = menu.scroll.edges(panel, "thread-materials", height, content_height, cx);
        let anchor = menu.anchor;
        let overlay = div().absolute().inset_0()
            .capture_any_mouse_down(cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                if !anchor.contains(&event.position) && !bounds.contains(&event.position) {
                    this.close_sidebar_menu(cx);
                }
            }))
            .child(gpui_kit::anchored().position(bounds.origin).child(panel));
        Some(gpui_kit::deferred(overlay).with_priority(3).into_any_element())
    }
}
