use fuzukue_server_protocol::{DocumentSummary, Request, Response};
use gpui_kit::{
    base::Disableable as _,
    component::{
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        v_flex, Icon, WindowExt as _,
    },
    div,
    prelude::*,
    px, Context, Entity, Focusable as _, Window,
};

use super::{wire, Client};

pub(super) struct DocumentSearch {
    input: Entity<InputState>,
    documents: Option<Result<Vec<DocumentSummary>, ()>>,
}

impl DocumentSearch {
    fn matches<'a>(&'a self, query: &str) -> impl Iterator<Item = &'a DocumentSummary> {
        let query = query.trim().to_lowercase();
        self.documents
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .into_iter()
            .flatten()
            .filter(move |document| {
                !document.locator.toryo_id.starts_with("local-client-")
                    && (document.display_name.to_lowercase().contains(&query)
                        || document
                            .locator
                            .relative_path
                            .to_lowercase()
                            .contains(&query))
            })
    }
}

impl Client {
    pub(super) fn document_search_button(&self, cx: &mut Context<Self>) -> Button {
        let label = self.locale.text("fuzukue-client-search-files");
        Button::new("search-documents")
            .ghost()
            .size(px(44.))
            .icon(Icon::default().data(include_bytes!("../../assets/icons/search.svg")))
            .tooltip(label)
            .accessibility_label(label)
            .disabled(self.tab_busy || self.close_request.is_some())
            .on_click(cx.listener(|this, _, window, cx| this.open_document_search(window, cx)))
    }

    fn open_document_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale;
        let label = locale.text("fuzukue-client-search-files");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(label));
        cx.subscribe_in(&input, window, |_, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                window.refresh();
                cx.notify();
            }
        })
        .detach();
        self.document_search = Some(DocumentSearch {
            input: input.clone(),
            documents: None,
        });
        let view = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let content = view
                .update(cx, |this, cx| this.document_search_content(cx))
                .ok()
                .flatten();
            dialog
                .title(label)
                .w(px(460.))
                .on_ok(|_, _, _| false)
                .children(content)
        });
        input.read(cx).focus_handle(cx).focus(window, cx);

        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let documents = match wire::command(address, &Request::ListDocuments).await {
                Ok(Response::Documents { documents }) => Ok(documents),
                _ => Err(()),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(search) = this
                    .document_search
                    .as_mut()
                    .filter(|search| search.input == input)
                {
                    search.documents = Some(documents);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn document_search_content(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let search = self.document_search.as_ref()?;
        let query = search.input.read(cx).value();
        let mut matches = search.matches(&query).peekable();
        let status = match &search.documents {
            None => Some("fuzukue-client-search-files-loading"),
            Some(Err(())) => Some("fuzukue-client-search-files-failure"),
            Some(Ok(_)) if matches.peek().is_none() => Some("fuzukue-client-search-files-empty"),
            Some(Ok(_)) => None,
        };
        Some(
            v_flex()
                .gap_2()
                .child(
                    Input::new(&search.input)
                        .id("document-search-query")
                        .aria_label(self.locale.text("fuzukue-client-search-files")),
                )
                .children(status.map(|key| div().child(self.locale.text(key))))
                .child(
                    v_flex()
                        .id("document-search-results")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .children(matches.map(|document| {
                            let id = document.id.clone();
                            Button::new(format!("document-search-result:{id}"))
                                .ghost()
                                .w_full()
                                .tooltip(document.locator.relative_path.clone())
                                .accessibility_label(document.display_name.clone())
                                .child(div().truncate().child(document.display_name.clone()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.document_search = None;
                                    window.close_dialog(cx);
                                    this.open_document(id.clone(), window, cx);
                                }))
                        })),
                ),
        )
    }
}
