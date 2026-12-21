//! Project-scoped access to existing writing harnesses. Do not follow a
//! harness's workspace, source, evidence, Lean or external repository paths.
use super::Project;
use anyhow::{ensure, Context, Result};
use fuzukue_cards::writing::{self, Card};
use fuzukue_v3::{
    cards::{CardPage, CardQuery, CardReview, CardRow},
    stamp, ProjectEdit, Replacement,
};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

mod copy;

const PAGE: usize = 50;
fn under(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.into()
    } else {
        format!("{base}/{name}")
    }
}

struct Deck {
    rows: Vec<CardRow>,
    selected: Option<String>,
}
impl Deck {
    fn row(&self, path: &str) -> Result<&CardRow> {
        self.rows
            .iter()
            .find(|c| c.path == path)
            .context("カードが見つかりません")
    }
}

impl Project {
    fn marker(&self, dir: &str, name: &str) -> Result<bool> {
        let key = under(dir, name);
        let p = self.resolve(dir)?.join(name);
        if !p.try_exists()? {
            ensure!(
                p.symlink_metadata().is_err(),
                "カードの参照先を確認してください"
            );
            return Ok(false);
        }
        Ok(self.resolve(&key)?.is_file())
    }
    fn is_deck(&self, dir: &str) -> Result<bool> {
        Ok(self.marker(dir, "harness.toml")? || self.marker(dir, "structure.yaml")?)
    }

