use std::collections::HashMap;
use std::fs;
use std::io::Write;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::with_legacy_yaml_field;
use serde_yaml::Mapping;

use super::check::{evidence_fingerprint, EvidenceCache};
use super::{read, resolve, truthy, yaml_repr, Harness, WritingCard, Yaml};

pub(super) fn anchor(harness: &Harness, cards: &[WritingCard], id: &str) -> Result<()> {
    let cards = cards.iter().map(|card| (card.id.as_str(), card)).collect::<HashMap<_, _>>();
    let missing = || format!("{id} is not an explanation card and cites no evidence");
    let original = cards.get(id).with_context(missing)?;
    let path = resolve(&original.path)?;
    let text = read(&path)?;
    let mut card = WritingCard::parse(&path, &text)?;
    let mut changed = Vec::new();
    ensure!(card.kind == "explanation" || truthy(card.get("evidence")), "{}", missing());

    if card.kind == "explanation" {
        let anchors = card.declared("explains").filter_map(|target| {
            cards.get(target).map(|card| (Yaml::String(target.to_owned()), Yaml::String(card.fingerprint())))
        }).collect::<Mapping>();
        card.meta.insert("anchors".into(), anchors.into());
        changed.push("anchors");
    }
    let mut evidence = None;
    if truthy(card.get("evidence")) {
        let refs = card.get("evidence").as_sequence().context("evidence must be a list of ns:id")?;
        let mut cache = EvidenceCache::new();
        let mut anchors = Mapping::new();
        for reference in refs {
            let text = reference.as_str().with_context(|| format!("{id}: cannot anchor evidence {}", yaml_repr(reference)))?;
            let fingerprint = match evidence_fingerprint(harness, text, &mut cache) {
                Ok(Some(fingerprint)) => fingerprint,
                Ok(None) => bail!("{id}: cannot anchor evidence {text}: not found"),
                Err(error) => bail!("{id}: cannot anchor evidence {text}: {error}"),
            };
            anchors.insert(reference.clone(), Yaml::String(fingerprint));
        }
        let anchors = Yaml::Mapping(anchors);
        evidence = Some(yaml_repr(&anchors));
        card.meta.insert("evidence_anchors".into(), anchors);
        changed.push("evidence_anchors");
    }

    let parent = path.parent().context("card has no parent directory")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.as_file().set_permissions(fs::metadata(&path)?.permissions())?;
    let output = rewrite_anchors(&text, &card, &changed)?;
    temporary.write_all(output.as_bytes())?;
    temporary.persist(&path).with_context(|| format!("write {}", path.display()))?;

    if let Some(evidence) = evidence {
        println!("{id}: evidence_anchors {evidence}");
    }
    if card.kind == "explanation" {
        println!("{id}: anchors {}", yaml_repr(card.get("anchors")));
    }
    Ok(())
}

fn rewrite_anchors(text: &str, card: &WritingCard, changed: &[&str]) -> Result<String> {
    let (source, _) = super::frontmatter(text).context("card has no YAML front matter")?;
    let mut metadata = source.to_owned();
    for key in changed {
        metadata = with_legacy_yaml_field(&metadata, key, card.get(key).clone())?;
    }
    Ok(format!("---\n{metadata}\n---\n{}", card.body))
}
