//! Shared insertion command for raw TeX/Markdown and the SudaRe manuscript.
use super::*;

impl Viewer {
    pub(super) fn insert_citation(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        // Future picker targets Workspace::source_input() or the active
        // manuscript_input(). Leave selection, drafts and undo history untouched.
    }
}
