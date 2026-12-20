//! Local Inbox for memories already received from this relay. Searching and
//! opening a record never contacts the relay or runs conversation content.
use crate::appearance::rgb;
use fuzukue_v3::memory;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::*,
    px, AnyElement, App, ClipboardItem, Context, Entity, SharedString, Window,
};
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};

const GREEN: u32 = 0x126759;
const INK: u32 = 0x203138;
const MUTED: u32 = 0x657876;
const RULE: u32 = 0xe1e8e5;

#[derive(Deserialize)]
struct Hit {
    id: String,
    file: Option<String>,
    title: String,
    excerpt: String,
}

fn label(file: Option<&str>) -> String {
    match file {
        None => tr!("v3-memo").into(),
        Some("") => tr!("v3-conversation").into(),
        Some(name) if fuzukue_v3::is_dialogue(name) => tr!("v3-dialogue").into(),
        Some(name) => tr!("v3-named-conversation", name = name),
    }
}

enum Request {
    Search(String),
    Read(String),
    Save(String, String),
}

enum Reply {
    Results(Vec<Hit>),
    Detail {
        caption: String,
        text: String,
        saved: bool,
    },
}

fn execute(home: &Path, request: Request) -> anyhow::Result<Reply> {
    let (id, saved) = match request {
        Request::Search(query) => {
            let mut value = memory::call(
                home,
                &json!({"name":"memory_search","arguments":{"query":query,"limit":20}}),
            )?;
            return Ok(Reply::Results(serde_json::from_value(
                value["items"].take(),
            )?));
        }
        Request::Read(id) => (id, false),
        Request::Save(title, body) => {
            let value = memory::call(
                home,
                &json!({"name":"memory_save","arguments":{"title":title,"body":body}}),
            )?;
            (serde_json::from_value(value["id"].clone())?, true)
        }
    };
    #[derive(Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum Record {
        Note {
            title: String,
            body: String,
        },
        Conversation {
            file: String,
            message: String,
            reply: String,
        },
    }
    let item = memory::call(home, &json!({"name":"memory_read","arguments":{"id":id}}))?;
    let (caption, text) = match serde_json::from_value(item)? {
        Record::Note { title, body } => (
            label(None),
            if title.trim().is_empty() {
                body
            } else {
                format!("{title}\n\n{body}")
            },
        ),
        Record::Conversation {
            file,
            message,
            reply,
        } => (label(Some(&file)), format!("{message}\n\n{reply}")),
    };
    Ok(Reply::Detail {
        caption,
        text,
        saved,
    })
}

enum Mode {
    Find,
    Compose,
    Detail {
        caption: String,
        text: SharedString,
        copied: bool,
    },
}

pub struct Recall {
    home: PathBuf,
    query: Entity<InputState>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    mode: Mode,
    results: Option<Vec<Hit>>,
    busy: bool,
    error: Option<String>,
}

fn primary(id: &'static str, label: &'static str, cx: &App) -> Button {
    Button::new(id)
        .label(label)
        .accessibility_label(label)
        .h(px(34.))
        .custom(
            ButtonCustomVariant::new(cx)
                .color(rgb(GREEN).into())
                .foreground(rgb(0xffffff).into())
                .hover(rgb(0x0e584b).into())
                .active(rgb(0x08463b).into()),
        )
}

