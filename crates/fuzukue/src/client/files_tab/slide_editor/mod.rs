//! Native private slides within each Files pane.
mod model;
mod storage;
#[cfg(test)]
mod tests;
mod view;

use anyhow::{ensure, Context as _, Result};
use fuzukue_i18n::Locale;
use fuzukue_reading::deck::{Deck, Slide};
use gpui_kit::{
    component::{button::ButtonVariants as _, h_flex, input::TextareaState},
    div,
    prelude::*,
    px, App, Context, Entity, FocusHandle, PathPromptOptions, Pixels, Point, PromptButton,
    PromptLevel, Window,
};

use super::{Content, DocumentFile, FilesTab, Listing, MAX_DOCUMENT_VIEW_BYTES};
use model::{Action, Field, Model, Motion};
use storage::{Format, Pictures, Saved};

fn new_id() -> String {
    format!("s{:032x}", rand::random::<u128>())
}

fn blank(locale: Locale) -> Deck {
    let mut deck = Deck::new(locale.text("slides-untitled"));
    deck.extra.insert("private".into(), true.into());
    deck.slides.push(Slide::new(new_id(), ""));
    deck
}

struct Loaded(Model, Pictures, Option<Saved>);
impl Loaded {
    fn new(deck: Deck, saved: Option<Saved>) -> Result<Self> {
        let model = Model::new(deck, saved.is_none())?;
        let images = storage::pictures(model.deck(), Pictures::new())?;
        Ok(Self(model, images, saved))
    }
}

fn picker(prompt: &str) -> PathPromptOptions {
    PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(prompt.to_owned().into()),
    }
}

