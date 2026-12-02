//! Source-coordinate navigation for a lossless math syntax tree.

use crate::{SourceEdit, SourceRange};

/// The editing role of a child within its parent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MathRole {
    #[default]
    Atom,
    Syntax,
    Group,
    Numerator,
    Denominator,
    ScriptBase,
    Superscript,
    Subscript,
    MatrixRow,
    MatrixCell,
}

impl MathRole {
    fn tab_stop(self) -> bool {
        matches!(
            self,
            Self::Group
                | Self::Numerator
                | Self::Denominator
                | Self::Superscript
                | Self::Subscript
                | Self::MatrixCell
        )
    }
}

/// The source-owned part of a math parse tree. Children are in source order,
/// including syntax that occupies bytes but does not supply a navigation stop.
pub trait MathSyntax: Sized {
    fn span(&self) -> SourceRange;
    fn children(&self) -> &[Self];
    fn child_role(&self, index: usize) -> MathRole;

    /// Bytes inside this node's own group delimiters, if any.
    fn group_body(&self) -> Option<SourceRange> {
        None
    }
}

/// Structural caret movement within an open formula.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathMotion {
    Left,
    Right,
    Up,
    Down,
    NextSlot,
    PreviousSlot,
}

/// A formula's structural view over the original UTF-8 buffer.
pub struct MathEditor<'a, T> {
    source: &'a str,
    root: &'a T,
}

impl<'a, T: MathSyntax> MathEditor<'a, T> {
    pub fn new(source: &'a str, root: &'a T) -> Option<Self> {
        root.span().slice(source)?;
        Some(Self { source, root })
    }

    /// Move to a source byte boundary. The host can use ordinary editor movement
    /// if the formula has no destination in that direction.
    pub fn move_caret(&self, offset: usize, motion: MathMotion) -> Option<usize> {
        use MathMotion::*;
        if !contains(self.root.span(), SourceRange::new(offset, offset))
            || !self.source.is_char_boundary(offset)
        {
            return None;
        }

        if matches!(motion, Up | Down) {
            return self.vertical(offset, motion == Down);
        }
        let forward = matches!(motion, Right | NextSlot);
        let slots_only = matches!(motion, NextSlot | PreviousSlot);
        let mut best = None;
        visit(self.root, MathRole::Atom, &mut |node, role| {
            let span = node.span();
            let body = entry_range(node, role);
            let points = if slots_only {
                [role.tab_stop().then_some(body.start), None, None, None]
            } else {
                [
                    Some(span.start),
                    Some(span.end),
                    Some(body.start),
                    Some(body.end),
                ]
            };
            for point in points.into_iter().flatten() {
                if (forward && point > offset && best.is_none_or(|best| point < best))
                    || (!forward && point < offset && best.is_none_or(|best| point > best))
                {
                    best = Some(point);
                }
            }
        });
        best.filter(|&point| self.source.is_char_boundary(point))
    }

    /// Return the smallest structural extent that strictly encloses a selection.
    /// Required braced argument slots select their contents, preserving braces.
    pub fn expand_selection(&self, selection: SourceRange) -> Option<SourceRange> {
        selection.slice(self.source)?;
        if !contains(self.root.span(), selection) {
            return None;
        }
        let mut best: Option<SourceRange> = None;
        visit(self.root, MathRole::Atom, &mut |node, role| {
            let span = node.span();
            let body = entry_range(node, role);
            let extent = if matches!(
                role,
                MathRole::Numerator
                    | MathRole::Denominator
                    | MathRole::Superscript
                    | MathRole::Subscript
            ) {
                body
            } else if body != selection && contains(body, selection) {
                body
            } else {
                span
            };

            // Use source order to break ties when a caret touches both siblings.
            if extent != selection
                && contains(extent, selection)
                && best.is_none_or(|best| extent.end - extent.start < best.end - best.start)
            {
                best = Some(extent);
            }
        });
        best
    }

    /// Make a single replacement in the original buffer for a structural selection.
    pub fn replace_selection(
        &self,
        selection: SourceRange,
        replacement: String,
    ) -> Option<SourceEdit> {
        selection.slice(self.source)?;
        let mut found = false;
        visit(self.root, MathRole::Atom, &mut |node, role| {
            let body = entry_range(node, role);
            let argument = matches!(
                role,
                MathRole::Numerator
                    | MathRole::Denominator
                    | MathRole::Superscript
                    | MathRole::Subscript
            );
            found |= selection == body || (!argument && selection == node.span());
        });
        found.then_some(SourceEdit {
            range: selection,
            replacement,
        })
    }