impl Recall {
    pub fn new(home: PathBuf, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-search-all")));
        let title = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-optional-title")));
        let body = cx.new(|cx| TextareaState::new(w, cx).placeholder(tr!("v3-remember")));
        cx.subscribe_in(&query, w, |this, _, event, w, cx| match event {
            InputEvent::PressEnter { .. } if matches!(this.mode, Mode::Find) => this.search(w, cx),
            InputEvent::Change => {
                this.results = None;
                this.error = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&title, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&body, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        Self {
            home,
            query,
            title,
            body,
            mode: Mode::Find,
            results: None,
            busy: false,
            error: None,
        }
    }

    fn search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().trim().to_string();
        if !query.is_empty() && query.len() <= 512 {
            self.start(Request::Search(query), w, cx)
        }
    }

    fn start(&mut self, request: Request, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || w.has_marked_text(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let home = self.home.clone();
        cx.spawn_in(w, async move |view, cx| {
            let result = smol::unblock(move || execute(&home, request)).await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.busy = false;
                match result {
                    Ok(Reply::Results(items)) => this.results = Some(items),
                    Ok(Reply::Detail {
                        mut caption,
                        text,
                        saved,
                    }) => {
                        if saved {
                            caption = tr!("v3-memo-saved").into();
                            this.title
                                .update(cx, |input, cx| input.set_value("", w, cx));
                            this.body.update(cx, |input, cx| input.set_value("", w, cx));
                            this.results = None;
                        }
                        this.mode = Mode::Detail {
                            caption,
                            text: text.into(),
                            copied: false,
                        };
                    }
                    Err(error) => {
                        this.error = Some(tr!("v3-memory-error", error = format!("{error:#}")))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn find(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query.read(cx).value();
        let query = query.trim();
        let too_long = query.len() > 512;
        let hint = match &self.results {
            _ if too_long => tr!("v3-query-limit").into(),
            None => tr!("v3-memory-hint").into(),
            Some(items) if items.is_empty() => tr!("v3-no-memory").into(),
            Some(items) if items.len() == 20 => tr!("v3-top-results").into(),
            Some(items) => tr!("v3-results", count = items.len()),
        };
        let mut list = v_flex()
            .id("v3-recall-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(div().flex_none().mb_2().text_color(rgb(MUTED)).child(hint));
        for (index, hit) in self.results.iter().flatten().enumerate() {
            let id = hit.id.clone();
            let summary = hit
                .excerpt
                .strip_prefix(&hit.title)
                .unwrap_or(&hit.excerpt)
                .trim();
            list = list.child(
                v_flex()
                    .id(format!("v3-recall-hit-{index}"))
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .py_2()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0xf0f8f5)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(GREEN))
                            .truncate()
                            .child(label(hit.file.as_deref())),
                    )
                    .when(!hit.title.is_empty(), |d| {
                        d.child(div().truncate().font_semibold().child(hit.title.clone()))
                    })
                    .when(!summary.is_empty(), |d| {
                        d.child(
                            div()
                                .text_color(rgb(MUTED))
                                .whitespace_normal()
                                .child(summary.chars().take(90).collect::<String>()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.start(Request::Read(id.clone()), w, cx)
                    })),
            );
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.query)
                                .id("v3-recall-query")
                                .aria_label(tr!("v3-search-all"))
                                .h(px(34.))
                                .disabled(self.busy),
                        ),
                    )
                    .child(
                        primary("v3-recall-search", tr!("v3-search"), cx)
                            .disabled(self.busy || query.is_empty() || too_long)
                            .on_click(cx.listener(|this, _, w, cx| this.search(w, cx))),
                    ),
            )
            .child(list)
            .into_any_element()
    }

    fn compose(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = self.body.read(cx).value();
        let too_long = body.len() > 16384 || self.title.read(cx).value().len() > 256;
        let notice = tr!("v3-memo-sync");
        let limit = tr!("v3-memo-limit");
        let save = primary("v3-recall-save", tr!("v3-save-memo"), cx)
            .disabled(self.busy || body.trim().is_empty() || too_long)
            .on_click(cx.listener(|this, _, w, cx| {
                let title = this.title.read(cx).value().to_string();
                let body = this.body.read(cx).value().to_string();
                this.start(Request::Save(title, body), w, cx)
            }));
        v_flex()
            .id("v3-recall-compose")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .child(div().flex_none().text_color(rgb(MUTED)).child(notice))
            .child(
                Input::new(&self.title)
                    .id("v3-recall-title")
                    .aria_label(tr!("v3-memo-title"))
                    .disabled(self.busy)
                    .h(px(34.)),
            )
            .child(
                div().id("v3-recall-body").flex_1().min_h(px(100.)).child(
                    Textarea::new(&self.body)
                        .aria_label(tr!("v3-memo-text"))
                        .disabled(self.busy)
                        .h_full(),
                ),
            )
            .when(too_long, |d| {
                d.child(div().flex_none().text_color(rgb(0xa2372b)).child(limit))
            })
            .child(save)
            .into_any_element()
    }
}

impl Render for Recall {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut header = h_flex().flex_none().justify_between().gap_1();
        if !matches!(self.mode, Mode::Find) {
            header = header.child(
                Button::new("v3-recall-back")
                    .ghost()
                    .label(tr!("v3-back-search"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.mode = Mode::Find;
                        this.error = None;
                        cx.notify();
                    })),
            );
        }
        let content = match &self.mode {
            Mode::Find => {
                let draft = !self.title.read(cx).value().is_empty()
                    || !self.body.read(cx).value().is_empty();
                header = header
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_semibold()
                            .child(tr!("v3-memory")),
                    )
                    .child(
                        Button::new("v3-recall-new")
                            .ghost()
                            .disabled(self.busy)
                            .label(if draft {
                                tr!("v3-memo-more")
                            } else {
                                tr!("v3-add-memo")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mode = Mode::Compose;
                                this.error = None;
                                cx.notify();
                            })),
                    );
                self.find(cx)
            }
            Mode::Compose => self.compose(cx),
            Mode::Detail {
                caption,
                text,
                copied,
            } => {
                header = header.child(
                    Button::new("v3-recall-copy")
                        .ghost()
                        .label(if *copied {
                            tr!("v3-copied")
                        } else {
                            tr!("v3-copy-all")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Mode::Detail { text, copied, .. } = &mut this.mode {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                                *copied = true;
                                cx.notify();
                            }
                        })),
                );
                v_flex()
                    .id("v3-recall-detail")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .whitespace_normal()
                    .child(
                        div()
                            .mb_2()
                            .flex_none()
                            .text_color(rgb(GREEN))
                            .font_semibold()
                            .child(caption.clone()),
                    )
                    .child(div().flex_none().child(text.clone()))
                    .into_any_element()
            }
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p_3()
            .gap_3()
            .bg(rgb(0xffffff))
            .text_color(rgb(INK))
            .text_size(px(14.))
            .line_height(px(21.))
            .child(header)
            .when(self.busy, |d| {
                d.child(div().text_color(rgb(MUTED)).child(tr!("v3-processing")))
            })
            .when_some(self.error.clone(), |d, err| {
                d.child(div().text_color(rgb(0xa2372b)).child(err))
            })
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_v3::{Phase, Turn};

    #[test]
    fn imported_conversation_and_local_note_keep_the_full_text() -> anyhow::Result<()> {
        let remote = tempfile::tempdir()?;
        let local = tempfile::tempdir()?;
        let home = local.path();
        let turn = Turn {
            id: "question".into(),
            phase: Phase::Done,
            message: "何色にする？".into(),
            reply: format!("{}深緑がいい。", "春。".repeat(120)),
            ..Default::default()
        };
        memory::remember(remote.path(), "表紙.yu", &turn)?;
        let records = memory::export(remote.path(), &memory::ids(remote.path())?)?;
        memory::import(home, &records)?;
        let Reply::Results(items) = execute(home, Request::Search("表紙 深緑".into()))? else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        let Reply::Detail { caption, text, .. } =
            execute(home, Request::Read(items[0].id.clone()))?
        else {
            panic!()
        };
        assert!(caption.contains("表紙.yu"));
        assert_eq!(text, format!("{}\n\n{}", turn.message, turn.reply));
        let Reply::Detail { text, saved, .. } =
            execute(home, Request::Save("色見本".into(), "深緑\n薄緑".into()))?
        else {
            panic!()
        };
        assert!(saved);
        assert_eq!(text, "色見本\n\n深緑\n薄緑");
        let Reply::Results(items) = execute(home, Request::Search("深緑".into()))? else {
            panic!()
        };
        assert_eq!(items.len(), 2);
        assert!(items
            .iter()
            .any(|item| item.file.is_none() && item.title == "色見本"));
        assert!(execute(home, Request::Save(String::new(), "　".into())).is_err());
        assert_eq!(memory::ids(home)?.len(), 2);
        Ok(())
    }
}
