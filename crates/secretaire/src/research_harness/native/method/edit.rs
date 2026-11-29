use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::{legacy_yaml_repr, with_legacy_yaml_field};

use super::check::{
    claims::ClaimReadings, message, passages, record_state, Level, STATUSES,
};
use super::{read, resolve, Args, Root, Yaml, LOCALE};
use crate::research_harness::native::writing::frontmatter;

pub(super) fn anchor(root: &Root, args: &Args<'_>) -> Result<()> {
    let id = args.pos[0];
    let mut card = root.card(id).with_context(|| format!("{}: {id}", LOCALE.missing))?.clone();
    let mut updates = Vec::new();
    if card.kind() == "step" && !card.get("code").is_null() {
        if let Some(hash) = root.code_hash(&card)? {
            let mut code = card.get("code").as_mapping().cloned().unwrap_or_default();
            code.insert("fp".into(), hash.into());
            updates.push(("code", Yaml::Mapping(code)));
        }
    }
    if !card.get("anchors").is_null() || args.flags.contains("--all") || !args.multi.is_empty() {
        let mut anchors = card.get("anchors").as_mapping().cloned().unwrap_or_default();
        for target in &args.multi {
            ensure!(root.card(target).is_some(), "{}: {target}", LOCALE.missing);
            anchors.entry((*target).into()).or_insert(Yaml::Null);
        }
        for (target, value) in anchors.iter_mut() {
            if let Some((id, card)) = target.as_str().and_then(|id| root.card(id).map(|card| (id, card))) {
                *value = root.fingerprint(id, card)?.into();
            }
        }
        let anchors = Yaml::Mapping(anchors);
        card.meta.insert("anchors".into(), anchors.clone());
        updates.push(("anchors", anchors));
    }
    if card.kind() == "map" && super::check::is_present(card.get("passages")) {
        let config: toml::Table = toml::from_str(&read(&root.path.join("harness.toml"))?)?;
        let mut books = passages::Books::new(root, &config);
        let errors = passages::check(root, id, &card, &config, &mut books, true)?.into_iter()
            .filter(|issue| issue.level == Level::Err).map(|issue| issue.message).collect::<Vec<_>>();
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        let mut entries = card.get("passages").as_sequence().cloned().unwrap_or_default();
        let has_walkthrough = entries.iter().any(|entry| {
            super::sequence(&entry["links"]).any(|link| link.get("walkthrough").is_some())
        });
        let readings = has_walkthrough.then(|| ClaimReadings::load(root, &config)).transpose()?;
        for passage in &mut entries {
            let passage_id = passage["id"].as_str().unwrap_or_default().to_owned();
            if let Some(readings) = &readings {
                let errors = readings.check_walkthroughs(passage);
                ensure!(errors.is_empty(), "{}", errors.join("\n"));
            }
            for link in passage["links"].as_sequence_mut().into_iter().flatten() {
                if let Some(readings) = &readings {
                    if link.get("walkthrough").is_some() {
                        link["walkthrough"]["fingerprint"] = readings.walkthrough_fingerprint(&passage_id, link)?.into();
                    }
                }
                let target = link["card"].as_str().unwrap_or_default();
                match link["role"].as_str() {
                    Some("math") => {
                        link["fingerprint"] = passages::writing_fact(root, &config, target)?.fingerprint().into();
                    }
                    Some("book") => link["version"] = books.version(target)?.into(),
                    _ => {}
                }
            }
        }
        updates.push(("passages", Yaml::Sequence(entries)));
    }
    update_card(&card.path, updates)?;
    println!("{}", message("anchor_updated", &[id]));
    Ok(())
}

pub(super) fn set_status(root: &Root, id: &str, status: &str) -> Result<()> {
    let card = root.card(id).with_context(|| format!("{}: {id}", LOCALE.missing))?;
    if !STATUSES.contains(&status) {
        let choices = Yaml::Sequence(STATUSES.iter().map(|status| (*status).into()).collect());
        bail!("{}", message("status_choices", &[&legacy_yaml_repr(&choices)]));
    }
    if matches!(status, "reproduced" | "checked") {
        let evidence = card.refs("evidence");
        let mut invalid = Vec::new();
        for run in &evidence {
            if record_state(root, run)? != Some("ok") {
                invalid.push(Yaml::from(*run));
            }
        }
        if evidence.is_empty() || !invalid.is_empty() {
            let reason = if evidence.is_empty() {
                message("status_no_evidence", &[])
            } else {
                legacy_yaml_repr(&Yaml::Sequence(invalid))
            };
            bail!("{}", message("status_needs_runs", &[status, &reason]));
        }
    }
    update_card(&card.path, vec![("status", status.into())])?;
    println!("{}", message("status_updated", &[id, &card.text("status", "stated"), status]));
    Ok(())
}

fn update_card(path: &Path, updates: Vec<(&str, Yaml)>) -> Result<()> {
    if updates.is_empty() {
        return Ok(());
    }
    let path = resolve(path)?;
    let source = read(&path)?;
    let (front, body) = frontmatter(&source).with_context(|| LOCALE.front_missing.clone())?;
    let mut front = front.to_owned();
    for (key, value) in updates {
        front = with_legacy_yaml_field(&front, key, value)?;
    }
    let directory = path.parent().context("card has no parent directory")?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.as_file().set_permissions(fs::metadata(&path)?.permissions())?;
    write!(temporary, "---\n{front}\n---\n{body}")?;
    temporary.persist(&path).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}
