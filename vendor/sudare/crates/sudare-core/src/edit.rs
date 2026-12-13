use std::{error::Error, fmt};

use crate::{Snapshot, SourceRange};

/// A replacement expressed in coordinates of the buffer immediately before the edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceEdit {
    pub range: SourceRange,
    pub replacement: String,
}

impl SourceEdit {
    /// Applies an event to a host buffer. Validation precedes mutation.
    pub fn apply_to(&self, source: &mut String) -> Result<(), EditError> {
        self.range.validate(source)?;
        source.replace_range(self.range.start..self.range.end, &self.replacement);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    InvalidRange,
    InvalidCharBoundary,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRange => "range is reversed or outside the source",
            Self::InvalidCharBoundary => "range splits a UTF-8 character",
        })
    }
}

impl Error for EditError {}

impl SourceRange {
    pub(crate) fn validate(self, source: &str) -> Result<(), EditError> {
        if self.start > self.end || self.end > source.len() {
            return Err(EditError::InvalidRange);
        }
        if !source.is_char_boundary(self.start) || !source.is_char_boundary(self.end) {
            return Err(EditError::InvalidCharBoundary);
        }
        Ok(())
    }
}

impl Snapshot {
    /// Applies a validated edit and refreshes all derived syntax and diagnostics.
    pub fn apply_edit(&mut self, edit: &SourceEdit) -> Result<(), EditError> {
        edit.range.validate(self.source())?;
        if edit.range.slice(self.source()) != Some(edit.replacement.as_str()) {
            let revision = self.revision.next();
            self.source
                .replace_range(edit.range.start..edit.range.end, &edit.replacement);
            self.reparse(edit);
            self.revision = revision;
        }
        Ok(())
    }
}

/// A local edit buffer. Each effective edit, undo, or redo returns one replayable event.
pub struct EditBuffer {
    snapshot: Snapshot,
    undo: Vec<Change>,
    redo: Vec<Change>,
}

struct Change {
    forward: SourceEdit,
    inverse: SourceEdit,
}

impl EditBuffer {
    pub fn new(source: String) -> Self {
        Self {
            snapshot: Snapshot::parse(source),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn source(&self) -> &str {
        self.snapshot.source()
    }

    /// Returns the event after applying it. An unchanged replacement leaves history intact.
    pub fn apply(&mut self, edit: SourceEdit) -> Result<Option<SourceEdit>, EditError> {
        edit.range.validate(self.source())?;
        let original = edit.range.slice(self.source()).unwrap();
        if original == edit.replacement {
            return Ok(None);
        }
        let inverse = SourceEdit {
            range: SourceRange::new(edit.range.start, edit.range.start + edit.replacement.len()),
            replacement: original.to_owned(),
        };
        self.snapshot.apply_edit(&edit)?;
        self.redo.clear();
        self.undo.push(Change {
            forward: edit.clone(),
            inverse,
        });
        Ok(Some(edit))
    }

    /// Lets a source-mapped host validate a history operation before either stack moves.
    pub fn history_edit(&self, redo: bool) -> Option<&SourceEdit> {
        if redo {
            self.redo.last().map(|change| &change.forward)
        } else {
            self.undo.last().map(|change| &change.inverse)
        }
    }

    pub fn undo(&mut self) -> Option<SourceEdit> {
        let change = self.undo.pop()?;
        self.snapshot
            .apply_edit(&change.inverse)
            .expect("undo range matches the current document");
        let event = change.inverse.clone();
        self.redo.push(change);
        Some(event)
    }

    pub fn redo(&mut self) -> Option<SourceEdit> {
        let change = self.redo.pop()?;
        self.snapshot
            .apply_edit(&change.forward)
            .expect("redo range matches the current document");
        let event = change.forward.clone();
        self.undo.push(change);
        Some(event)
    }

    /// Replaces the document and clears history without producing an edit event.
    pub fn replace_document(&mut self, source: String) {
        let revision = self.snapshot.revision.next();
        *self = Self::new(source);
        self.snapshot.revision = revision;
    }
}
