//! Stable shortcuts. There are no source mutation operations in this module.
use super::{new_id, Resource};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Card {
    Resource {
        resource: Resource,
    },
    Note {
        id: String,
    },
    Question {
        thread: String,
        id: String,
    },
    Result {
        thread: String,
        id: String,
        cursor: u64,
        result: String,
    },
}

impl From<Resource> for Card {
    fn from(resource: Resource) -> Self {
        Self::Resource { resource }
    }
}

impl Card {
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Resource { resource: a }, Self::Resource { resource: b }) => a.same(b),
            _ => self == other,
        }
    }
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    pub loose: Vec<Card>,
    pub groups: Vec<Group>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Group {
    pub id: String,
    pub name: String,
    pub cards: Vec<Card>,
}

#[derive(Clone)]
pub(super) enum Change {
    Pin(Card),
    Remove(Card),
    Place {
        card: Card,
        group: String,
        before: Option<Card>,
    },
    Step(Card, bool),
    Name(Option<String>, String),
    Reorder(String, bool),
    Dissolve(String),
    Bind(String, String),
}

impl Layout {
    pub fn decode(bytes: &[u8]) -> anyhow::Result<Self> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Current(Layout),
            Legacy(Vec<Resource>),
        }
        let layout = match serde_json::from_slice(bytes)? {
            Saved::Legacy(items) => Self {
                loose: items.into_iter().map(Card::from).collect(),
                groups: vec![],
            },
            Saved::Current(layout) => layout,
        };
        let mut ids = std::collections::HashSet::new();
        for group in &layout.groups {
            anyhow::ensure!(
                !group.id.is_empty() && ids.insert(&group.id) && valid_name(&group.name)
            );
        }
        Ok(layout)
    }

    pub fn sections(&self) -> impl Iterator<Item = (&str, &[Card])> {
        self.groups
            .iter()
            .map(|g| (g.id.as_str(), g.cards.as_slice()))
            .chain(std::iter::once(("", self.loose.as_slice())))
    }

    pub fn resources(&self) -> Vec<Resource> {
        self.sections()
            .flat_map(|(_, cards)| cards)
            .filter_map(|card| {
                if let Card::Resource { resource } = card {
                    Some(resource.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn find(&self, card: &Card) -> Option<(&str, usize, usize)> {
        self.sections().find_map(|(id, cards)| {
            Some((id, cards.iter().position(|c| c.same(card))?, cards.len()))
        })
    }

    fn cards(&mut self, id: &str) -> anyhow::Result<&mut Vec<Card>> {
        if id.is_empty() {
            return Ok(&mut self.loose);
        }
        let i = self.index(id)?;
        Ok(&mut self.groups[i].cards)
    }

    fn index(&self, id: &str) -> anyhow::Result<usize> {
        self.groups
            .iter()
            .position(|g| g.id == id)
            .ok_or_else(|| anyhow::anyhow!("missing desk group"))
    }

    fn remove(&mut self, card: &Card) {
        for cards in self
            .groups
            .iter_mut()
            .map(|g| &mut g.cards)
            .chain([&mut self.loose])
        {
            cards.retain(|c| !c.same(card));
        }
    }

    // Apply to a fresh, locked copy. Stale anchors fail the entire operation.
    pub fn apply(&mut self, change: Change) -> anyhow::Result<()> {
        match change {
            Change::Name(id, name) => {
                let name = name.trim().to_owned();
                anyhow::ensure!(valid_name(&name));
                if let Some(id) = id {
                    let i = self.index(&id)?;
                    self.groups[i].name = name;
                } else {
                    self.groups.push(Group {
                        id: new_id(),
                        name,
                        cards: vec![],
                    });
                }
            }
            Change::Dissolve(id) => {
                let index = self.index(&id)?;
                self.loose.extend(self.groups.remove(index).cards);
            }
            Change::Reorder(id, down) => {
                let i = self.index(&id)?;
                step(&mut self.groups, i, down);
            }
            Change::Step(card, down) => {
                let (id, index, _) = self
                    .find(&card)
                    .ok_or_else(|| anyhow::anyhow!("missing pin"))?;
                let id = id.to_owned();
                step(self.cards(&id)?, index, down);
            }
            Change::Remove(card) => self.remove(&card),
            Change::Place {
                card,
                group,
                before,
            } => {
                if before.as_ref().is_some_and(|anchor| card.same(anchor)) {
                    return Ok(());
                }
                self.remove(&card);
                let cards = self.cards(&group)?;
                let index = match before {
                    Some(anchor) => cards
                        .iter()
                        .position(|c| c.same(&anchor))
                        .ok_or_else(|| anyhow::anyhow!("missing pin anchor"))?,
                    None => cards.len(),
                };
                cards.insert(index, card);
            }
            Change::Pin(card) => {
                // Re-pinning can refresh the file locator, but never changes its slot.
                if let Some((id, index, _)) = self.find(&card) {
                    let id = id.to_owned();
                    self.remove(&card);
                    self.cards(&id)?.insert(index, card);
                } else {
                    self.loose.push(card);
                }
            }
            Change::Bind(id, thread) => {
                let note = Card::Note { id: id.clone() };
                let question = Card::Question { id, thread };
                if self.find(&question).is_some() {
                    self.remove(&note);
                } else if let Some((group, i, _)) = self.find(&note) {
                    let group = group.to_owned();
                    self.cards(&group)?[i] = question;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(char::is_control)
}

fn step<T>(items: &mut [T], i: usize, down: bool) {
    let other = if down { i + 1 } else { i.saturating_sub(1) };
    if other < items.len() {
        items.swap(i, other);
    }
}
