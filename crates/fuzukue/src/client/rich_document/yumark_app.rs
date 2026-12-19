//! One explicit Yulang process per workspace, all following the same unsaved source.
mod draft;
mod engine;
mod instances;
mod layout;
mod shared;
pub(super) use instances::Instances;
mod view;

use std::time::Duration;

use draft::Draft;
use engine::{Engine, Frame, Node};
use gpui_kit::component::input::EditorState;
use smol::channel;

use super::*;

pub(super) fn configured() -> bool {
    engine::binary().is_some()
}

enum Request {
    Reload,
    Click {
        revision: u64,
        id: String,
    },
    Edit {
        revision: u64,
        id: String,
        value: String,
        generation: u64,
    },
    Call {
        revision: u64,
        name: String,
        arguments: serde_json::Map<String, serde_json::Value>,
        ack: channel::Sender<Result<u64, ()>>,
    },
}

pub(super) struct Panel {
    number: u64,
    bundled_app: bool,
    source_open: bool,
    chat_pending: bool,
    selected_inbox: Option<String>,
    inbox_scroll: HashMap<String, ScrollHandle>,
    compact_inbox: bool,
    focus: gpui_kit::FocusHandle,
    frame: Option<Frame>,
    editors: HashMap<String, Entity<EditorState>>,
    scroll: ScrollHandle,
    source_error: Option<String>,
    action_error: Option<String>,
    disconnected: Option<String>,
    loading: bool,
    dirty: bool,
    session: Option<String>,
    draft: Option<Draft>,
    debounce: Option<Task<()>>,
    send: channel::Sender<Request>,
    _task: Task<()>,
}

impl Panel {
    // At most one action and one subsequent reload can be waiting. Read the
    // latest rope when ready to send, instead of copying text on each edit.
    pub(super) fn edited(&mut self) {
        if !self.dirty && self.disconnected.is_none() {
            // A pending edit belongs to the old command. Defer the new
            // source until that edit has been accepted or discarded.
            self.dirty = self.draft.is_some() || self.send.try_send(Request::Reload).is_ok();
        }
    }

    fn busy(&self) -> bool {
        self.loading || self.dirty || self.disconnected.is_some() || self.draft.is_some()
    }

    fn click(&mut self, revision: u64, id: String) {
        if !self.busy() && self.frame.as_ref().is_some_and(|f| f.revision == revision) {
            self.loading = self.send.try_send(Request::Click { revision, id }).is_ok();
        }
    }

    fn finish(
        &mut self,
        request: Request,
        result: anyhow::Result<Result<Frame, String>>,
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        let reload = matches!(request, Request::Reload);
        self.loading = false;
        let accepted = match &result {
            Ok(Ok(frame)) => Ok(frame.revision),
            _ => Err(()),
        };
        if let Request::Edit { generation, .. } = &request {
            self.finish_edit(*generation, accepted.is_ok(), window, cx);
        }
        self.action_error = None;
        match result {
            Err(err) => {
                self.session = None;
                self.disconnected = Some(format!("{err:#}"));
            }
            Ok(Err(message)) if reload => {
                self.session = None;
                self.source_error = Some(message);
            }
            Ok(Err(message)) => self.action_error = Some(message),
            Ok(Ok(frame)) => {
                // The child retains this version even if the next draft is
                // invalid. Keep its controls and revision together.
                if reload {
                    // A workspace chat can keep using this VM across edits and
                    // actions, but never reuse a handle from a previous program.
                    self.session = Some(format!("{:032x}", rand::random::<u128>()));
                    self.source_error = None;
                }
                self.update_inbox(&frame.screen);
                self.refresh_editors(&frame.screen, window, cx);
                self.frame = Some(frame);
            }
        }
        if let Request::Call { ack, .. } = request {
            let _ = ack.try_send(accepted);
        }
        cx.notify();
    }
}

impl Viewer {
    fn app(&self) -> Option<&Panel> {
        self.workspace
            .as_ref()?
            .yumark_app
            .as_ref()
            .map(Instances::active)
    }

