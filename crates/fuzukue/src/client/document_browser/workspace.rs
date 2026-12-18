//! Adding a reference and switching Files tabs share a picker, but only
//! explicit confirmation may send AddReferenceFolder.
use super::*;
use crate::{composing, files_tab::breadcrumbs, RightArea};
use fuzukue_server_protocol::ReferenceFolder;
use gpui_kit::{component::input::InputEvent, App, Div, Focusable as _};

pub(super) struct FolderSelection {
    owner: WeakEntity<Client>,
    pub(super) focus: gpui_kit::FocusHandle,
    current: Option<String>,
    active_folder: Option<(DocumentRoot, String)>,
    saved: Option<Result<Vec<ReferenceFolder>>>,
}

fn saved_root(roots: &[DocumentRoot], folder: &ReferenceFolder) -> Option<DocumentRoot> {
    let environment = is_environment_path(&folder.path);
    roots.iter().find(|root| {
        root.toryo_id == folder.toryo_id && !root.root_id.is_empty()
            && (root.root_id == ENVIRONMENT_DOCUMENT_ROOT) == environment
    }).cloned()
}

pub(crate) fn folder_name(folder: &ReferenceFolder) -> String {
    breadcrumbs(&folder.path).pop().map_or_else(|| folder.toryo_id.clone(), |(name, _)| name)
}

pub(crate) fn folder_location(folder: &ReferenceFolder) -> String {
    if folder.path.is_empty() {
        folder.toryo_id.clone()
    } else {
        format!("{} · {}", folder.toryo_id, folder.path)
    }
}

// Replies can arrive out of order. Merge a confirmed addition without
// dropping anything learned from a newer response.
fn merge_receipt(
    saved: &mut Vec<ReferenceFolder>,
    target: &ReferenceFolder,
    response: Response,
) -> Result<()> {
    match response {
        Response::ReferenceFolders { folders } if folders.contains(target) => {
            for folder in folders {
                if !saved.contains(&folder) {
                    saved.push(folder);
                }
            }
            Ok(())
        }
        other => Err(unexpected(other)),
    }
}

impl Client {
    pub(crate) fn pick_reference_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_request.is_some() || window.has_marked_text(cx) || window.has_active_dialog(cx) {
            return;
        }
        let active_folder = self.files_panes.main()
            .and_then(|tab| tab.read(cx).folder_location())
            .map(|(root, path)| (root.clone(), path.to_owned()));
        let current = if self.research.active {
            Some(self.locale.text("research-title").to_owned())
        } else if let Some((root, path)) = &active_folder {
            let name = breadcrumbs(path).pop().map_or_else(|| root.name.clone(), |(name, _)| name);
            Some(format!("{name} · {}", root.toryo_id))
        } else {
            self.work_caption(cx).map(|title| {
                if let Some(doc) = self.active_tab.and_then(|i| self.tabs[i].document.as_ref()) {
                    format!("{} · {title}", doc.locator.toryo_id)
                } else {
                    title
                }
            })
        };
        let focus = cx.focus_handle();
        let selection = FolderSelection {
            owner: cx.weak_entity(), focus: focus.clone(), current, active_folder, saved: None,
        };
        let (address, locale) = (self.address, self.locale);
        let browser = cx.new(|cx| {
            let path_input = cx.new(|cx| InputState::new(window, cx)
                .placeholder(locale.text("fuzukue-client-absolute-path")));
            cx.subscribe(&path_input, |_: &mut DocumentBrowser, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }).detach();
            // Run before the input and dialog Enter bindings. Neither a
            // different window nor an IME composition can confirm a folder.
            let handle = cx.weak_entity();
            let window_id = window.window_handle().window_id();
            let keys = cx.intercept_keystrokes(move |event, w, cx| {
                if w.window_handle().window_id() == window_id && event.keystroke.key == "enter" {
                    let _ = handle.update(cx, |browser, cx| browser.folder_enter(&event.keystroke, w, cx));
                }
            });
            cx.on_release(move |_, _| drop(keys)).detach();
            DocumentBrowser {
                address, locale, select: None, select_folder: Some(selection), tab_owner: None,
                roots: Vec::new(), folder: None, entries: Vec::new(), error: None, pending: None,
                path_input, tree: EnvironmentTree::default(),
            }
        });
        browser.update(cx, |browser, cx| {
            browser.load_document_folder(None, window, cx);
            browser.load_saved(cx);
        });
        window.open_dialog(cx, move |dialog, w, cx| {
            dialog.close_button(false)
                .title(desk_ui::dialog_title(desk_ui::FOLDER, locale.text("workspace-folders"), locale, cx))
                .w(desk_ui::dialog_width(w, 560.))
                .on_ok(|_, _, _| false)
                .child(browser.clone())
        });
        focus.focus(window, cx);
    }

    pub(crate) fn save_reference_folder(
        &mut self, folder: ReferenceFolder, overview: Option<DocumentRoot>, already_saved: bool,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let address = self.address;
        let known = already_saved || self.reference_folders.contains(&folder);
        // Select only at the time of the choice. A late receipt must never
        // reopen a closed tab or take focus back from another selection.
        if let Some(root) = overview {
            self.open_folder_overview(root, folder.path.clone(), window, cx);
        } else {
            self.select_right_area(Some(RightArea::References), cx);
        }
        cx.spawn_in(window, async move |view, cx| {
            let response = wire::command(address, &Request::AddReferenceFolder { folder: folder.clone() }).await;
            let _ = view.update_in(cx, |this, w, cx| {
                let mut args = fuzukue_i18n::FluentArgs::new();
                args.set("folder", folder_location(&folder));
                let result = response.and_then(|r| merge_receipt(&mut this.reference_folders, &folder, r));
                let (key, success) = match result {
                    Ok(()) if known => ("workspace-known-folder", true),
                    Ok(()) => ("workspace-saved-folder", true),
                    Err(error) => {
                        args.set("detail", error.to_string());
                        ("workspace-folder-error", false)
                    }
                };
                let mut notice = desk_ui::notice::<ReferenceFolder>(this.locale.format(key, &args), success);
                // Keep the receipt off the draft and Send button beside References.
                if this.right_area == Some(RightArea::References) {
                    let (width, _) = this.right_pane_widths(RightArea::References, w);
                    if width > px(0.) {
                        notice = notice.placement(gpui_kit::Anchor::BottomRight)
                            .max_w(width - px(32.)).ml_auto();
                    }
                }
                w.push_notification(notice, cx);
                cx.notify();
            });
        }).detach();
    }
}