    fn decks(&self) -> Result<Vec<String>> {
        // Known layout only. A large inbox or a nested repository should not
        // trigger a recursive walk through every document in the workspace.
        let mut candidates = Set::from([String::new()]);
        for (path, folder) in self.entries("", false)? {
            if !folder {
                continue;
            }
            if path == "writing" {
                for (article, folder) in self.entries(&path, false)? {
                    if folder {
                        candidates.insert(under(&article, "harness"));
                    }
                }
            } else if path == "harness" {
                candidates.insert(path);
            } else if !matches!(
                path.as_str(),
                "inbox" | "research" | "output" | "local" | "reading"
            ) {
                candidates.insert(under(&path, "harness"));
            }
        }
        let mut decks = vec![];
        ensure!(candidates.len() <= 4096, "プロジェクトを絞ってください");
        for dir in candidates {
            if self
                .resolve(&under(&dir, "cards"))
                .is_ok_and(|p| p.is_dir())
                && self.is_deck(&dir)?
            {
                decks.push(dir);
            }
        }
        Ok(decks)
    }
    pub(super) fn card_deck<'a>(&self, path: &'a str) -> Result<Option<&'a str>> {
        let Some((dir, file)) = path.rsplit_once('/') else {
            return Ok(None);
        };
        let Some((folder, _)) = dir.rsplit_once('/') else {
            return Ok(None);
        };
        let (base, cards) = folder.rsplit_once('/').unwrap_or(("", folder));
        if !cards.eq_ignore_ascii_case("cards") || !file.to_ascii_lowercase().ends_with(".md") {
            return Ok(None);
        }
        Ok(self.is_deck(base)?.then_some(base))
    }

    fn load_deck(&self, deck: &str, selected: Option<&str>) -> Result<Deck> {
        ensure!(
            self.is_deck(deck)?,
            "harness.toml または structure.yaml が必要です"
        );
        let mut remaining = 32 * 1024 * 1024usize;
        let mut read = |path: &str| -> Result<String> {
            let bytes = self.read_bytes(path, false)?;
            remaining = remaining
                .checked_sub(bytes.len())
                .context("カードの合計が 32 MiB を超えています")?;
            Ok(String::from_utf8(bytes)?)
        };
        let mut config = |name: &str| -> Result<Option<String>> {
            if self.marker(deck, name)? {
                Ok(Some(read(&under(deck, name))?))
            } else {
                Ok(None)
            }
        };
        let structure = config("structure.yaml")?;
        let config = config("harness.toml")?;
        let mut documents = Map::new();
        let mut paths = Map::new();
        let mut chosen = None;
        for (folder, is_dir) in self.entries(&under(deck, "cards"), false)? {
            if !is_dir {
                continue;
            }
            for (path, folder) in self.entries(&folder, false)? {
                if folder || !path.ends_with(".md") {
                    continue;
                }
                ensure!(documents.len() < 4096, "カードは 4096 枚までです");
                let text = read(&path)?;
                let card =
                    Card::parse(&text).with_context(|| format!("カードを読めません ({path})"))?;
                let id = card.meta.id.clone();
                if selected == Some(path.as_str()) {
                    chosen = Some(text);
                }
                paths.insert(id.clone(), path);
                ensure!(
                    documents.insert(id.clone(), card).is_none(),
                    "カード ID が重複しています ({id})"
                );
            }
        }
        let order = writing::analyze(&documents, structure.as_deref(), config.as_deref())?;
        let rows = order
            .into_iter()
            .map(|entry| {
                let meta = documents.remove(&entry.id).unwrap().meta;
                CardRow {
                    id: meta.id,
                    title: meta.title,
                    path: paths.remove(&entry.id).unwrap(),
                    kind: meta.kind,
                    status: meta.status,
                    role: meta.role,
                    requires: meta.requires,
                    explains: meta.explains,
                    used_by: entry.used_by,
                    explained_by: entry.explained_by,
                    section: entry.section,
                    position: entry.position,
                    proof: entry.proof,
                    proof_position: entry.proof_position,
                    warnings: entry.warnings,
                }
            })
            .collect();
        Ok(Deck {
            rows,
            selected: chosen,
        })
    }

    pub fn cards(&self, query: &CardQuery) -> Result<CardPage> {
        match query {
            CardQuery::Decks => Ok(CardPage::Decks {
                decks: self.decks()?,
            }),
            CardQuery::Index { deck, offset } => {
                let loaded = self.load_deck(deck, None)?;
                let total = loaded.rows.len();
                let next = offset.saturating_add(PAGE);
                let rows = loaded.rows.into_iter().skip(*offset).take(PAGE).collect();
                Ok(CardPage::Index {
                    deck: deck.clone(),
                    rows,
                    total,
                    next: (next < total).then_some(next),
                })
            }
            CardQuery::Read { path } => {
                let deck = self.card_deck(path)?.context("カードを選択してください")?;
                let loaded = self.load_deck(deck, Some(path))?;
                let row = loaded.row(path)?.clone();
                let text = loaded.selected.context("カードを読めません")?;
                let revision = stamp(&text);
                let (header, body) = text.split_at(Card::parse(&text)?.body_start);
                Ok(CardPage::Document {
                    row,
                    revision,
                    header: header.into(),
                    body: body.into(),
                })
            }
            CardQuery::Preview {
                path,
                revision,
                body,
            } => {
                ensure!(
                    body.len() <= 4 * 1024 * 1024 && self.card_deck(path)?.is_some(),
                    "対象またはサイズが不正です"
                );
                let text = String::from_utf8(self.read_bytes(path, false)?)?;
                ensure!(
                    stamp(&text) == *revision,
                    "カードが変更されました。入力を控えてから再読込してください"
                );
                let start = Card::parse(&text)?.body_start;
                let body = super::edit::normalize_lines(&text, body);
                let replacement = excerpt(&text, &format!("{}{body}", &text[..start]))?;
                let edit = ProjectEdit {
                    path: path.clone(),
                    revision: revision.clone(),
                    replacements: vec![replacement],
                    card: None,
                };
                let (edit, _, lines) = self.review_edit(&edit)?;
                Ok(CardPage::Preview { edit, lines })
            }
        }
    }

    pub(super) fn review_card(
        &self,
        deck: &str,
        path: &str,
        original: &str,
        draft: &str,
    ) -> Result<(CardReview, String)> {
        let loaded = self.load_deck(deck, Some(path))?;
        ensure!(
            loaded.selected.as_deref() == Some(original),
            "カードが変更されました。再読込してください"
        );
        let row = loaded.row(path)?;
        let change = writing::review(original, draft)?;
        Ok((
            CardReview {
                id: row.id.clone(),
                old_status: row.status.clone(),
                status: change.card.meta.status,
                fact_changed: change.fact_changed,
                used_by: row.used_by.clone(),
                explanations: row.explained_by.clone(),
                warnings: row.warnings.clone(),
            },
            change.text,
        ))
    }
}

/// Smallest changed range of complete lines, extended until it uniquely
/// identifies the source. Pure insertions include an adjacent line.
pub(super) fn excerpt(before: &str, after: &str) -> Result<Replacement> {
    let before = before.strip_prefix('\u{feff}').unwrap_or(before);
    let after = after.strip_prefix('\u{feff}').unwrap_or(after);
    ensure!(before != after, "変更がありません");
    let old = before.split_inclusive('\n').collect::<Vec<_>>();
    let new = after.split_inclusive('\n').collect::<Vec<_>>();
    let mut left = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let mut right = old[left..]
        .iter()
        .rev()
        .zip(new[left..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    loop {
        let part = old[left..old.len() - right].concat();
        if !part.is_empty() && before.find(&part) == before.rfind(&part) {
            return Ok(Replacement {
                before: part,
                after: new[left..new.len() - right].concat(),
            });
        }
        ensure!(left + right > 0, "変更範囲を確定できません");
        // First try one line of context. Escalate only on a repeated run.
        if part.is_empty() {
            if left > 0 {
                left -= 1;
            } else {
                right -= 1;
            }
        } else {
            left /= 2;
            right /= 2;
        }
    }
}
