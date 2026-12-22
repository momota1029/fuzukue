//! Author-led writing harness. Keep the Markdown as source of truth. Only
//! interpret the few fields needed to check an edit. Never execute a build,
//! evidence command or script from a harness.
use crate::{card_sections, split_frontmatter};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

mod manuscript;
mod order;
pub use manuscript::{manuscript, Manuscript};
pub use order::{analyze, Entry};

#[derive(Debug, Deserialize)]
pub struct Meta {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub title: String,
    pub label: Option<String>,
    pub status: Option<String>,
    pub role: Option<String>,
    #[serde(default, deserialize_with = "optional")]
    pub requires: Vec<String>,
    #[serde(default, deserialize_with = "optional")]
    pub explains: Vec<String>,
    #[serde(default, deserialize_with = "optional")]
    pub anchors: Map<String, String>,
    #[serde(default, deserialize_with = "optional")]
    pub lean: Vec<String>,
}

fn optional<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(
    d: D,
) -> Result<T, D::Error> {
    Option::<T>::deserialize(d).map(Option::unwrap_or_default)
}

#[derive(Debug)]
pub struct Card {
    pub meta: Meta,
    pub fingerprint: Option<String>,
    pub has_proof: bool,
    pub body_start: usize,
}

fn valid_id(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn fingerprint(statement: &str, proof: &str) -> String {
    // Include Python str.isspace's four information separators. This is
    // distinct from the translation and course fingerprints.
    let mut h = Sha256::new();
    let mut space = false;
    for part in [statement, proof] {
        for word in part
            .split(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            .filter(|s| !s.is_empty())
        {
            if space {
                h.update(b" ");
            }
            h.update(word.as_bytes());
            space = true;
        }
    }
    format!("{:x}", h.finalize())[..8].to_string()
}

impl Card {
    pub fn parse(text: &str) -> Result<Self> {
        let c = Self::read(text)?;
        c.validate()?;
        Ok(c)
    }
    fn read(text: &str) -> Result<Self> {
        ensure!(!text.contains('\0'), "カードに NUL 文字があります");
        let (front, body) = split_frontmatter(text.trim_start_matches('\u{feff}'))
            .context("カードの冒頭に YAML が必要です")?;
        ensure!(front.len() <= 128 * 1024, "カードの YAML が大きすぎます");
        let meta: Meta = serde_yaml::from_str(front).context("カードの YAML を読めません")?;
        ensure!(valid_id(&meta.id), "カード ID が不正です");
        let mut statement = None;
        let mut proof = None;
        let fact = meta.kind != "explanation";
        if fact {
            ensure!(
                matches!(
                    meta.kind.as_str(),
                    "definition" | "theorem" | "proposition" | "lemma" | "corollary" | "remark"
                ),
                "未対応のカード種別です"
            );
            for (name, content) in card_sections(body) {
                let target = match name {
                    "Statement" => &mut statement,
                    "Proof" => &mut proof,
                    _ => continue,
                };
                ensure!(
                    target.replace(content.trim()).is_none(),
                    "{name} が重複しています"
                );
            }
            ensure!(
                statement.is_some_and(|s| !s.is_empty()),
                "Statement が空です"
            );
        } else {
            ensure!(
                matches!(
                    meta.role.as_deref(),
                    Some("motivation" | "proof" | "remark" | "transition" | "intro")
                ),
                "説明カードの role が不正です"
            );
        }
        Ok(Self {
            meta,
            body_start: text.len() - body.len(),
            has_proof: proof.is_some_and(|s| !s.is_empty()),
            fingerprint: fact
                .then(|| fingerprint(statement.unwrap_or_default(), proof.unwrap_or_default())),
        })
    }

    fn validate(&self) -> Result<()> {
        if self.fingerprint.is_some() {
            let status = self.meta.status.as_deref().context("status がありません")?;
            ensure!(
                matches!(
                    status,
                    "stated" | "drafted" | "gap-free" | "verified" | "lean"
                ),
                "検証状態が不正です"
            );
            if !matches!(self.meta.kind.as_str(), "definition" | "remark") && status != "stated" {
                ensure!(self.has_proof, "この検証状態には Proof が必要です");
            }
            ensure!(
                self.meta.lean.iter().all(|s| !s.is_empty())
                    && (status != "lean" || !self.meta.lean.is_empty()),
                "Lean の宣言名が必要です"
            );
        }
        Ok(())
    }
}

/// The only automated metadata change permitted by the editor. Replace just
/// the scalar. Keep comments, order, spelling, quotes, BOM and line endings.
fn reset(header: &str, old: &str, status: &str) -> Result<String> {
    let mut offset = 0;
    for line in header.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let (key, rest) = trimmed.split_once(':').unwrap_or(("", ""));
        if key.trim_end() == "status" {
            let value = rest.trim_start();
            let quote = if value.starts_with(['\'', '"']) {
                &value[..1]
            } else {
                ""
            };
            let tail = value
                .strip_prefix(&format!("{quote}{old}{quote}"))
                .context("status の表記を確認してください")?;
            ensure!(
                tail.trim().is_empty() || tail.trim_start().starts_with('#'),
                "status が複雑なため更新できません"
            );
            let start = offset + trimmed.len() - value.len() + quote.len();
            let mut out = header.to_owned();
            out.replace_range(start..start + old.len(), status);
            return Ok(out);
        }
        offset += line.len();
    }
    bail!("status が独立した行にありません")
}

pub struct Change {
    pub card: Card,
    pub text: String,
    pub fact_changed: bool,
}

/// Validate a body-only edit or revalidate the exact preview before saving.
/// A changed statement/proof invalidates previous verification. Never
/// re-anchor prose: that is a separate act of reading by the author.
pub fn review(original: &str, draft: &str) -> Result<Change> {
    let before = Card::parse(original)?;
    let after = Card::read(draft)?;
    ensure!(
        before.meta.id == after.meta.id && before.meta.kind == after.meta.kind,
        "カードの ID と種別は固定です"
    );
    let fact_changed = before.fingerprint != after.fingerprint;
    let old = &original[..before.body_start];
    let header = if fact_changed {
        let previous = before
            .meta
            .status
            .as_deref()
            .context("status がありません")?;
        let status = if after.has_proof { "drafted" } else { "stated" };
        if previous != status {
            reset(old, previous, status)?
        } else {
            old.to_owned()
        }
    } else {
        old.to_owned()
    };
    let actual = &draft[..after.body_start];
    ensure!(
        actual == old || actual == header,
        "YAML は保存時の検証状態の更新を除き変更できません"
    );
    let body = &draft[after.body_start..];
    ensure!(!body.trim().is_empty(), "本文が空です");
    let text = header + body;
    let card = Card::parse(&text)?;
    ensure!(
        card.fingerprint == after.fingerprint,
        "カードの区切りを確認してください"
    );
    Ok(Change {
        card,
        text,
        fact_changed,
    })
}

#[cfg(test)]
mod tests;