impl DocumentBrowser {
    fn load_saved(&self, cx: &mut Context<Self>) {
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let result = wire::command(address, &Request::ListReferenceFolders).await
                .and_then(|response| match response {
                    Response::ReferenceFolders { folders } => Ok(folders),
                    other => Err(unexpected(other)),
                });
            let _ = view.update(cx, |this, cx| {
                if let Some(selection) = &mut this.select_folder {
                    selection.saved = Some(result);
                    cx.notify();
                }
            });
        }).detach();
    }

    fn folder_enter(&mut self, key: &gpui_kit::Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = &self.select_folder else { return };
        if !selection.focus.contains_focused(w, cx) || w.has_marked_text(cx)
            || composing(&self.path_input, w, cx) {
            return;
        }
        match key.modifiers.number_of_modifiers() {
            0 if selection.focus.is_focused(w) && self.folder.is_none() && !self.roots.is_empty() => {
                self.choose_root(0, w, cx);
            }
            0 if self.path_input.read(cx).focus_handle(cx).is_focused(w) => {
                let Some((index, _)) = self.folder else { return };
                let path = self.path_input.read(cx).value().to_string();
                self.load_document_folder(Some((index, path)), w, cx);
            }
            1 if key.modifiers.control && self.folder.is_some() => self.confirm_folder(w, cx),
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn confirm_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) { return; }
        let Some(folder) = self.validated_folder(cx) else { return };
        let Some(selection) = self.select_folder.take() else { return };
        w.close_dialog(cx);
        let _ = selection.owner.update(cx, |client, cx| {
            let known = selection.contains(&folder);
            client.save_reference_folder(folder, None, known, w, cx);
        });
    }

    pub(super) fn path_changed(&self, cx: &App) -> bool {
        self.folder.as_ref().is_some_and(|(i, path)| {
            self.roots[*i].root_id == ENVIRONMENT_DOCUMENT_ROOT
                && self.path_input.read(cx).value().as_ref() != self.tree.selected_folder().unwrap_or(path)
        })
    }

    pub(super) fn validated_folder(&self, cx: &App) -> Option<ReferenceFolder> {
        let (index, path) = self.folder.as_ref()?;
        let root = &self.roots[*index];
        let path = self.tree.selected_folder().unwrap_or(path);
        if self.pending.is_some() || self.error.is_some() || self.path_changed(cx)
            || (root.root_id == ENVIRONMENT_DOCUMENT_ROOT
                && !(is_environment_path(path) && self.tree.folder_available(path))) {
            return None;
        }
        Some(ReferenceFolder { toryo_id: root.toryo_id.clone(), path: path.to_owned() })
    }

    pub(super) fn choose_root(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.load_document_folder(Some((index, String::new())), w, cx);
        if let Some(selection) = &self.select_folder {
            if self.roots[index].root_id == ENVIRONMENT_DOCUMENT_ROOT {
                self.path_input.read(cx).focus_handle(cx).focus(w, cx);
            } else {
                selection.focus.focus(w, cx);
            }
        }
    }
}

impl FolderSelection {
    pub(super) fn contains(&self, folder: &ReferenceFolder) -> bool {
        matches!(&self.saved, Some(Ok(rows)) if rows.contains(folder))
    }

