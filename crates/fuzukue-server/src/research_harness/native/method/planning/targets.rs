//! Legacy excerpt names are aliases for the native plan's stable addresses.
//! Keep only the best eight hits, even for a large lecture.
mod code;

use super::super::{sequence, Card, Json, Root, ID};
use anyhow::{ensure, Result};
use regex::Regex;
use serde_json::json;
use std::{borrow::Cow, collections::BTreeSet, sync::LazyLock};

fn key(text: &str) -> Cow<'_, str> {
    // Width folding is for lecture labels only. File paths are case sensitive.
    if !text.starts_with("講義")
        && !text
            .chars()
            .any(|c| c.is_uppercase() || c.is_whitespace() || ('！'..='～').contains(&c))
    {
        return Cow::Borrowed(text);
    }
    let folded: String = text
        .chars()
        .map(|c| match c {
            '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap(),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect();
    let mut value = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.contains(' ') {
        static SPACE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"([§(]) | (\))|(定義|補題|命題|定理|系|例|計算) ([0-9])|",
                r"(式) (\()|([0-9a-z)]) (の証明|節|小節|下位節)"
            ))
            .unwrap()
        });
        value = SPACE.replace_all(&value, "$1$2$3$4$5$6$7$8").into_owned();
    }
    if value.starts_with("講義") {
        static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^講義(?:の)? *(式|定義|補題|命題|定理|系|例|計算)").unwrap()
        });
        value = PREFIX.replace(&value, "講義の$1").into_owned();
    }
    Cow::Owned(value)
}

pub(super) struct Search {
    term: String,
    suggest: bool,
    hits: Vec<(u8, Json)>,
}

impl Search {
    pub(super) fn new(query: &str, suggest: bool) -> Self {
        Self {
            term: key(query).into_owned(),
            suggest,
            hits: Vec::new(),
        }
    }

    pub(super) fn add(&mut self, target: Json, aliases: Vec<String>) {
        let focus = target["focus"].as_str().unwrap_or_default();
        let address = target["kind"] != "topic" && target["kind"] != "code";
        let aliases = [focus, target["label"].as_str().unwrap_or_default()]
            .into_iter()
            .chain(aliases.iter().map(String::as_str));
        let direct_only = !self.suggest && self.hits.first().is_some_and(|(r, _)| *r == 0);
        let rank = aliases
            .take(if direct_only {
                usize::from(address)
            } else {
                usize::MAX
            })
            .enumerate()
            .filter_map(|(i, text)| {
                if text.is_empty() {
                    return None;
                }
                let alias = key(text);
                if alias == self.term {
                    Some(u8::from(i != 0 || !address))
                } else if self.suggest && alias.starts_with(&self.term) {
                    Some(2)
                } else if self.suggest && alias.contains(&self.term) {
                    Some(3)
                } else if self.suggest
                    && alias.chars().count() >= 3
                    && self.term.contains(alias.as_ref())
                {
                    Some(4)
                } else {
                    None
                }
            })
            .min();
        if let Some(rank) = rank {
            let idx = self.hits.partition_point(|(old, _)| *old <= rank);
            if idx < 8 {
                self.hits.insert(idx, (rank, target));
                self.hits.truncate(8);
            }
        }
    }

    pub(super) fn section(
        &mut self,
        section: &super::super::Yaml,
        number: u64,
        ids: &[&str],
        numbered: bool,
    ) {
        let title = section["title"].as_str().unwrap_or_default();
        let label = format!("§{number}");
        let mut aliases = Vec::new();
        if numbered {
            aliases.extend([label.clone(), format!("{label} {title}")]);
            for suffix in ["節", "小節", "下位節"] {
                aliases.extend([format!("第{number}{suffix}"), format!("{number}{suffix}")]);
            }
        }
        let focus = section["id"]
            .as_str()
            .map(|s| format!("sec:{s}"))
            .unwrap_or(label);
        self.add(
            json!({"kind":"section","focus":focus,"label":title,"ids":ids}),
            aliases,
        );
    }

