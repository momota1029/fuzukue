//! Explicit local inhibitor case snapshots. No corpus scan or network access.
mod assessment;
mod model;
mod panel;
mod publish;
mod render;
mod selection;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::input::{checked_metadata, open_directory, open_file};
use assessment::Assessment;
use model::{identifier, Case, Conditions};

const INPUT_LIMIT: usize = 256 * 1024;
pub(super) const USAGE: &str =
    "literature inhibitor init NAME | plan NAME | save NAME --confirm SHA256 (explicit --root DIR)";

pub(super) fn run(root: &Path, selected: bool, args: &[String]) -> Result<bool> {
    ensure!(
        selected,
        "literature inhibitor requires an explicit --root DIR"
    );
    let (action, name, confirm) = match args {
        [action, name] if matches!(action.as_str(), "init" | "plan") => (action, name, None),
        [action, name, flag, confirm] if action == "save" && flag == "--confirm" => {
            ensure!(
                confirm.len() == 64
                    && confirm
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "expected a 64-digit lowercase SHA256 confirmation"
            );
            (action, name, Some(confirm))
        }
        _ => bail!("usage: {USAGE}"),
    };
    identifier(name)?;
    open_directory(root).context("inhibitor root must be an existing ordinary directory")?;
    let filename = format!("{name}.json");
    let input = Path::new("inhibitors").join(&filename);
    let result = if action == "init" {
        let body = template(name)?;
        publish::write(
            root,
            &["inhibitors"],
            &filename,
            &BTreeMap::from([(filename.clone(), body)]),
            true,
        )?;
        json!({"input": input})
    } else {
        let prepared = prepare(root, name, &input)?;
        if let Some(confirm) = confirm {
            ensure!(
                *confirm == prepared.seal,
                "stale confirmation; run literature inhibitor plan again"
            );
            publish::write(
                root,
                &["collections", name],
                &prepared.seal,
                &prepared.files,
                false,
            )?;
        }
        let mut result = prepared.summary;
        result["saved"] = json!(confirm.is_some());
        result
    };
    let mut out = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &result)?;
    writeln!(out)?;
    Ok(true)
}

struct Prepared {
    seal: String,
    files: BTreeMap<String, String>,
    summary: Value,
}

#[derive(Serialize)]
struct PlannedFile<'a> {
    path: &'a str,
    sha256: String,
    bytes: usize,
}

fn prepare(root: &Path, name: &str, input: &Path) -> Result<Prepared> {
    let data = read_input(root, input)?;
    let case: Case = serde_json::from_slice(&data).map_err(redact_json)?;
    let shape: Value = serde_json::from_slice(&data).map_err(redact_json)?;
    check_shape(&shape, "")?;
    let index = case.validate()?;
    let assessment = Assessment::new(&case, &index);
    let files = render::files(name, &case, &index, &assessment)?;
    let input_hash = hash(&data);
    let manifest = files
        .iter()
        .map(|(path, body)| PlannedFile {
            path,
            sha256: hash(body.as_bytes()),
            bytes: body.len(),
        })
        .collect::<Vec<_>>();
    let seal = hash(&serde_json::to_vec(&(
        "literature-inhibitor-v1",
        name,
        &input_hash,
        &manifest,
    ))?);
    let destination = PathBuf::from("collections").join(name).join(&seal);
    let existing = checked_metadata(root, &destination)?;
    let summary = json!({
        "name": name, "input": input, "input_sha256": input_hash, "sha256": seal,
        "destination": destination, "destination_exists": existing.is_some(), "files": manifest,
        "counts": {
            "sources": case.sources.len(),
            "experiments": case.sources.iter().map(|source| source.experiments.len()).sum::<usize>(),
            "evidence": index.len(),
            "gaps": assessment.gaps.len(),
        },
        "readiness": {"mrna": assessment.mrna_ready, "phenotype": assessment.phenotype_ready},
        "missing_evidence": assessment.gaps,
        "selection": assessment.selection,
    });
    Ok(Prepared {
        seal,
        files,
        summary,
    })
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read_input(root: &Path, path: &Path) -> Result<Vec<u8>> {
    let file =
        open_file(&root.join(path)).with_context(|| format!("cannot open {}", path.display()))?;
    let mut data = Vec::new();
    file.take((INPUT_LIMIT + 1) as u64).read_to_end(&mut data)?;
    ensure!(data.len() <= INPUT_LIMIT, "inhibitor input exceeds 256 KiB");
    Ok(data)
}

fn redact_json(error: serde_json::Error) -> anyhow::Error {
    // Serde's error text can include private input strings or object keys.
    anyhow::anyhow!(
        "invalid inhibitor JSON at line {}, column {}",
        error.line(),
        error.column()
    )
}

fn check_shape(node: &Value, key: &str) -> Result<()> {
    match node {
        Value::Object(map) => {
            if let Some(status) = map.get("status") {
                ensure!(
                    status == "observed" || map.len() == 1,
                    "only observed readings can contain a value"
                );
            }
            for (key, value) in map {
                check_shape(value, key)?;
            }
        }
        Value::Array(array) => {
            ensure!(
                matches!(
                    key,
                    "aliases"
                        | "authors"
                        | "blocks"
                        | "claims"
                        | "evidence"
                        | "experiments"
                        | "glossary"
                        | "links"
                        | "related_evidence"
                        | "sources"
                        | "value"
                ),
                "unexpected positional array in inhibitor input"
            );
            for item in array {
                check_shape(item, "")?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn template(name: &str) -> Result<String> {
    let value = json!({
        "version": 1, "title": name, "sample_id": null, "run_id": null,
        "product": { "label": "", "compound": null, "manufacturer": "", "target": "", "claims": [] },
        "current": Conditions::default(),
        "sources": [], "glossary": [],
        "report": {
            "links": model::Step::ORDER.map(|step| json!({"step":step.key(),"strength":"unknown","evidence":[],"reasoning":null})),
            "mrna": null, "phenotype": null
        }
    });
    // The packaged binary enables serde_json/preserve_order through the
    // reader. Keep the template bytes identical in both builds.
    Ok(serde_json::to_string_pretty(&sorted_json(value))? + "\n")
}

fn sorted_json(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields: BTreeMap<_, _> = fields.into_iter().collect();
            Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| (key, sorted_json(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted_json).collect()),
        value => value,
    }
}