    fn app_mut(&mut self) -> Option<&mut Panel> {
        self.workspace
            .as_mut()?
            .yumark_app
            .as_mut()
            .map(Instances::active_mut)
    }

    fn instance_mut(&mut self, number: u64) -> Option<&mut Panel> {
        self.workspace
            .as_mut()?
            .yumark_app
            .as_mut()?
            .get_mut(number)
    }

    pub(super) fn toggle_yumark_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.app().is_some();
        self.close_yumark(window, cx);
        if !open {
            self.start_workspace_app(window, cx);
        } else if let Some(focus) = self.edit_focus(cx) {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn start_workspace_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = engine::binary() else { return };
        let Some(workspace) = self.workspace.as_mut() else {
            return;
        };
        workspace.last_app_number += 1;
        let number = workspace.last_app_number;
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
                        let panel = w.yumark_app.as_mut()?.get_mut(number)?;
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
                let (session, request, result) = cx
                    .background_spawn(async move {
                        let result = async {
                            let session = match &mut engine {
                                Some(session) => session,
                                None => engine.insert(Engine::start(&binary)?),
                            };
                            match &request {
                                Request::Reload => {
                                    session.reload(&source.unwrap().to_string()).await
                                }
                                Request::Click { revision, id } => {
                                    session.click(*revision, id).await
                                }
                                Request::Edit {
                                    revision,
                                    id,
                                    value,
                                    ..
                                } => session.edit(*revision, id, value).await,
                                Request::Call {
                                    revision,
                                    name,
                                    arguments,
                                    ..
                                } => session.call(*revision, name, arguments).await,
                            }
                        }
                        .await;
                        (engine, request, result)
                    })
                    .await;
                engine = session;
                let failed = result.is_err();
                if requests.is_closed()
                    || viewer
                        .update_in(cx, |this, window, cx| {
                            if let Some(panel) = this.instance_mut(number) {
                                panel.finish(request, result, window, cx);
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
            number,
            bundled_app: self.bundled_app,
            source_open: false,
            chat_pending: false,
            selected_inbox: None,
            inbox_scroll: HashMap::new(),
            compact_inbox: false,
            focus: cx.focus_handle(),
            frame: None,
            editors: HashMap::new(),
            scroll: ScrollHandle::new(),
            source_error: None,
            action_error: None,
            disconnected: None,
            loading: false,
            dirty: false,
            session: None,
            draft: None,
            debounce: None,
            send,
            _task: task,
        };
        panel.edited();
        panel.focus.focus(window, cx);
        match &mut workspace.yumark_app {
            Some(all) => all.push(panel),
            empty => *empty = Some(Instances::new(panel)),
        }
        cx.notify();
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Viewer {
    pub(crate) fn shot_app_editor(&self, id: &str) -> Option<Entity<EditorState>> {
        self.app()?.editors.get(id).cloned()
    }

    pub(crate) fn shot_app_selection(&self, id: &str, cx: &App) -> Option<String> {
        let panel = self.app()?;
        let editor = panel.editors.get(id)?.read(cx);
        editor
            .value()
            .get(editor.selected_range())
            .map(str::to_owned)
    }

    pub(crate) fn shot_app_revision(&self) -> Option<u64> {
        let app = self.app()?;
        Some(app.frame.as_ref()?.revision)
    }

    pub(crate) fn shot_app_error(&self) -> Option<&str> {
        let app = self.app()?;
        app.disconnected
            .as_deref()
            .or(app.source_error.as_deref())
            .or(app.action_error.as_deref())
    }

    pub(crate) fn shot_app_text(&self, id: &str) -> Option<&str> {
        fn find<'a>(nodes: &'a [Node], id: &str) -> Option<&'a str> {
            nodes.iter().find_map(|n| match n {
                Node::Button { id: key, title, .. } if key == id => Some(title.as_str()),
                Node::Editor { id: key, value, .. } if key == id => Some(value.as_str()),
                _ => n.children().and_then(|children| find(children, id)),
            })
        }
        let app = self.app()?;
        find(&app.frame.as_ref()?.screen, id)
    }
}