    fn vertical(&self, offset: usize, down: bool) -> Option<usize> {
        // The innermost matching pair wins. Recurse only into nodes that own the caret.
        fn pair<T: MathSyntax>(
            node: &T,
            offset: usize,
            down: bool,
        ) -> Option<(SourceRange, SourceRange)> {
            let children = node.children();
            let point = SourceRange::new(offset, offset);
            let owned = |child: &T| contains(child.span(), point);
            for (index, child) in children.iter().enumerate() {
                if node.child_role(index) != MathRole::Syntax && owned(child) {
                    if let Some(found) = pair(child, offset, down) {
                        return Some(found);
                    }
                }
            }
            for (index, child) in children.iter().enumerate() {
                let role = node.child_role(index);
                if !owned(child) {
                    continue;
                }
                if role == MathRole::MatrixRow {
                    let rows = children.iter().enumerate().filter_map(|(i, row)| {
                        (node.child_role(i) == MathRole::MatrixRow).then_some(row)
                    });
                    let next = if down {
                        rows.filter(|row| row.span().start > child.span().start)
                            .next()
                    } else {
                        rows.filter(|row| row.span().start < child.span().start)
                            .last()
                    };

                    if let (Some(next), Some(column)) = (next, cells(child).position(owned)) {
                        let from = cells(child).nth(column)?.span();
                        let to = cells(next).nth(column)?.span();
                        return Some((from, to));
                    }
                }
                let targets = match (role, down) {
                    (MathRole::Numerator, true) => [MathRole::Denominator; 2],
                    (MathRole::Denominator, false) => [MathRole::Numerator; 2],
                    (MathRole::Superscript, true) => [MathRole::Subscript, MathRole::ScriptBase],
                    (MathRole::Subscript, false) => [MathRole::Superscript, MathRole::ScriptBase],
                    (MathRole::ScriptBase, true) => [MathRole::Subscript; 2],
                    (MathRole::ScriptBase, false) => [MathRole::Superscript; 2],
                    _ => continue,
                };
                for target in targets {
                    if let Some((_, sibling)) = children
                        .iter()
                        .enumerate()
                        .find(|(i, _)| node.child_role(*i) == target)
                    {
                        return Some((entry_range(child, role), entry_range(sibling, target)));
                    }
                }
            }
            None
        }
        let (from, to) = pair(self.root, offset, down)?;
        let column = self
            .source
            .get(from.start..offset.clamp(from.start, from.end))?
            .chars()
            .count();
        let target = to
            .slice(self.source)?
            .char_indices()
            .nth(column)
            .map_or(to.end, |(byte, _)| to.start + byte);
        (target != offset).then_some(target)
    }
}

fn cells<T: MathSyntax>(row: &T) -> impl Iterator<Item = &T> {
    row.children()
        .iter()
        .enumerate()
        .filter_map(|(i, cell)| (row.child_role(i) == MathRole::MatrixCell).then_some(cell))
}

fn contains(outer: SourceRange, inner: SourceRange) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn entry_range<T: MathSyntax>(node: &T, role: MathRole) -> SourceRange {
    // The script parser wraps each argument in a source-ordered role node.
    let group = node.group_body().or_else(|| {
        matches!(role, MathRole::Superscript | MathRole::Subscript)
            .then(|| node.children().iter().find_map(MathSyntax::group_body))
            .flatten()
    });
    group.unwrap_or_else(|| node.span())
}

fn visit<T: MathSyntax>(node: &T, role: MathRole, f: &mut impl FnMut(&T, MathRole)) {
    f(node, role);
    for (i, child) in node.children().iter().enumerate() {
        let child_role = node.child_role(i);
        if child_role == MathRole::Syntax {
            continue;
        }
        let child_role = if matches!(role, MathRole::Superscript | MathRole::Subscript)
            && child.group_body().is_some()
        {
            role
        } else {
            child_role
        };
        visit(child, child_role, f);
    }
}
