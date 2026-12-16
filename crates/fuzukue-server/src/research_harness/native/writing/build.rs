use anyhow::{bail, ensure, Context, Result};
use fuzukue_reading::external::external_command_for;

use super::structure::Structure;
use super::{check, html, render, resolve, Harness, WritingCard};

pub(super) fn build(
    harness: &Harness, cards: &[WritingCard], errors: Vec<String>, no_pdf: bool, source: &str,
) -> Result<i32> {
    let structure = Structure::load(harness)?;
    let diagnostics = check::check(harness, cards, errors.clone(), structure.as_ref())?;
    if !diagnostics.errors.is_empty() {
        for error in &diagnostics.errors {
            println!("error: {error}");
        }
        println!("build stopped: {} errors in the cards (outputs left as they were)", diagnostics.errors.len());
        return Ok(1);
    }
    let structure = structure.context("no structure.yaml")?;
    let build = harness.cfg.get("build").and_then(toml::Value::as_table);
    let targets = targets(build)?;
    let pdf = !no_pdf && build.and_then(|table| table.get("pdf")).and_then(toml::Value::as_bool) != Some(false);
    let mut failed = false;
    for (tex, sections) in targets {
        render::render(harness, cards, &structure, tex, sections, source)?;
        if !pdf {
            continue;
        }
        let Some(command) = build.and_then(|table| table.get("pdf_command")) else {
            println!("pdf:{tex}: skipped (set [build] pdf_command in harness.toml)");
            continue;
        };
        failed |= !build_pdf(harness, command, tex, source)?;
    }
    html::viewer(harness, cards, errors, Some(&structure), source)?;
    html::reader(harness, cards, &structure, source)?;
    if harness.source_hash()? != source {
        println!("note: the cards changed during the build; build again");
    }
    Ok(i32::from(failed))
}

pub(super) fn targets(build: Option<&toml::Table>) -> Result<Vec<(&str, Option<i64>)>> {
    let Some(targets) = build.and_then(|table| table.get("tex")) else {
        return Ok(vec![("cards.tex", None)]);
    };
    let targets = targets.as_array().context("[build] tex must be a list")?;
    if targets.is_empty() {
        return Ok(vec![("cards.tex", None)]);
    }
    targets.iter().map(|target| {
        if let Some(out) = target.as_str() {
            return Ok((out, None));
        }
        let out = target.get("out").and_then(toml::Value::as_str).context("[build] tex entry needs an out file")?;
        let sections = target.get("sections").map(|value| {
            value.as_integer().context("[build] tex sections must be an integer")
        }).transpose()?;
        Ok((out, sections))
    }).collect()
}

fn build_pdf(harness: &Harness, value: &toml::Value, tex: &str, source: &str) -> Result<bool> {
    let argv = match value {
        toml::Value::String(command) => shlex::split(command).context("[build] pdf_command has invalid quoting")?,
        toml::Value::Array(command) => command.iter().map(|word| {
            word.as_str().map(str::to_owned).context("[build] pdf_command entries must be strings")
        }).collect::<Result<Vec<_>>>()?,
        _ => bail!("[build] pdf_command must be a string or a list of strings"),
    };
    let tex_path = resolve(&harness.path("paper_dir", "paper").join(tex))?;
    let argv = argv.iter().map(|word| {
        word.replace("{tex}", &tex_path.to_string_lossy())
            .replace("{python}", "python3")
            .replace("{harness}", &harness.root.to_string_lossy())
    }).collect::<Vec<_>>();
    ensure!(!argv.is_empty(), "[build] pdf_command must name an executable");
    let output = external_command_for(&argv[0], Some(&harness.workspace), harness.language() == "ja")?
        .args(&argv[1..]).current_dir(&harness.workspace).output()
        .with_context(|| format!("run {}", argv[0]))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let log = format!("{stdout}{stderr}");
    let lines = log.trim().lines().collect::<Vec<_>>();
    let ok = output.status.success();
    if ok {
        println!("pdf:{tex}: {}", lines.last().copied().unwrap_or("built"));
    } else {
        println!("pdf:{tex}: FAILED ({} ...)\n  {}",
            argv[..argv.len().min(3)].join(" "), lines[lines.len().saturating_sub(15)..].join("\n  "));
    }
    harness.write_stamp(&format!("pdf:{tex}"), source, Some(ok), None, None)?;
    Ok(ok)
}
