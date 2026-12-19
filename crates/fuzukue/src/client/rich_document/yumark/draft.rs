//! Coalesce temporary typesetting without submitting an unfinished command
//! to the compiler. Each request refers to one accepted reveal revision.
use std::{sync::Arc, time::Instant};

use super::paper::Selection;
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub due: Option<Instant>,
    pub generation: u64,
    pub deferred: Option<usize>,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub paused: bool,
}

pub(super) struct Ticket {
    request: Request,
    generation: u64,
    selection: Selection,
    source: Arc<str>,
    range: Range<usize>,
}

impl State {
    pub fn clear(&mut self) {
        self.due = None;
        self.generation += 1;
        self.deferred = None;
    }

    pub fn delay(&self) -> Duration {
        self.due.map_or(Duration::from_millis(55), |due| {
            due.saturating_duration_since(Instant::now())
        })
    }
}

impl Preview {
    pub(super) fn queue_draft(&mut self) {
        self.draft.clear();
        if self.holding
            && self.reveal.is_some()
            && self.page.as_ref().is_some_and(|page| {
                page.features.draft
                    && page
                        .sites
                        .iter()
                        .any(|site| site.kind == mapping::Kind::Spelling)
            })
        {
            self.draft.due = Some(Instant::now() + Duration::from_millis(105));
            let _ = self.wake.try_send(());
        }
    }

    pub(super) fn take_draft(&mut self) -> Option<Ticket> {
        let due = self.draft.due?;
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        if self.draft.paused {
            return None;
        }
        if due > Instant::now() {
            // More input arrived while the previous debounce was running.
            let _ = self.wake.try_send(());
            return None;
        }
        self.draft.due = None;
        if !self.holding {
            return None;
        }
        let active = self.reveal.as_ref()?;
        Some(Ticket {
            request: self.requested,
            generation: self.draft.generation,
            selection: self.selected.clone()?,
            source: active.source.as_str().into(),
            range: active.range.clone(),
        })
    }

    fn accepts(&self, ticket: &Ticket) -> bool {
        self.holding
            && self.requested == ticket.request
            && self.draft.generation == ticket.generation
            && self.selected.as_ref() == Some(&ticket.selection)
            && self.reveal.as_ref().is_some_and(|active| {
                active.range == ticket.range && active.source == ticket.source.as_ref()
            })
    }
}

impl Ticket {
    pub(super) async fn render(
        &self,
        session: &mut Engine,
        locale: Locale,
    ) -> anyhow::Result<Option<(Page, usize)>> {
        session
            .draft(
                self.request.revision,
                self.request.page,
                self.source.clone(),
                self.range.clone(),
                locale,
            )
            .await
    }

    pub(super) fn present(
        self,
        viewer: &mut Viewer,
        result: (Page, usize),
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        let Some(workspace) = &mut viewer.workspace else {
            return;
        };
        let Some(input) = workspace.source_input() else {
            return;
        };
        let input = input.read(cx);
        if input.text() != self.source.as_ref()
            || input.selected_range() != self.selection.range
            || input.cursor() != self.selection.head
        {
            return;
        }
        let Some(preview) = &mut workspace.yumark else {
            return;
        };
        if !preview.accepts(&self) {
            return;
        }
        let (page, runs) = result;
        preview.local = None;
        preview.draft.generation += 1;
        preview.draft.deferred = Some(runs);
        preview.page_revision = None;
        if let Some(old) = preview.page.replace(page) {
            cx.drop_image(old.image, Some(window));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::paper::Reveal;
    use super::*;

    #[test]
    fn only_the_open_expression_and_its_current_selection_accept_a_reply() {
        let (wake, _) = channel::bounded(1);
        let mut preview = Preview::new(wake, Task::ready(()), Tracking::default());
        preview.holding = true;
        preview.pending = false;
        preview.reveal = Some(Reveal {
            range: 0..3,
            source: "$x$".into(),
        });
        preview.selected = Some(Selection {
            range: 1..1,
            head: 1,
        });
        preview.draft.due = Some(Instant::now());
        let request = preview.take_draft().unwrap();
        assert!(preview.accepts(&request));
        preview.selected.as_mut().unwrap().head = 2;
        assert!(!preview.accepts(&request));
        preview.selected = Some(request.selection.clone());
        preview.reveal.as_mut().unwrap().source = "$y$".into();
        assert!(!preview.accepts(&request));
        preview.reveal.as_mut().unwrap().source = "$x$".into();
        preview.draft.clear();
        assert!(!preview.accepts(&request));
        preview.draft.due = Some(Instant::now());
        let request = preview.take_draft().unwrap();
        preview.reveal = None;
        preview.edited();
        assert!(!preview.accepts(&request));
        assert!(preview.pending && !preview.holding);
    }
}