impl FilesTab {
    pub(super) fn slide_actions(&self, cx: &Context<Self>) -> impl IntoElement {
        use crate::sizes::touch_button;
        let selected = match &self.listing {
            Listing::Rows(rows) => self
                .selected_index(rows)
                .filter(|&i| !self.row_is_folder(i) && storage::input(&rows[i].name)),
            _ => None,
        };
        h_flex()
            .id(self.pane.id("slides"))
            .w_full()
            .flex_none()
            .overflow_x_scroll()
            .gap_1()
            .px_2()
            .py_1()
            .when_some(selected, |row, index| {
                row.child(
                    touch_button(self.pane.id("from-file"))
                        .primary()
                        .child(self.locale.text("slides-from"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_slide_row(index, cx)),
                        ),
                )
                .child(
                    touch_button(self.pane.id("open-source"))
                        .ghost()
                        .child(self.locale.text("slides-original"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Listing::Rows(rows) = &this.listing {
                                if let Some(id) =
                                    rows.get(index).and_then(|r| r.key.document_id.clone())
                                {
                                    let _ = this.client.update(cx, |client, cx| {
                                        client.open_document_id(id, window, cx)
                                    });
                                }
                            }
                        })),
                )
            })
            .child(
                touch_button(self.pane.id("new-slides"))
                    .ghost()
                    .child(self.locale.text("slides-new"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let deck = blank(this.locale);
                        this.load_slides(async move { Ok(Some(Loaded::new(deck, None)?)) }, cx);
                    })),
            )
            .child(
                touch_button(self.pane.id("local-slides"))
                    .ghost()
                    .child(self.locale.text("slides-local"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let choice = cx.prompt_for_paths(picker(this.locale.text("slides-local")));
                        this.load_slides(
                            async move {
                                let Some(path) = choice.await??.and_then(|mut paths| paths.pop())
                                else {
                                    return Ok(None);
                                };
                                smol::unblock(move || {
                                    let (deck, saved) = storage::local(path)?;
                                    Ok(Some(Loaded::new(deck, saved)?))
                                })
                                .await
                            },
                            cx,
                        );
                    })),
            )
            .when(self.slide_task.is_some(), |row| {
                row.child(self.locale.text("slides-loading"))
            })
    }

    pub(super) fn open_slide_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Listing::Rows(rows), Some(folder)) = (&self.listing, &self.folder) else {
            return;
        };
        let Some(row) = rows.get(index) else { return };
        let file = row.key.document_id.clone().map(|id| DocumentFile {
            id,
            locator: super::DocumentLocator {
                toryo_id: folder.root.toryo_id.clone(),
                root_id: folder.root.root_id.clone(),
                relative_path: row.key.path.clone(),
            },
        });
        if file.as_ref().is_some_and(|file| {
            self.client
                .upgrade()
                .is_some_and(|client| client.read(cx).document_has_local_changes(&file.id, cx))
        }) {
            self.slide_error = Some(self.locale.text("slides-unsaved-source").into());
            cx.notify();
            return;
        }
        let (name, size) = (row.name.clone(), row.size);
        let (address, locale, renderer) = (self.address, self.locale, cx.svg_renderer());
        self.load_slides(
            async move {
                let hint = locale.text("slides-host");
                let file = file.context(hint)?;
                let bytes = if name.to_ascii_lowercase().ends_with(".pdf") {
                    ensure!(
                        size.is_none_or(|s| s <= 32 * 1024 * 1024),
                        "PDF exceeds 32 MiB"
                    );
                    let Content::Pdf { bytes, .. } = file.read(address, locale, renderer).await?
                    else {
                        anyhow::bail!("Expected PDF")
                    };
                    bytes
                } else {
                    ensure!(
                        size.is_none_or(|s| s <= MAX_DOCUMENT_VIEW_BYTES as u64),
                        "{hint}"
                    );
                    file.read_bounded_text(address, MAX_DOCUMENT_VIEW_BYTES)
                        .await
                        .context(hint)?
                        .text
                        .into_bytes()
                };
                smol::unblock(move || Ok(Some(Loaded::new(storage::import(&name, bytes)?, None)?)))
                    .await
            },
            cx,
        );
    }

    fn load_slides(
        &mut self,
        future: impl std::future::Future<Output = Result<Option<Loaded>>> + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.slides.is_some() || self.slide_task.is_some() {
            return;
        }
        self.slide_error = None;
        self.slide_task = Some(cx.spawn(async move |view, cx| {
            let result = future.await;
            let _ = view.update(cx, |this, cx| {
                this.slide_task = None;
                match result {
                    Err(e) => {
                        this.slide_error =
                            Some(format!("{} {e:#}", this.locale.text("slides-error")))
                    }
                    Ok(None) => {}
                    Ok(Some(loaded)) => {
                        let workspace = cx.new(|cx| Workspace::new(loaded, this.locale, cx));
                        cx.subscribe(&workspace, |this, _, _: &Exit, cx| {
                            this.slides = None;
                            this.load_listing(cx);
                        })
                        .detach();
                        this.slides = Some(workspace);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn protect_slides(&self, cx: &App) -> bool {
        self.slides.as_ref().is_some_and(|s| s.read(cx).protected())
    }
}

struct Exit;
impl gpui_kit::EventEmitter<Exit> for Workspace {}

struct Drag {
    start: Point<Pixels>,
    scale: f32,
    motion: Motion,
}
impl Drag {
    fn update(&mut self, position: Point<Pixels>) {
        self.motion.dx = (f32::from(position.x - self.start.x) / self.scale).into();
        self.motion.dy = (f32::from(position.y - self.start.y) / self.scale).into();
    }
}

pub(super) struct Workspace {
    model: Model,
    pictures: Pictures,
    saved: Option<Saved>,
    locale: Locale,
    pub(super) focus: FocusHandle,
    field: Option<(Field, Entity<TextareaState>)>,
    drag: Option<Drag>,
    area: [f32; 2],
    width: f32,
    panel: bool,
    pub(super) busy: bool,
    notice: Option<String>,
}

impl Workspace {
    fn new(Loaded(model, pictures, saved): Loaded, locale: Locale, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            this.replace_pictures(Pictures::new(), None, cx);
        })
        .detach();
        Self {
            model,
            pictures,
            saved,
            locale,
            focus: cx.focus_handle(),
            field: None,
            drag: None,
            area: [480., 270.],
            width: 0.,
            panel: false,
            busy: false,
            notice: None,
        }
    }
    // GPUI retains raw RenderImage atlas entries until explicitly released.
    fn replace_pictures(&mut self, next: Pictures, mut window: Option<&mut Window>, cx: &mut App) {
        for (src, frame) in std::mem::replace(&mut self.pictures, next) {
            if !self.pictures.contains_key(&src) {
                cx.drop_image(frame, window.as_deref_mut());
            }
        }
    }

    pub(super) fn protected(&self) -> bool {
        self.busy || self.model.dirty || self.field.is_some() || self.drag.is_some()
    }
    fn label(&self, key: &str) -> &'static str {
        self.locale.text(&format!("slides-{key}"))
    }
    fn fail(&mut self, e: anyhow::Error, cx: &mut Context<Self>) {
        self.notice = Some(format!("{} {e:#}", self.label("error")));
        cx.notify();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        ensure!(!self.busy, "{}", self.label("loading"));
        if let Some((field, input)) = &self.field {
            ensure!(
                !crate::composing(input, window, cx),
                "{}",
                self.label("ime")
            );
            self.model
                .edit(*field, input.read(cx).value().to_string())?;
            self.field = None;
            self.focus.focus(window, cx);
        }
        Ok(())
    }
    fn start(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.model.value(field).to_owned();
        let input = cx.new(|cx| {
            let mut input =
                TextareaState::new(window, cx).rows(if field == Field::Notes { 3 } else { 2 });
            input.set_value(value, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
            input
        });
        self.field = Some((field, input));
        cx.notify();
    }
    fn action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.model.apply(action)?;
        if matches!(
            action,
            Action::Insert(_) | Action::Go(_) | Action::Add | Action::Duplicate
        ) && self.width < 640.
        {
            self.panel = false;
        }
        if matches!(
            action,
            Action::Undo | Action::Redo | Action::Delete | Action::Remove
        ) {
            let next = storage::pictures(self.model.deck(), self.pictures.clone())?;
            self.replace_pictures(next, Some(window), cx);
        }
        if matches!(action, Action::Insert("text" | "note" | "math")) {
            self.start(Field::Text, window, cx)
        }
        Ok(())
    }

    fn image(&mut self, replace: bool, cx: &mut Context<Self>) {
        let index = if replace {
            self.model.selected.first().copied()
        } else {
            None
        };
        let page = self.model.page;
        let mut next = self.model.deck().clone();
        let previous = self.pictures.clone();
        self.busy = true;
        let choice = cx.prompt_for_paths(picker(self.label("image")));
        cx.spawn(async move |view, cx| {
            let result: Result<_> = async {
                let Some(path) = choice.await??.and_then(|mut p| p.pop()) else {
                    return Ok(None);
                };
                cx.background_executor()
                    .spawn(async move {
                        let item = storage::picture(&path)?;
                        let items = &mut next.slides[page].items;
                        if let Some(index) = index {
                            ensure!(items[index].kind == "image", "Expected image");
                            items[index].src = item.src;
                            items[index].crop = None;
                        } else {
                            items.push(item);
                        }
                        next.validate()?;
                        let pictures = storage::pictures(&next, previous)?;
                        Ok(Some((next, pictures)))
                    })
                    .await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                let added = result.and_then(|loaded| {
                    if let Some((deck, pictures)) = loaded {
                        this.model.editor.change(|current| {
                            *current = deck;
                            Ok(())
                        })?;
                        this.model.dirty = true;
                        this.model.selected =
                            vec![index.unwrap_or(this.model.slide().items.len() - 1)];
                        this.panel = false;
                        this.replace_pictures(pictures, None, cx);
                    }
                    Ok(())
                });
                if let Err(e) = added {
                    this.fail(e, cx)
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, format: Format, copy: bool, cx: &mut Context<Self>) {
        let old = if !copy && format == Format::Json {
            self.saved.clone()
        } else {
            None
        };
        let choice = if old.is_none() {
            let Some(directory) = dirs::document_dir().or_else(dirs::home_dir) else {
                self.fail(anyhow::anyhow!("Missing local folder"), cx);
                return;
            };
            Some(cx.prompt_for_new_path(&directory, Some(format.suggestion())))
        } else {
            None
        };
        let deck = self.model.deck().clone();
        self.busy = true;
        cx.spawn(async move |view, cx| {
            let result: Result<_> = async {
                let path = if let Some(choice) = choice {
                    let Some(path) = choice.await?? else {
                        return Ok(None);
                    };
                    path
                } else {
                    old.as_ref().unwrap().path.clone()
                };
                cx.background_executor()
                    .spawn(async move {
                        let saved = storage::output(&deck, format, &path, old.as_ref())?;
                        Ok(Some((path, saved)))
                    })
                    .await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Err(e) => this.fail(e, cx),
                    Ok(None) => {}
                    Ok(Some((path, saved))) => {
                        if saved.is_some() {
                            this.saved = saved;
                            this.model.dirty = false
                        }
                        this.notice = Some(format!("{}  {}", this.label("saved"), path.display()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.protected() {
            cx.emit(Exit);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            self.label("discard"),
            Some(self.label("private")),
            &[
                PromptButton::cancel(self.label("stay")),
                PromptButton::new(self.label("leave")),
            ],
            cx,
        );
        self.busy = true;
        cx.spawn(async move |view, cx| {
            let discard = matches!(answer.await, Ok(1));
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                if discard {
                    cx.emit(Exit)
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(all(target_os = "macos", any(test, feature = "study-window-check")))]
pub(crate) fn capture(png: std::path::PathBuf) -> Result<()> {
    let mut loaded = Loaded::new(
        storage::import(
            "tide.slides.json",
            include_bytes!("../../../../../fuzukue-reading/tests/fixtures/tide.slides.json").to_vec(),
        )?,
        None,
    )?;
    loaded.0.select(1, false);
    let locale = std::env::var("FUZUKUE_HARNESS_LANG")
        .ok()
        .and_then(|s| Locale::supported(&s))
        .unwrap_or(Locale::JAPANESE);
    crate::rich_document::study_window_check::capture(
        png,
        move |cx| Workspace::new(loaded, locale, cx),
        |v, _| v.width > 900. && v.area[0] > 500.,
    )
}