    pub(super) fn card(
        &mut self,
        card: &Card,
        id: &str,
        section: Option<u64>,
        seq: usize,
        eqno: &mut usize,
    ) -> Result<()> {
        let title = card.text("title", id);
        let mut aliases = Vec::new();
        let form = if card.kind() == "step" {
            "calculation"
        } else {
            card.get("form").as_str().unwrap_or_default()
        };
        let kind = match form {
            "definition" => "定義",
            "lemma" => "補題",
            "proposition" => "命題",
            "theorem" => "定理",
            "corollary" => "系",
            "example" => "例",
            "calculation" => "計算",
            _ => "",
        };
        if let Some(sec) = section.filter(|_| !kind.is_empty()) {
            let label = format!("{kind}{sec}.{seq}");
            aliases.extend([
                format!("{label} {title}"),
                format!("{label}({title})"),
                format!("{label}: {title}"),
                format!("講義の{label}"),
                label,
            ]);
        }
        if card
            .sections
            .iter()
            .any(|(heading, _)| matches!(heading.as_str(), "証明" | "Proof"))
        {
            self.add(json!({"kind":"proof","focus":format!("proof:{id}"),"ids":[id],"label":format!("{title}の証明")}),
                aliases.iter().map(|alias| format!("{alias}の証明")).collect());
        }
        for term in sequence(card.get("terms")) {
            aliases.extend(sequence(term).filter_map(|s| s.as_str().map(str::to_owned)));
        }
        self.add(
            json!({"kind":"card","focus":id,"ids":[id],"label":title}),
            aliases,
        );

        // Number in the legacy reading order, never lexicographic label order.
        static EQ: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\\label\{eq:([a-z][a-z0-9-]*)\}").unwrap());
        let mut sections = card.sections.iter().collect::<Vec<_>>();
        sections.sort_by_key(|(heading, _)| match heading.as_str() {
            "導入" => 0,
            "内容" | "Statement" | "説明" => 1,
            "証明" | "Proof" | "計算過程" => 2,
            "確認" => 3,
            "注意" => 4,
            "補足" => 5,
            _ => 6,
        });
        let mut found = BTreeSet::new();
        for (_, text) in sections {
            for m in EQ.captures_iter(text) {
                let name = m.get(1).unwrap().as_str();
                ensure!(found.insert(name), "duplicate equation in {id}");
                *eqno += 1;
                self.equation(card, id, name, section.map(|sec| format!("({sec}.{eqno})")));
            }
        }
        // Declarations without an explicit display keep their names, but
        // cannot safely be assigned a lecture number.
        for name in card
            .refs("equations")
            .into_iter()
            .chain(card.refs("book_displays"))
        {
            ensure!(ID.is_match(name), "invalid equation name in {id}");
            if found.insert(name) {
                self.equation(card, id, name, None);
            }
        }
        Ok(())
    }

    fn equation(&mut self, card: &Card, id: &str, name: &str, number: Option<String>) {
        let mut aliases = Vec::new();
        let caption = card.get("equations").get(name).and_then(|v| v.as_str());
        if let Some(caption) = caption {
            aliases.push(caption.to_owned());
        }
        if let Some(number) = number {
            if let Some(caption) = caption {
                aliases.push(format!("式{number} {caption}"));
            }
            aliases.extend([format!("式{number}"), format!("講義の式{number}"), number]);
        }
        let focus = format!("eq:{name}");
        self.add(
            json!({"kind":"equation","focus":focus,"ids":[id],"label":focus}),
            aliases,
        );
    }

    pub(super) fn finish(mut self, root: &Root, order: &[&str], query: &str) -> Result<Json> {
        if self.suggest {
            code::suggest(root, order, &mut self);
            return Ok(Json::Array(
                self.hits.into_iter().map(|(_, hit)| hit).collect(),
            ));
        }
        let rank = self.hits.first().map(|(rank, _)| *rank);
        if let Some(code) = code::resolve(root, order, query, &self.term, rank)? {
            return Ok(code);
        }
        ensure!(
            rank.is_some() && self.hits.get(1).map(|(r, _)| *r) != rank,
            "missing or ambiguous excerpt target; inspect --suggest"
        );
        Ok(self.hits.remove(0).1)
    }
}
