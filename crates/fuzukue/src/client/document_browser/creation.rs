use super::{picker::Destination, *};
use crate::{composing, document_content::Media};
use fuzukue_server_protocol::{valid_creation_path, ReferenceFolder};
use gpui_kit::{base::Disableable as _, component::input::InputEvent, Focusable as _};

struct Creation {
    owner: WeakEntity<Client>,
    address: SocketAddr,
    locale: Locale,
    destination: Destination,
    input: Entity<InputState>,
    sending: bool,
    error: Option<String>,
}

impl Client {
    pub(super) fn name_file(&self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale;
        let owner = cx.weak_entity();
        let form = cx.new(|cx| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("thread-document-name")));
            cx.subscribe_in(&input, window, |this: &mut Creation, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && !composing(input, window, cx) {
                    this.submit_file(window, cx);
                }
            })
            .detach();
            Creation { owner, address: self.address, locale, destination, input, sending: false, error: None }
        });
        let focus = form.read(cx).input.read(cx).focus_handle(cx);
        window.open_dialog(cx, move |dialog, w, cx| {
            let cancel = form.clone();
            dialog
                .close_button(false)
                .overlay_closable(false)
                .title(desk_ui::heading(desk_ui::FOLDER, locale.text("menu-new-file"), cx))
                .w(desk_ui::dialog_width(w, 420.))
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, cx| !cancel.read(cx).sending)
                .child(form.clone())
        });
        focus.focus(window, cx);
    }
}

impl Creation {
    fn submit_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending { return; }
        let name = self.input.read(cx).value().to_string();
        let dir = self.destination.dir.clone();
        if !valid_creation_path(&dir, &name) {
            self.error = Some(self.locale.text("file-create-invalid").into());
            cx.notify();
            return;
        }
        let request = Request::CreateFile {
            toryo_id: self.destination.root.toryo_id.clone(),
            reference: self.destination.reference.as_ref().map(ReferenceFolder::id),
            dir,
            name: name.clone(),
        };
        self.sending = true;
        self.error = None;
        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let result = wire::command(address, &request).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.sending = false;
                let locale = this.locale;
                match result {
                    Ok(Response::FileCreated { document }) => {
                        window.close_dialog(cx);
                        let _ = this.owner.update(cx, |owner, cx| {
                            owner.refresh_file_listings(cx);
                            let mut args = fuzukue_i18n::FluentArgs::new();
                            args.set("path", name);
                            let editable = document
                                .as_ref()
                                .is_some_and(|doc| matches!(DocumentFile::from(doc).media(), Media::Text));
                            owner.creation_notice = Some(
                                locale.format(if editable { "file-created" } else { "file-created-uneditable" }, &args),
                            );
                            if let Some(doc) = document {
                                owner.open_document(doc.id, window, cx);
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Ok(Response::Error { code, .. }) if code == "already_exists" => {
                        this.error = Some(locale.text("file-create-exists").into());
                    }
                    Ok(Response::Error { code, .. }) if code == "invalid_name" => {
                        this.error = Some(locale.text("file-create-invalid").into());
                    }
                    other => {
                        let mut args = fuzukue_i18n::FluentArgs::new();
                        args.set("detail", other.map_or_else(|error| error, unexpected).to_string());
                        this.error = Some(locale.format("file-create-error", &args));
                    }
                }
                this.input.read(cx).focus_handle(cx).focus(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl gpui_kit::Render for Creation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        v_flex()
            .gap_3()
            .child(desk_ui::section(locale.text("workspace-target"), cx)
                .child(div().text_sm().whitespace_normal().child(self.destination.display_path())))
            .child(Input::new(&self.input).id("file-create-name")
                .h(crate::sizes::CONTROL_HEIGHT).aria_label(locale.text("thread-document-name"))
                .disabled(self.sending))
            .children(self.error.as_ref().map(|error| {
                desk_ui::status(error.clone(), true, cx).id("file-create-error")
            }))
            .child(desk_ui::actions()
                .child(touch_button("file-create-cancel").ghost()
                    .disabled(self.sending)
                    .label(locale.text("fuzukue-client-folder-cancel"))
                    .on_click(|_, window, cx| window.close_dialog(cx)))
                .child(touch_button("file-create-submit").primary()
                    .disabled(self.sending)
                    .label(locale.text("thread-document-create"))
                    .on_click(cx.listener(|this, _, window, cx| this.submit_file(window, cx)))))
    }
}