    pub(super) fn current(&self, browser: &DocumentBrowser, cx: &App) -> Div {
        let locale = browser.locale;
        let server = format!("{} · {}", locale.text("workspace-current-server"), browser.address);
        let (title, status, detail) = match self.current.clone() {
            Some(title) => (title, Some(locale.text("workspace-current")), server),
            None => (browser.address.to_string(), None, locale.text("workspace-current-server").into()),
        };
        desk_ui::group(cx).p_2().flex_none()
            .child(desk_ui::context(desk_ui::SERVER, title, status, detail, cx))
    }

    pub(super) fn saved_list(&self, browser: &DocumentBrowser, cx: &Context<DocumentBrowser>) -> Option<Div> {
        use gpui_kit::base::Disableable as _;
        let l = browser.locale;
        if browser.pending.is_some() { return None; }
        let rows = match self.saved.as_ref() {
            Some(Ok(rows)) if rows.is_empty() => return None,
            Some(Ok(rows)) => rows,
            None => return Some(div().text_sm().text_color(cx.theme().muted_foreground)
                .child(l.text("fuzukue-client-folder-loading"))),
            Some(Err(_)) => return Some(h_flex().gap_2()
                .child(div().flex_1().min_w_0().text_sm().text_color(cx.theme().danger)
                    .child(l.text("workspace-saved-error")))
                .child(touch_button("workspace-retry").outline().label(l.text("fuzukue-client-refresh"))
                    .on_click(cx.listener(|browser, _, _, cx| {
                        if let Some(selection) = &mut browser.select_folder {
                            selection.saved = None;
                            browser.load_saved(cx);
                            cx.notify();
                        }
                    })))),
        };
        let list = desk_ui::group(cx).flex_none().children(rows.iter().enumerate().map(|(index, folder)| {
            let root = saved_root(&browser.roots, folder);
            let owner = self.owner.clone();
            let path = folder.path.clone();
            let current = self.active_folder.as_ref().is_some_and(|(active, at)| {
                root.as_ref().is_some_and(|r| r.toryo_id == active.toryo_id && r.root_id == active.root_id && *at == path)
            });
            let status = if root.is_none() { Some(l.text("workspace-unavailable")) }
                else { current.then(|| l.text("workspace-current")) };
            let detail = folder_location(folder);
            touch_button(format!("workspace-saved-{index}")).ghost().w_full().h(px(58.)).flex_none()
                .disabled(root.is_none())
                .accessibility_label(detail.clone()).tooltip(detail.clone())
                .child(desk_ui::context(desk_ui::FOLDER, folder_name(folder), status, detail, cx))
                .on_click(cx.listener(move |_, _, w, cx| {
                    let Some(root) = root.clone() else { return };
                    w.close_dialog(cx);
                    let _ = owner.update(cx, |client, cx| client.switch_folder(root, path.clone(), w, cx));
                }))
        }));
        Some(v_flex().gap_2().pt_2().flex_none()
            .child(div().font_semibold().child(l.text("workspace-saved"))).child(list))
    }
}

pub(super) fn target(folder: &ReferenceFolder, known: bool, locale: Locale, cx: &App) -> Div {
    desk_ui::group(cx).p_2().flex_none()
        .child(desk_ui::context(desk_ui::FOLDER, folder_name(folder),
            Some(locale.text(if known { "workspace-already" } else { "workspace-target" })),
            folder_location(folder), cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(host: &str, path: &str) -> ReferenceFolder {
        ReferenceFolder { toryo_id: host.into(), path: path.into() }
    }

    #[test]
    fn saved_folders_require_the_same_host_and_root_kind() {
        let root = |host: &str, id: &str| DocumentRoot {
            toryo_id: host.into(), root_id: id.into(), name: "Notes".into(),
        };
        let roots = [root("a", "project"), root("b", ENVIRONMENT_DOCUMENT_ROOT),
            root("b", "project"), root("gone", "")];
        for path in ["", "Notes"] {
            assert_eq!(saved_root(&roots, &folder("b", path)), Some(roots[2].clone()));
        }
        for path in ["/Notes", "C:/Notes", r"\\host\share\Notes"] {
            assert_eq!(saved_root(&roots, &folder("b", path)), Some(roots[1].clone()));
            assert_eq!(saved_root(&roots, &folder("a", path)), None);
        }
        assert_eq!(saved_root(&roots, &folder("gone", "Notes")), None);
        assert_eq!(saved_root(&roots, &folder("missing", "Notes")), None);
    }

    #[test]
    fn receipts_are_idempotent_and_require_the_exact_destination() -> Result<()> {
        let target = folder("a", "Notes");
        let other = folder("b", "Notes");
        let mut saved = vec![other.clone()];
        let wrong = Response::ReferenceFolders { folders: vec![other.clone(), folder("a", "/Notes")] };
        assert!(merge_receipt(&mut saved, &target, wrong).is_err());
        assert_eq!(saved, [other.clone()]);
        for _ in 0..2 {
            let reply = Response::ReferenceFolders { folders: vec![target.clone()] };
            merge_receipt(&mut saved, &target, reply)?;
        }
        assert_eq!(saved, [other, target]);
        Ok(())
    }
}
