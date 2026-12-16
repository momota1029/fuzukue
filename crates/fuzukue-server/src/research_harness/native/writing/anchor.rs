use std::collections::HashMap;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::with_legacy_yaml_field;
use serde_yaml::Mapping;

use super::check::{evidence_fingerprint, EvidenceCache};
use super::{editor, truthy, yaml_repr, Harness, WritingCard, Yaml};

pub(super) fn anchor(
    harness: &Harness,
    cards: &[WritingCard],
    id: &str,
    expected: Option<&str>,
) -> Result<()> {
    let cards = cards
        .iter()
        .map(|card| (card.id.as_str(), card))
        .collect::<HashMap<_, _>>();
    let missing = || format!("{id} is not an explanation card and cites no evidence");
    let original = cards.get(id).with_context(missing)?;
    let path = editor::scoped(&harness.root, original.path.strip_prefix(&harness.root)?)?;
    let _lock = editor::lock_directory(path.parent().context("card has no parent directory")?)?;
    let text = editor::source_text(&path)?;
    let revision = editor::checked_revision(id, &text, expected)?;
    let mut card = WritingCard::parse(&path, &editor::normalized(&text))?;
    ensure!(card.id == id, "EDIT-CONFLICT: card ID changed");
    let mut changed = Vec::new();
    ensure!(
        card.kind == "explanation" || truthy(card.get("evidence")),
        "{}",
        missing()
    );

    if card.kind == "explanation" {
        ensure!(
            card.get("explains").is_null()
                || card
                    .get("explains")
                    .as_sequence()
                    .is_some_and(|ids| ids.iter().all(Yaml::is_string)),
            "explains must be a list of card IDs"
        );
        let anchors = card
            .declared("explains")
            .map(|target| {
                let fact = cards
                    .get(target)
                    .filter(|fact| fact.is_fact())
                    .with_context(|| format!("unknown explained card {target}"))?;
                Ok((
                    Yaml::String(target.to_owned()),
                    Yaml::String(fact.fingerprint()),
                ))
            })
            .collect::<Result<Mapping>>()?;
        card.meta.insert("anchors".into(), anchors.into());
        changed.push("anchors");
    }
    let mut evidence = None;
    if truthy(card.get("evidence")) {
        let refs = card
            .get("evidence")
            .as_sequence()
            .context("evidence must be a list of ns:id")?;
        let mut cache = EvidenceCache::new();
        let mut anchors = Mapping::new();
        for reference in refs {
            let text = reference.as_str().with_context(|| {
                format!("{id}: cannot anchor evidence {}", yaml_repr(reference))
            })?;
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

    let output = rewrite_anchors(&text, &card, &changed)?;
    editor::save_locked(&harness.root, &path, id, &revision, &output)?;

    if let Some(evidence) = evidence {
        println!("{id}: evidence_anchors {evidence}");
    }
    if card.kind == "explanation" {
        println!("{id}: anchors {}", yaml_repr(card.get("anchors")));
    }
    Ok(())
}

fn rewrite_anchors(text: &str, card: &WritingCard, changed: &[&str]) -> Result<String> {
    let (source, _) =
        fuzukue_cards::split_frontmatter(text).context("card has no YAML front matter")?;
    let mut metadata = editor::normalized(source);
    for key in changed {
        if super::legacy_harness_yaml(&metadata)?.get(*key) == Some(card.get(key)) {
            continue;
        }
        metadata = with_legacy_yaml_field(&metadata, key, card.get(key).clone())?;
    }
    // A whole-map replacement can otherwise erase inline notes between entries.
    let comment = |line: &str| line.split_once('#').map(|(_, note)| note.to_owned());
    ensure!(
        source
            .lines()
            .filter_map(comment)
            .eq(metadata.lines().filter_map(comment)),
        "cannot refresh anchors without losing a YAML comment"
    );
    // Keep both delimiters, the Markdown (including mixed endings) and final newline verbatim.
    let start = text.find('\n').context("missing front matter delimiter")? + 1;
    if text.starts_with("---\r\n") {
        metadata = metadata.replace('\n', "\r\n");
    }
    let mut output = text.to_owned();
    output.replace_range(start..start + source.len(), &metadata);
    Ok(output)
}
