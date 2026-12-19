//! A window-local chooser. Directory work runs outside GPUI and no local
//! destination is ever sent to the typesetting server.
mod paths;
use futures::channel::oneshot;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex, Icon, Sizable as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, rgb, uniform_list, AnyElement, App, Context, Entity, Focusable as _,
    UniformListScrollHandle, Window,
};
pub(super) use paths::Choice;
use paths::{Listing, Target};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x657876;
const LINE: u32 = 0xe1e8e5;
const ACTIVE: u32 = 0xe5f3ee;

struct Picker {
    format: Option<&'static str>,
    result: Option<oneshot::Sender<Choice>>,
    places: Vec<(String, PathBuf)>,
    folder: PathBuf,
    address: Entity<InputState>,
    name: Entity<InputState>,
    entries: Rc<Vec<paths::Entry>>,
    scroll: UniformListScrollHandle,
    all: bool,
    error: Option<String>,
    pending: Option<Arc<AtomicBool>>,
    overwrite: Option<Choice>,
    confirm_focus: gpui_kit::FocusHandle,
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.cancel_read()
    }
}

/// Dropping the sender is cancellation, including Escape, outside click,
/// window teardown and dismissal while a slow share is still responding.
pub(super) fn choose(
    format: Option<&'static str>,
    suggested: &str,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    let (tx, rx) = oneshot::channel();
    let picker = cx.new(|cx: &mut Context<Picker>| {
        let owner = cx.weak_entity();
        let window_id = w.window_handle().window_id();
        let keys = cx.intercept_keystrokes(move |event, w, cx| {
            if event.keystroke.key == "escape"
                && window_id == w.window_handle().window_id()
                && w.has_active_dialog(cx)
                && !w.has_marked_text(cx)
            {
                let _ = owner.update(cx, |this, cx| {
                    if this.result.is_some() {
                        this.cancel();
                        cx.stop_propagation();
                        w.close_dialog(cx);
                    }
                });
            }
        });
        cx.on_release(move |_, _| drop(keys)).detach();
        let address = cx.new(|cx| InputState::new(w, cx).placeholder("フォルダのパス"));
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("ファイル名またはパス")
                .default_value(suggested.to_owned())
        });
        for (field, location) in [(&address, true), (&name, false)] {
            cx.subscribe_in(field, w, move |this, _, event, w, cx| match event {
                InputEvent::PressEnter { .. } if !w.has_marked_text(cx) => {
                    this.submit(location, w, cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            })
            .detach();
        }
        cx.spawn_in(w, async move |picker, cx| {
            let (places, start) = smol::unblock(|| {
                let places = paths::places();
                let start = places
                    .iter()
                    .find(|(name, _)| name == "ドキュメント")
                    .or_else(|| places.first())
                    .map(|(_, p)| p.clone())
                    .unwrap_or_else(std::env::temp_dir);
                (places, start)
            })
            .await;
            let _ = picker.update_in(cx, |this, w, cx| {
                this.places = places;
                if this.folder.as_os_str().is_empty()
                    && this.pending.is_none()
                    && this.address.read(cx).value().is_empty()
                {
                    this.browse(start, w, cx);
                }
                cx.notify();
            });
        })
        .detach();
        Picker {
            format,
            result: Some(tx),
            places: vec![],
            folder: PathBuf::new(),
            address,
            name,
            entries: Rc::default(),
            scroll: UniformListScrollHandle::new(),
            all: false,
            error: None,
            pending: None,
            overwrite: None,
            confirm_focus: cx.focus_handle(),
        }
    });
    let title = match format {
        Some("pdf") => "PDF を保存",
        Some(_) => "TeX を保存",
        None => "この端末の資料を開く",
    };
    let dialog = picker.clone();
    w.open_dialog(cx, move |d, w, _| {
        let close = dialog.downgrade();
        d.title(title)
            .w((w.viewport_size().width - px(42.)).min(px(780.)))
            .close_button(false)
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, cx| {
                let _ = close.update(cx, |this, _| this.cancel());
            })
            .child(dialog.clone())
    });
    let name = picker.read(cx).name.clone();
    name.update(cx, |e, cx| {
        e.focus(w, cx);
        e.select_all(w, cx)
    });
    rx
}

enum Outcome {
    Listing(Listing),
    File(Choice),
}

