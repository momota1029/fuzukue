//! Explicit, per-tab Yulang execution beside the unsaved source.
mod engine;
mod view;

use std::time::Duration;

use engine::{Engine, Frame, Node};
use gpui_kit::component::input::EditorState;
use smol::channel;

use super::*;

pub(super) fn configured() -> bool {
    engine::binary().is_some()
}

enum Request {
    Reload,
    Click { revision: u64, id: String },
}

pub(super) struct Panel {
    frame: Option<Frame>,
    editors: HashMap<String, Entity<EditorState>>,
    scroll: ScrollHandle,
    source_error: Option<String>,
    action_error: Option<String>,
    disconnected: Option<String>,
    loading: bool,
    dirty: bool,
    send: channel::Sender<Request>,
    _task: Task<()>,
}

impl Panel {
    // At most one click and one subsequent reload can be waiting. Read the
    // latest rope when ready to send, instead of copying text on each edit.
    pub(super) fn edited(&mut self) {
        if !self.dirty && self.disconnected.is_none() {
            self.dirty = self.send.try_send(Request::Reload).is_ok();
        }
    }

    fn busy(&self) -> bool {
        self.loading || self.dirty || self.disconnected.is_some()
    }

    fn click(&mut self, revision: u64, id: String) {
        if !self.busy() && self.frame.as_ref().is_some_and(|f| f.revision == revision) {
            self.loading = self.send.try_send(Request::Click { revision, id }).is_ok();
        }
    }

    fn finish(
        &mut self,
        reload: bool,
        result: anyhow::Result<Result<Frame, String>>,
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        self.loading = false;
        self.action_error = None;
        match result {
            Err(err) => self.disconnected = Some(format!("{err:#}")),
            Ok(Err(message)) if reload => self.source_error = Some(message),
            Ok(Err(message)) => self.action_error = Some(message),
            Ok(Ok(frame)) => {
                // The child retains this version even if the next draft is
                // invalid. Keep its controls and revision together.
                if reload {
                    self.source_error = None;
                }
                self.refresh_editors(&frame.screen, window, cx);
                self.frame = Some(frame);
            }
        }
        cx.notify();
    }
}

impl Viewer {
    fn app_mut(&mut self) -> Option<&mut Panel> {
        self.workspace.as_mut()?.yumark_app.as_mut()
    }

    pub(super) fn toggle_yumark_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.app_mut().is_some();
        self.close_yumark(window, cx);
        if !open {
            let Some(path) = engine::binary() else { return };
            let (send, requests) = channel::bounded(2);
            let task = cx.spawn_in(window, async move |viewer, cx| {
                let mut engine = None;
                while let Ok(request) = requests.recv().await {
                    let reload = matches!(request, Request::Reload);
                    let source = if reload {
                        if engine.is_some() {
                            smol::Timer::after(Duration::from_millis(85)).await;
                        }
                        let Ok(Some(text)) = viewer.update(cx, |this, cx| {
                            let w = this.workspace.as_mut()?;
                            let panel = w.yumark_app.as_mut()?;
                            panel.dirty = false;
                            panel.loading = true;
                            Some(w.source_input()?.read(cx).text().clone())
                        }) else {
                            break;
                        };
                        Some(text)
                    } else {
                        None
                    };
                    let binary = path.clone();
                    let (session, result) = cx
                        .background_spawn(async move {
                            let result = async {
                                let session = match &mut engine {
                                    Some(session) => session,
                                    None => engine.insert(Engine::start(&binary)?),
                                };
                                match request {
                                    Request::Reload => {
                                        session.reload(&source.unwrap().to_string()).await
                                    }
                                    Request::Click { revision, id } => {
                                        session.click(revision, &id).await
                                    }
                                }
                            }
                            .await;
                            (engine, result)
                        })
                        .await;
                    engine = session;
                    let failed = result.is_err();
                    if requests.is_closed()
                        || viewer
                            .update_in(cx, |this, window, cx| {
                                if let Some(panel) = this.app_mut() {
                                    panel.finish(reload, result, window, cx);
                                }
                            })
                            .is_err()
                        || failed
                    {
                        break;
                    }
                }
            });
            let mut panel = Panel {
                frame: None,
                editors: HashMap::new(),
                scroll: ScrollHandle::new(),
                source_error: None,
                action_error: None,
                disconnected: None,
                loading: false,
                dirty: false,
                send,
                _task: task,
            };
            panel.edited();
            self.workspace.as_mut().unwrap().yumark_app = Some(panel);
        }
        if let Some(focus) = self.edit_focus(cx) {
            focus.focus(window, cx);
        }
        cx.notify();
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Viewer {
    pub(crate) fn shot_app_selection(&self, id: &str, cx: &App) -> Option<String> {
        let panel = self.workspace.as_ref()?.yumark_app.as_ref()?;
        let editor = panel.editors.get(id)?.read(cx);
        editor
            .value()
            .get(editor.selected_range())
            .map(str::to_owned)
    }

    pub(crate) fn shot_app_revision(&self) -> Option<u64> {
        let app = self.workspace.as_ref()?.yumark_app.as_ref()?;
        Some(app.frame.as_ref()?.revision)
    }

    pub(crate) fn shot_app_error(&self) -> Option<&str> {
        let app = self.workspace.as_ref()?.yumark_app.as_ref()?;
        app.disconnected
            .as_deref()
            .or(app.source_error.as_deref())
            .or(app.action_error.as_deref())
    }

    pub(crate) fn shot_app_text(&self, id: &str) -> Option<&str> {
        fn find<'a>(nodes: &'a [Node], id: &str) -> Option<&'a str> {
            nodes.iter().find_map(|n| match n {
                Node::Button { id: key, title, .. } if key == id => Some(title.as_str()),
                Node::Editor { id: key, value } if key == id => Some(value.as_str()),
                Node::Column { children, .. } | Node::Row { children, .. } => find(children, id),
                _ => None,
            })
        }
        let app = self.workspace.as_ref()?.yumark_app.as_ref()?;
        find(&app.frame.as_ref()?.screen, id)
    }
}
