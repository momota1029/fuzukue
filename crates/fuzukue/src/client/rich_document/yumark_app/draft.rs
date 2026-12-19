//! One active local draft per panel. Coalesce changes before copying the rope.
use super::*;
use gpui_kit::EntityInputHandler as _;

pub(super) struct Draft {
    pub id: String,
    pub action: String,
    pub input: Entity<EditorState>,
    generation: u64,
    pub failed: bool,
    // The last commit succeeded while a new IME preedit was in progress.
    // A real commit replaces this draft. Cancellation must not post twice.
    accepted: bool,
}

impl Node {
    pub(super) fn binding<'a>(nodes: &'a [Node], key: &str) -> Option<&'a str> {
        nodes.iter().find_map(|node| match node {
            Node::Editor { id, action, .. } if id == key => action.as_deref(),
            _ => node
                .children()
                .and_then(|children| Self::binding(children, key)),
        })
    }
}

impl Panel {
    pub(super) fn editable(&self, id: &str) -> bool {
        self.disconnected.is_none()
            && match &self.draft {
                Some(d) => d.id == id && self.bound(d),
                None => !self.loading && !self.dirty,
            }
    }

    pub(super) fn bound(&self, d: &Draft) -> bool {
        self.frame
            .as_ref()
            .and_then(|f| Node::binding(&f.screen, &d.id))
            == Some(&d.action)
    }

    pub(super) fn change(
        &mut self,
        id: &str,
        input: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        if self.editors.get(id) != Some(&input) || !self.editable(id) {
            return;
        }
        let Some(action) = self
            .frame
            .as_ref()
            .and_then(|f| Node::binding(&f.screen, id))
        else {
            return;
        };
        let generation = self.draft.as_ref().map_or(1, |d| d.generation + 1);
        self.draft = Some(Draft {
            id: id.into(),
            action: action.into(),
            input,
            generation,
            failed: false,
            accepted: false,
        });
        self.action_error = None;
        self.schedule_edit(window, cx);
        cx.notify();
    }

    pub(super) fn schedule_edit(&mut self, window: &mut Window, cx: &mut Context<Viewer>) {
        let number = self.number;
        self.debounce = Some(cx.spawn_in(window, async move |viewer, cx| {
            smol::Timer::after(Duration::from_millis(200)).await;
            loop {
                let again = viewer.update_in(cx, |v, window, cx| {
                    let Some(panel) = v.instance_mut(number) else {
                        return false;
                    };
                    let Some(d) = &panel.draft else { return false };
                    if panel.disconnected.is_some() || !panel.bound(d) {
                        return false;
                    }
                    if panel.loading || Self::composing(d, window, cx) {
                        return true;
                    }
                    if d.accepted {
                        panel.discard(window, cx);
                        return false;
                    }
                    let request = Request::Edit {
                        revision: panel.frame.as_ref().unwrap().revision,
                        id: d.id.clone(),
                        value: d.input.read(cx).text().to_string(),
                        generation: d.generation,
                    };
                    panel.loading = panel.send.try_send(request).is_ok();
                    cx.notify();
                    false
                });
                if !matches!(again, Ok(true)) {
                    break;
                }
                smol::Timer::after(Duration::from_millis(50)).await;
            }
        }));
    }

    fn composing(d: &Draft, window: &mut Window, cx: &mut Context<Viewer>) -> bool {
        d.input
            .update(cx, |e, cx| e.marked_text_range(window, cx).is_some())
    }

    pub(super) fn finish_edit(
        &mut self,
        generation: u64,
        accepted: bool,
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        let Some(d) = &mut self.draft else { return };
        if d.generation != generation {
            return;
        }
        if accepted && Self::composing(d, window, cx) {
            // Composition may have begun while the VM was processing the
            // preceding commit. Never replace marked text with the echo.
            d.accepted = true;
            self.schedule_edit(window, cx);
        } else if accepted {
            self.clear_draft();
        } else {
            d.failed = true;
        }
    }

    fn clear_draft(&mut self) {
        self.debounce = None;
        self.draft = None;
        if std::mem::take(&mut self.dirty) {
            self.edited();
        }
    }

    pub(super) fn discard(&mut self, window: &mut Window, cx: &mut Context<Viewer>) {
        if self.loading || self.draft.is_none() {
            return;
        }
        self.clear_draft();
        self.action_error = None;
        if let Some(frame) = self.frame.take() {
            self.refresh_editors(&frame.screen, window, cx);
            self.frame = Some(frame);
        }
        cx.notify();
    }
}