impl Picker {
    fn cancel_read(&mut self) {
        if let Some(flag) = self.pending.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }
    fn cancel(&mut self) {
        self.result.take();
        self.cancel_read();
    }
    fn done(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tx) = self.result.take() {
            let _ = tx.send(choice);
            w.close_dialog(cx);
        }
    }
    fn browse(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        self.address.update(cx, |e, cx| {
            e.set_value(path.to_string_lossy().to_string(), w, cx)
        });
        self.submit(true, w, cx)
    }
    fn submit(&mut self, address: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.overwrite.is_some() || w.has_marked_text(cx) {
            return;
        }
        let folder = self.folder.clone();
        let browse = address;
        self.cancel_read();
        self.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.pending = Some(cancel.clone());
        let (format, all) = (self.format, self.all);
        let address = self.address.read(cx).value();
        let name = self.name.read(cx).value();
        cx.notify();
        cx.spawn_in(w, async move |picker, cx| {
            let stop = cancel.clone();
            let directory = address.clone();
            let filename = name.clone();
            let result = smol::unblock(move || -> anyhow::Result<_> {
                let item = if browse {
                    // "Go" only visits directories. A typo must never start an export.
                    Target::Folder(paths::resolve(&folder, &directory)?)
                } else {
                    let base = if std::path::Path::new(filename.as_str()).is_absolute()
                        || directory.is_empty()
                    {
                        folder
                    } else {
                        paths::resolve(&folder, &directory)?
                    };
                    paths::inspect(paths::resolve(&base, &filename)?, format)?
                };
                Ok(match item {
                    Target::Folder(p) => Outcome::Listing(paths::listing(p, format, all, || {
                        stop.load(Ordering::Relaxed)
                    })?),
                    Target::File(file) => Outcome::File(file),
                })
            })
            .await;
            let _ = picker.update_in(cx, |this, w, cx| {
                if cancel.load(Ordering::Relaxed) || this.result.is_none() {
                    return;
                }
                this.pending = None;
                cx.notify();
                // A typed path can change while opening a network folder.
                if this.address.read(cx).value() != address
                    || (!browse && this.name.read(cx).value() != name)
                {
                    return;
                }
                match result {
                    Ok(Outcome::Listing(list)) => {
                        if this.folder != list.dir
                            && this.format.is_none()
                            && this.name.read(cx).value() == name
                        {
                            this.name.update(cx, |e, cx| e.set_value("", w, cx));
                        }
                        this.folder = list.dir;
                        this.address.update(cx, |e, cx| {
                            e.set_value(this.folder.to_string_lossy().to_string(), w, cx)
                        });
                        this.entries = Rc::new(list.entries);
                        this.scroll = UniformListScrollHandle::new();
                    }
                    Ok(Outcome::File(file)) if file.exists() => {
                        this.overwrite = Some(file);
                        this.confirm_focus.focus(w, cx);
                    }
                    Ok(Outcome::File(file)) => this.done(file, w, cx),
                    Err(e) => this.error = Some(e.to_string()),
                }
            });
        })
        .detach();
    }

    fn rows(&self, cx: &Context<Self>) -> AnyElement {
        if self.entries.is_empty() {
            return div()
                .flex_1()
                .p_3()
                .text_color(rgb(MUTED))
                .child(if self.pending.is_some() {
                    "読み込み中…"
                } else {
                    "該当するファイルはありません。"
                })
                .into_any_element();
        }
        let entries = self.entries.clone();
        let owner = cx.weak_entity();
        let name = self.name.read(cx).value();
        uniform_list("files-rows", entries.len(), move |range, _, _| {
            range
                .map(|i| {
                    let entry = &entries[i];
                    let folder = entry.folder;
                    let file = entry.name.clone();
                    let owner = owner.clone();
                    let entries = entries.clone();
                    let icon = if folder {
                        Icon::default().data(include_bytes!("../../assets/icons/folder.svg"))
                    } else {
                        Icon::default().data(include_bytes!("../../assets/icons/file-text.svg"))
                    };
                    h_flex()
                        .id(("files-entry", i))
                        .w_full()
                        .h(px(32.))
                        .px_2()
                        .gap_2()
                        .cursor_pointer()
                        .rounded_md()
                        .when(name.as_str() == file, |e| e.bg(rgb(ACTIVE)))
                        .hover(|e| e.bg(rgb(0xf0f8f5)))
                        .child(icon.with_size(px(16.)).text_color(rgb(if folder {
                            GREEN
                        } else {
                            MUTED
                        })))
                        .child(div().flex_1().min_w_0().truncate().child(file.clone()))
                        .on_click(move |event, w, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if !Rc::ptr_eq(&entries, &this.entries) || this.pending.is_some() {
                                    return;
                                }
                                if folder {
                                    this.browse(this.folder.join(&file), w, cx);
                                } else {
                                    this.address.update(cx, |e, cx| {
                                        e.set_value(
                                            this.folder.to_string_lossy().to_string(),
                                            w,
                                            cx,
                                        )
                                    });
                                    this.name.update(cx, |e, cx| {
                                        e.set_value(file.clone(), w, cx);
                                        e.focus(w, cx)
                                    });
                                    this.error = None;
                                    if event.click_count() >= 2 {
                                        this.submit(false, w, cx)
                                    }
                                    cx.notify();
                                }
                            });
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .h_full()
        .flex_1()
        .min_w_0()
        .into_any_element()
    }
}

impl Render for Picker {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(file) = &self.overwrite {
            return v_flex()
                .track_focus(&self.confirm_focus)
                .gap_3()
                .child(
                    div()
                        .font_semibold()
                        .child("同じ名前のファイルがあります。上書きしますか？"),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .whitespace_normal()
                        .child(file.path.display().to_string()),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("files-back")
                                .label("戻る")
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.overwrite = None;
                                    this.name.read(cx).focus_handle(cx).focus(w, cx);
                                    cx.notify()
                                })),
                        )
                        .child(Button::new("files-replace").label("上書き保存").on_click(
                            cx.listener(|this, _, w, cx| {
                                if let Some(file) = this.overwrite.take() {
                                    this.done(file, w, cx)
                                }
                            }),
                        )),
                )
                .into_any_element();
        }
        let mut places = v_flex()
            .id("files-places")
            .overflow_y_scroll()
            .h_full()
            .w(px(154.))
            .pr_2()
            .gap_1()
            .border_r_1()
            .border_color(rgb(LINE));
        for (i, (label, dir)) in self.places.iter().enumerate() {
            let target = dir.clone();
            places = places.child(
                Button::new(format!("files-place-{i}"))
                    .ghost()
                    .justify_start()
                    .label(label.clone())
                    .flex_none()
                    .when(dir == &self.folder, |b| b.bg(rgb(ACTIVE)))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.browse(target.clone(), w, cx)),
                    ),
            );
        }
        let hint = if self.pending.is_some() {
            "読み込み中…".into()
        } else if let Some(e) = self.error.as_ref() {
            e.clone()
        } else {
            format!("{} 件", self.entries.len())
        };
        let height = (w.viewport_size().height - px(312.)).clamp(px(88.), px(344.));
        let filter = match self.format {
            Some("pdf") => "PDF（.pdf）",
            Some(_) => "TeX（.tex）",
            None if self.all => "すべてのファイル",
            None => "テキスト・PDF",
        };
        v_flex()
            .gap_3()
            .text_size(px(14.))
            .text_color(rgb(0x203138))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("files-up")
                            .ghost()
                            .label("上へ")
                            .disabled(self.folder.parent().is_none())
                            .on_click(cx.listener(|this, _, w, cx| {
                                if let Some(dir) = this.folder.parent() {
                                    this.browse(dir.to_owned(), w, cx)
                                }
                            })),
                    )
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.address)
                                .id("files-path")
                                .aria_label("フォルダのパス"),
                        ),
                    )
                    .child(
                        Button::new("files-go")
                            .label("移動")
                            .on_click(cx.listener(|this, _, w, cx| this.submit(true, w, cx))),
                    ),
            )
            .child(
                h_flex()
                    .h(height)
                    .gap_2()
                    .child(places)
                    .child(self.rows(cx)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.name)
                                .id("files-name")
                                .aria_label("ファイル名"),
                        ),
                    )
                    .when(self.format.is_none(), |d| {
                        d.child(
                            Button::new("files-filter")
                                .ghost()
                                .label(if self.all {
                                    "テキスト・PDF のみ"
                                } else {
                                    "すべて表示"
                                })
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.all = !this.all;
                                    this.browse(this.folder.clone(), w, cx)
                                })),
                        )
                    })
                    .child(div().text_color(rgb(MUTED)).child(filter)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(rgb(if self.error.is_some() {
                                0xa2372b
                            } else {
                                MUTED
                            }))
                            .child(hint),
                    )
                    .child(
                        Button::new("files-cancel")
                            .ghost()
                            .label("キャンセル")
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.cancel();
                                w.close_dialog(cx)
                            })),
                    )
                    .child(
                        Button::new("files-choose")
                            .label(if self.format.is_some() {
                                "保存"
                            } else {
                                "開く"
                            })
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(|this, _, w, cx| this.submit(false, w, cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
pub(super) fn new_destination(path: PathBuf, format: &str) -> anyhow::Result<Choice> {
    match paths::inspect(path, Some(format))? {
        Target::File(choice) if !choice.exists() => Ok(choice),
        _ => anyhow::bail!("Expected a fresh destination"),
    }
}
