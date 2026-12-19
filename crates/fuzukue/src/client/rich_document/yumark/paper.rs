//! The existing editor remains the only input handler, including during
//! composition. The page has no second text buffer or undo history.
use std::cell::Cell;

use gpui_kit::{base::ElementExt as _, rgba, KeyDownEvent, MouseDownEvent};

use super::mapping::{hit, Kind};
use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
    pub(super) range: Range<usize>,
    pub(super) head: usize,
}

pub(super) struct Reveal {
    pub range: Range<usize>,
    pub(super) source: String,
}

impl Reveal {
    // Accept edits only wholly inside the displayed expression. This also
    // handles replacements, composition commits and undo in a single step.
    fn changed(&mut self, text: String) -> bool {
        let prefix = &self.source[..self.range.start];
        let suffix = &self.source[self.range.end..];
        if text.len() <= prefix.len() + suffix.len()
            || !text.starts_with(prefix)
            || !text.ends_with(suffix)
        {
            return false;
        }
        self.range.end = text.len() - suffix.len();
        self.source = text;
        true
    }

    fn contains(&self, selection: &Range<usize>) -> bool {
        self.range.start <= selection.start && selection.end <= self.range.end
    }
}

impl Preview {
    pub(super) fn ready(&self) -> bool {
        self.drag.is_none()
            && !self.holding
            && !self.pending
            && self.error.is_none()
            && self.page.is_some()
            && self.export.is_none()
    }

    pub(super) fn sheet(&self, page: &Page, cx: &Context<Viewer>) -> impl IntoElement {
        let size = page.image.size(0);
        let area = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let record = area.clone();
        let request = self.requested;
        let generation = self.draft.generation;
        let mut sheet = div()
            .id("yumark-sheet")
            .relative()
            .map(|sheet| {
                if self.actual_size {
                    sheet.w(px(page.width_pt * 96. / 72.))
                } else {
                    sheet.w_full()
                }
            })
            .aspect_ratio(size.width.0 as f32 / size.height.0 as f32)
            .shadow_sm()
            .child(
                img(self
                    .drag
                    .as_ref()
                    .and_then(placement::Motion::image)
                    .unwrap_or(&page.image)
                    .clone())
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain),
            );
        if !page.slides.is_empty() {
            let drop_area = area.clone();
            sheet = sheet.on_drop(cx.listener(
                move |this, paths: &gpui_kit::ExternalPaths, window, cx| {
                    // This drop belongs to the slide, never the surrounding chat.
                    cx.stop_propagation();
                    if let Some(bounds) = drop_area.get() {
                        this.drop_picture((request, generation), paths.paths(), bounds, window, cx);
                    }
                },
            ));
        }
        let sites = if let Some(local) = &self.local {
            sheet = sheet.child(ink::overlay(page.image.clone(), local.ops.clone()));
            &local.sites
        } else if self.drag.is_some()
            || self.ready()
            || (self.holding
                && self
                    .reveal
                    .as_ref()
                    .is_some_and(|r| r.source == page.source.as_ref()))
        {
            &page.sites
        } else {
            return sheet;
        };
        if self.drag.is_some()
            || (self.ready()
                && page.features.place
                && page.area.as_ref().is_some_and(|a| !a.panels.is_empty()))
        {
            sheet = sheet.child(placement::capture(area.clone(), cx));
            if self.drag.is_none() && self.reveal.is_none() {
                // Give direct objects a move cursor without drawing persistent
                // boxes over the presentation or intercepting ordinary clicks.
                for panel in page
                    .area
                    .iter()
                    .flat_map(|area| &area.panels)
                    .filter(|p| p.page == page.index)
                {
                    sheet = sheet.child(
                        div()
                            .absolute()
                            .left(relative(panel.x as f32 / page.width_pt))
                            .top(relative(panel.y as f32 / page.height_pt))
                            .w(relative(panel.width as f32 / page.width_pt))
                            .h(relative(panel.height as f32 / page.height_pt))
                            .map(|layer| {
                                if panel.source.as_ref().is_some_and(|s| s.movable()) {
                                    layer.cursor_move()
                                } else {
                                    layer.cursor_text()
                                }
                            }),
                    );
                }
            }
        }
        sheet = sheet
            .cursor_text()
            .on_prepaint(move |bounds, _, _| record.set(Some(bounds)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let Some(bounds) = area.get() else { return };
                    window.prevent_default();
                    if !window.has_marked_text(cx) {
                        this.press_paper((request, generation), event, bounds, window, cx);
                    }
                }),
            );
        if let Some(drag) = &self.drag {
            return sheet.cursor_move().children(drag.outline(page));
        }
        let Some(selected) = &self.selected else {
            return sheet;
        };
        let mut caret = None;
        for site in sites {
            if site.kind == Kind::Embedding {
                continue;
            }
            let span = &site.range;
            if span.start == selected.head || (span.end == selected.head && caret.is_none()) {
                caret = Some(site);
            }
            let marked = !selected.range.is_empty()
                && span.start < selected.range.end
                && selected.range.start < span.end;
            if marked || site.kind == Kind::Spelling {
                sheet = sheet.child(
                    div()
                        .absolute()
                        .left(relative(site.left))
                        .top(relative(site.top))
                        .w(relative(site.right - site.left))
                        .h(relative(site.bottom - site.top))
                        .bg(rgba(if marked { 0x2977ef68 } else { 0x2977ef1e })),
                );
            }
        }
        if let Some(site) = caret {
            let x = if selected.head == site.range.start {
                site.left
            } else {
                site.right
            };
            sheet = sheet.child(
                div()
                    .id("yumark-caret")
                    .absolute()
                    .left(relative(x))
                    .top(relative(site.top))
                    .w(px(1.5))
                    .h(relative(site.bottom - site.top))
                    .bg(rgb(0x1463d0)),
            );
        }
        sheet
    }
}

