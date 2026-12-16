use super::*;
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy)]
pub enum Alignment {
    Left,
    Center,
    Right,
    Top,
    Middle,
    Bottom,
}

/// Each successful change is one undo step, including custom transactions.
/// The two history queues together hold at most 50 steps or 64 MiB.
pub struct Editor {
    deck: Deck,
    past: VecDeque<String>,
    future: VecDeque<String>,
}

fn push(queue: &mut VecDeque<String>, json: String, other: &VecDeque<String>) {
    queue.push_back(json);
    let mut bytes: usize = queue.iter().chain(other).map(String::len).sum();
    while bytes > 64 * 1024 * 1024 || queue.len() + other.len() > 50 {
        bytes -= queue.pop_front().unwrap().len();
    }
}

fn position<T>(values: &[T], test: impl Fn(&T) -> bool) -> Result<usize> {
    values
        .iter()
        .position(test)
        .context("unknown slide or item id")
}
fn reorder<T>(values: &mut Vec<T>, from: usize, to: usize) -> Result<()> {
    ensure!(to < values.len(), "destination index out of range");
    let v = values.remove(from);
    values.insert(to, v);
    Ok(())
}

impl Editor {
    pub fn new(deck: Deck) -> Result<Self> {
        to_json(&deck)?;
        Ok(Self {
            deck,
            past: VecDeque::new(),
            future: VecDeque::new(),
        })
    }
    pub fn deck(&self) -> &Deck {
        &self.deck
    }
    pub fn into_deck(self) -> Deck {
        self.deck
    }
    pub fn change(&mut self, edit: impl FnOnce(&mut Deck) -> Result<()>) -> Result<()> {
        let mut next = self.deck.clone();
        edit(&mut next)?;
        to_json(&next)?;
        if next != self.deck {
            self.future.clear();
            push(
                &mut self.past,
                serde_json::to_string(&self.deck)?,
                &self.future,
            );
            self.deck = next;
        }
        Ok(())
    }
    pub fn undo(&mut self) -> Result<bool> {
        let Some(json) = self.past.back() else {
            return Ok(false);
        };
        let previous = parse(json)?;
        self.past.pop_back();
        push(
            &mut self.future,
            serde_json::to_string(&self.deck)?,
            &self.past,
        );
        self.deck = previous;
        Ok(true)
    }
    pub fn redo(&mut self) -> Result<bool> {
        let Some(json) = self.future.back() else {
            return Ok(false);
        };
        let next = parse(json)?;
        self.future.pop_back();
        push(
            &mut self.past,
            serde_json::to_string(&self.deck)?,
            &self.future,
        );
        self.deck = next;
        Ok(true)
    }
    pub fn add_slide(&mut self, slide: Slide) -> Result<()> {
        self.change(|d| {
            d.slides.push(slide);
            Ok(())
        })
    }
    pub fn remove_slide(&mut self, id: &str) -> Result<()> {
        self.change(|d| {
            let i = position(&d.slides, |s| s.id == id)?;
            d.slides.remove(i);
            Ok(())
        })
    }
    pub fn reorder_slide(&mut self, id: &str, to: usize) -> Result<()> {
        self.change(|d| {
            let i = position(&d.slides, |s| s.id == id)?;
            reorder(&mut d.slides, i, to)
        })
    }
    fn items(
        &mut self,
        slide: &str,
        edit: impl FnOnce(&mut Vec<Item>) -> Result<()>,
    ) -> Result<()> {
        self.change(|d| {
            edit(
                &mut d
                    .slides
                    .iter_mut()
                    .find(|s| s.id == slide)
                    .context("unknown slide")?
                    .items,
            )
        })
    }
    pub fn add_item(&mut self, slide: &str, item: Item) -> Result<()> {
        self.items(slide, |v| {
            v.push(item);
            Ok(())
        })
    }
    pub fn remove_item(&mut self, slide: &str, id: &str) -> Result<()> {
        self.items(slide, |v| {
            let i = position(v, |item| item.id == id)?;
            v.remove(i);
            Ok(())
        })
    }
    pub fn reorder_item(&mut self, slide: &str, id: &str, to: usize) -> Result<()> {
        self.items(slide, |v| {
            let i = position(v, |item| item.id == id)?;
            reorder(v, i, to)
        })
    }
    fn selection(
        &mut self,
        slide: &str,
        ids: &[&str],
        edit: impl FnOnce(Vec<&mut Item>),
    ) -> Result<()> {
        self.items(slide, |items| {
            ensure!(
                !ids.is_empty() && ids.len() <= items.len(),
                "invalid selection size"
            );
            let set: HashSet<_> = ids.iter().copied().collect();
            let selected: Vec<_> = items
                .iter_mut()
                .filter(|i| set.contains(i.id.as_str()))
                .collect();
            ensure!(selected.len() == ids.len(), "unknown or repeated item id");
            edit(selected);
            Ok(())
        })
    }
    pub fn move_items(&mut self, slide: &str, ids: &[&str], dx: f64, dy: f64) -> Result<()> {
        self.selection(slide, ids, |items| {
            for i in items {
                i.x += dx;
                i.y += dy;
            }
        })
    }
    /// Scale unrotated rectangles about the selection's upper left corner.
    pub fn scale_items(&mut self, slide: &str, ids: &[&str], sx: f64, sy: f64) -> Result<()> {
        self.selection(slide, ids, |items| {
            let [x, y, _, _] = bounds(&items);
            for i in items {
                i.x = x + (i.x - x) * sx;
                i.y = y + (i.y - y) * sy;
                i.w *= sx;
                i.h *= sy;
            }
        })
    }
    pub fn align_items(&mut self, slide: &str, ids: &[&str], alignment: Alignment) -> Result<()> {
        self.selection(slide, ids, |items| {
            let [l, t, r, b] = bounds(&items);
            for i in items {
                match alignment {
                    Alignment::Left => i.x = l,
                    Alignment::Center => i.x = (l + r - i.w) / 2.,
                    Alignment::Right => i.x = r - i.w,
                    Alignment::Top => i.y = t,
                    Alignment::Middle => i.y = (t + b - i.h) / 2.,
                    Alignment::Bottom => i.y = b - i.h,
                }
            }
        })
    }
    /// Assign a group, or pass the empty string to ungroup.
    pub fn group_items(&mut self, slide: &str, ids: &[&str], group: &str) -> Result<()> {
        if !group.is_empty() {
            id(group)?;
        }
        self.selection(slide, ids, |items| {
            for i in items {
                i.group = group.into();
            }
        })
    }
    pub fn crop(&mut self, slide: &str, item: &str, crop: Option<[f64; 4]>) -> Result<()> {
        self.selection(slide, &[item], |mut items| items[0].crop = crop)
    }
}

fn bounds(items: &[&mut Item]) -> [f64; 4] {
    items.iter().fold(
        [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
        |[l, t, r, b], i| [l.min(i.x), t.min(i.y), r.max(i.x + i.w), b.max(i.y + i.h)],
    )
}
