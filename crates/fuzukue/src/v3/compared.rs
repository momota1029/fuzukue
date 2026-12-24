//! One comparison per version of the editor, including uncommitted IME input.
use ropey::{extra::esoterica::ropes_are_instances, Rope};
use std::cell::RefCell;

/// One instance per immutable reference text. Clear when replacing the text.
#[derive(Default)]
pub(crate) struct Compared(RefCell<Option<(Rope, bool)>>);

impl Compared {
    pub fn clear(&mut self) {
        *self.0.get_mut() = None;
    }

    pub fn remember(&mut self, rope: &Rope) {
        *self.0.get_mut() = Some((rope.clone(), true));
    }

    pub fn matches(&self, rope: &Rope, expected: &str) -> bool {
        if let Some((saved, result)) = self.0.borrow().as_ref() {
            if ropes_are_instances(rope, saved) {
                return *result;
            }
        }
        let result = rope == expected;
        *self.0.borrow_mut() = Some((rope.clone(), result));
        result
    }
}

#[test]
fn changes_with_the_same_length_and_undo() {
    let mut check = Compared::default();
    let first = Rope::from_str("本文");
    let second = Rope::from_str("原文");
    assert!(check.matches(&first, "本文"));
    assert!(check.matches(&first.clone(), "本文"));
    assert!(!check.matches(&second, "本文"));
    assert!(!check.matches(&second.clone(), "本文"));
    assert!(check.matches(&first, "本文"));
    check.clear();
    assert!(!check.matches(&first, "原文"));
}
