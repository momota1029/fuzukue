use super::*;
use crate::research::{
    recent::{lookup_position, Place, Spot},
    Resource,
};
use gpui_kit::base::input::RopeExt as _;

impl Viewer {
    pub(crate) fn desk_ready(&self) -> bool {
        self.desk_revision().is_some()
    }

    pub(crate) fn desk_revision(&self) -> Option<&str> {
        self.remote
            .as_ref()
            .filter(|r| r.read_notice.is_none())?
            .revision
            .as_deref()
    }

    pub(in crate::rich_document) fn desk_input(&self) -> Option<&Entity<EditorState>> {
        self.remote
            .as_ref()?
            .view_text
            .as_ref()
            .or_else(|| self.workspace.as_ref()?.source_input())
    }

    pub(crate) fn desk_place(&self, cx: &App) -> Option<Place> {
        let remote = self.remote.as_ref()?;
        if !self.desk_ready()
            || self.rename_pending
            || self.tex_composing(cx)
            || remote.latest.is_some()
            || self.origin.is_some()
            || self.drag.is_some()
        {
            return None;
        }
        let spot = if let Some(pdf) = &remote.pdf {
            Spot::Pdf {
                anchor: pdf.read(cx).reading_position()?.into(),
            }
        } else if let Some(input) = self.desk_input() {
            let state = input.read(cx);
            Spot::Text {
                caret: state.cursor(),
                offset: state.scroll_offset().into(),
                line: Some(state.text().offset_to_point(state.cursor()).row + 1),
            }
        } else if self.is_tex() {
            let view = self.manuscript_input()?.read(cx);
            Spot::Manuscript {
                caret: view.selection().head.byte,
                offset: view.scroll_handle().offset().into(),
                projection: self.projection_fingerprint(cx)?,
            }
        } else {
            Spot::Body {
                offset: self.body.offset().into(),
            }
        };
        Some(Place {
            version: remote.revision.clone()?,
            spot,
        })
    }

    // Called on the first verified read only, or when that read finishes
    // assembling its includes. Never run this on a watch update or refocus.
    pub(in crate::rich_document) fn restore_desk_position(&mut self, cx: &mut Context<Self>) {
        if !self.desk_ready()
            || self.saving()
            || self.has_unsaved_changes(cx)
            || self.rename_pending
            || self.tex_composing(cx)
            || self.edit.is_some()
            || self.pending_jump.is_some()
            || self.origin.is_some()
        {
            return;
        }
        let Some(remote) = self.remote.as_ref() else {
            return;
        };
        let Some(version) = remote.revision.as_deref() else {
            return;
        };
        let item = Resource::File {
            file: remote.file.clone(),
        };
        let Some(spot) = lookup_position(remote.address, &item, version) else {
            return;
        };
        match spot {
            Spot::Text { caret, offset, .. } => {
                if let Some(input) = self.desk_input() {
                    input.update(cx, |state, cx| {
                        if state.value().is_char_boundary(caret) {
                            state.move_caret_to(caret, false, cx);
                            state.set_scroll_offset(offset.point(), cx);
                        }
                    });
                }
            }
            Spot::Pdf { anchor }
            | Spot::Reader {
                anchor: Some(anchor),
                ..
            } => {
                if let Some(pdf) = &remote.pdf {
                    pdf.update(cx, |p, cx| {
                        p.restore_reading_position(anchor.position(), cx)
                    });
                }
            }
            Spot::Manuscript {
                caret,
                offset,
                projection,
            } if self.is_tex() && self.desk_input().is_none() => {
                if let Some(view) = self.manuscript_input() {
                    if self.projection_fingerprint(cx).as_ref() == Some(&projection) {
                        view.update(cx, |v, cx| v.restore_position(caret, offset.point(), cx));
                    }
                } else if let Some(remote) = &mut self.remote {
                    remote.resume_manuscript = true;
                }
            }
            Spot::Body { offset } if self.desk_input().is_none() => {
                self.pending_restore = Some((Pane::Body, offset.point()));
            }
            _ => {}
        }
    }
}