impl Viewer {
    pub(super) fn click_paper(
        &mut self,
        frame: (Request, u64),
        (x, y): (f32, f32),
        extend: bool,
        command: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(input) = workspace.source_input().cloned() else {
            return;
        };
        let Some(preview) = &mut workspace.yumark else {
            return;
        };
        if (preview.requested, preview.draft.generation) != frame
            || (!preview.ready() && preview.local.is_none() && !preview.holding)
        {
            return;
        }
        let page = preview.page.as_ref().unwrap();
        let (sites, source) = preview
            .local
            .as_ref()
            .map(|p| (&p.sites, p.source.as_str()))
            .unwrap_or((&page.sites, page.source.as_ref()));
        let (span, kind, left_half) = if let Some(span) = command {
            (span, Kind::Embedding, true)
        } else {
            let Some(site) = hit(sites, x, y) else { return };
            (
                site.range.clone(),
                site.kind,
                x < (site.left + site.right) / 2.,
            )
        };
        let editor = input.read(cx);
        if editor.text() != source {
            return;
        }
        let old = preview.reveal.as_ref().map(|r| r.range.clone());
        let mut next = None;
        let anchor = if extend {
            let selection = editor.selected_range();
            Some(if editor.is_selection_reversed() {
                selection.end
            } else {
                selection.start
            })
        } else {
            None
        };
        let selection = if kind == Kind::Embedding && anchor.is_none() {
            if page.features.reveal {
                let text = &source[span.clone()];
                let at = span.start
                    + if text.starts_with("$$") {
                        2
                    } else {
                        text.chars().next().map_or(0, char::len_utf8)
                    };
                next = Some(Reveal {
                    range: span,
                    source: source.to_string(),
                });
                Selection {
                    range: at..at,
                    head: at,
                }
            } else {
                Selection {
                    head: span.start,
                    range: span,
                }
            }
        } else {
            let head = if left_half { span.start } else { span.end };
            let anchor = anchor.unwrap_or(head);
            let range = anchor.min(head)..anchor.max(head);
            if kind == Kind::Spelling && preview.reveal.as_ref().is_some_and(|r| r.contains(&range))
            {
                next = preview.reveal.take();
            }
            Selection { range, head }
        };
        let changed = old.as_ref() != next.as_ref().map(|r| &r.range);
        if changed {
            preview.holding = false;
        }
        preview.reveal = next;
        preview.selected = Some(selection.clone());
        input.update(cx, |state, cx| {
            state.set_selected_range_with_direction(
                selection.range.clone(),
                selection.head == selection.range.start,
                cx,
            );
            state.focus(window, cx);
        });
        if changed {
            preview.edited();
        } else if preview.holding && preview.draft.deferred.is_none() {
            preview.queue_draft();
        }
        cx.notify();
    }

    pub(super) fn sync_paper(&mut self, changed: bool, cx: &mut Context<Self>) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(input) = workspace.source_input().cloned() else {
            return;
        };
        let Some(preview) = &mut workspace.yumark else {
            return;
        };
        let Some(previous) = &preview.selected else {
            return;
        };
        let input = input.read(cx);
        let selection = Selection {
            range: input.selected_range(),
            head: input.cursor(),
        };
        if !changed && previous == &selection {
            return;
        }
        if let Some(reveal) = &mut preview.reveal {
            if !changed && input.text() != reveal.source.as_str() {
                // InputEvent::Change owns rebasing after a document edit.
                return;
            }
            if (changed && !reveal.changed(input.text().to_string()))
                || !reveal.contains(&selection.range)
            {
                preview.reveal = None;
                if !changed {
                    preview.edited();
                }
            }
        }
        if changed {
            preview.holding = preview.reveal.is_some();
            if preview.holding {
                preview.pending = false;
                preview.error = None;
                preview.message = None;
                preview.export = None;
            }
            preview.local = preview.page.as_ref().and_then(|page| {
                reflow::project(
                    page,
                    input.text().to_string(),
                    selection.head,
                    preview.reveal.as_ref().map(|r| r.range.clone()),
                )
            });
        }
        preview.selected = Some(selection);
        if preview.holding && (changed || preview.draft.deferred.is_none()) {
            preview.queue_draft();
        }
        cx.notify();
    }

    pub(in crate::rich_document) fn escape_paper(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "escape" || window.has_marked_text(cx) {
            return;
        }
        let Some(preview) = self.yumark_mut() else {
            return;
        };
        if let Some(drag) = preview.drag.take() {
            drag.dispose(window, cx);
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if preview.selected.take().is_some() {
            if preview.reveal.take().is_some() {
                preview.edited();
            }
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_edits_inside_the_open_expression_extend_it() {
        let mut active = Reveal {
            source: "前$x$後".into(),
            range: 3..6,
        };
        assert!(active.changed("前$x+例$後".into()));
        assert_eq!(active.range, 3..10);
        assert!(active.contains(&(4..9)));
        assert!(!active.contains(&(1..5)));
        assert!(active.changed("前$x$後".into()));
        assert_eq!(active.range, 3..6);
        assert!(!active.changed("前後".into()));
        assert!(!active.changed("前$x$他".into()));
        assert!(!active.changed("挿入前$x$後".into()));
    }
}
