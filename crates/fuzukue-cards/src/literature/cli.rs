//! Shared argument handling for the standalone and packaged Literature commands.

use anyhow::{bail, Result};

pub fn run(root: &std::path::Path, root_selected: bool, args: &[String]) -> Result<bool> {
    run_with_resolver(root, root_selected, args, None)
}

pub fn run_with_resolver(
    root: &std::path::Path,
    root_selected: bool,
    args: &[String],
    resolver: Option<super::index::FingerprintResolver>,
) -> Result<bool> {
    if let [export, options @ ..] = args {
        if export == "inhibitor" {
            return super::inhibitor::run(root, root_selected, options);
        }
        if export == "workflow" {
            anyhow::ensure!(root_selected, "literature workflow requires an explicit --root");
            return super::workflow::run(root, options);
        }
        if super::review::COMMANDS.contains(&export.as_str()) {
            return super::review::run(root, root_selected, export, options);
        }
        if export == "export" {
            literature_export(root, root_selected, options, resolver)?;
            return Ok(true);
        }
    }
    if matches!(
        args.first().map(String::as_str),
        Some("ledger" | "import" | "screen" | "record")
    ) {
        return super::ledger::run(root, root_selected, args);
    }
    let json = match args {
        [status] if status == "status" => false,
        [compare, flag] if compare == "compare" && flag == "--json" => true,
        _ => bail!("usage: fuzukue-cards [--root DIR] literature (inhibitor init NAME | inhibitor plan NAME | inhibitor save NAME --confirm SHA256 | workflow init|list|plan|decide|save|history | status | check | compare --json | comments [--read NAME.md | --save FILE] | excerpt [show ID | create ID [ITEM...] | add|drop ID --expected SHA256 ITEM...] | grounding CLAIM... | queue | show ID | search QUERY [--limit N] | diagram CLAIM... | diagram --map ID [--audit|--svg|--html|--search TEXT|--suggest] | paper CLAIM... | sketch --check | sketch TERM [--html] | classification [--summary | [--map ID] [--html]] | wording [--corpus DIR] | fingerprints | impact ID | closure ID | search-diff SEARCH FILE | review-input --out DIR | record-review --manifest FILE --report FILE | ledger [SEARCH] --json | import SEARCH FILE [--openalex FILE | --crossref FILE | --pubmed FILE | --pmc FILE] | screen SEARCH --batch FILE | screen SEARCH HIT include|exclude [REASON] | record SEARCH HIT FILE | export [--watch])"),
    };
    let harness = super::Harness::load(root)?;
    if json {
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer(&mut stdout, &harness.comparison())?;
        use std::io::Write;
        writeln!(stdout)?;
    } else {
        let summary = harness.summary();
        println!(
            "{} sources, {} records, {} claims, {} searches, {} diagnostics",
            summary.sources, summary.records, summary.claims, summary.searches, summary.diagnostics
        );
        for (class, count) in summary.classifications {
            println!("{class:?} {count}");
        }
        for (review, count) in summary.reviews {
            println!("review {review} {count}");
        }
        for diagnostic in &harness.diagnostics {
            eprintln!(
                "{}: {} dependency {:?} in {} for {:?}",
                diagnostic.path.display(),
                diagnostic.code,
                diagnostic.target,
                diagnostic.field,
                diagnostic.owner
            );
        }
    }
    Ok(harness.diagnostics.is_empty())
}

fn literature_export(
    root: &std::path::Path,
    root_selected: bool,
    args: &[String],
    resolver: Option<super::index::FingerprintResolver>,
) -> Result<()> {
    use super::index::{CorpusKind, Exporter, Options, Refresh};
    use std::io::{self, Write};

    let mut options = Options::default();
    let mut watch = false;
    let mut native = false;
    let mut roots = std::collections::BTreeMap::<String, Vec<String>>::new();
    let mut flags = args.iter();
    while let Some(flag) = flags.next() {
        if flag == "--native-fingerprints" {
            anyhow::ensure!(!native, "duplicate --native-fingerprints");
            native = true;
            continue;
        }
        if flag == "--watch" {
            watch = true;
            continue;
        }
        let value = flags
            .next()
            .filter(|arg| !arg.starts_with("--"))
            .ok_or_else(|| anyhow::anyhow!("{flag} requires a value"))?;
        if flag == "--literature-namespace" {
            options.namespace.clone_from(value);
            continue;
        }
        let (namespace, path) = value
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("{flag} requires NAMESPACE=RELATIVE_PATH"))?;
        let (namespace, path) = (namespace.into(), path.into());
        match flag.as_str() {
            "--method" => options.corpora.push((CorpusKind::Method, namespace, path)),
            "--writing" => options.corpora.push((CorpusKind::Writing, namespace, path)),
            "--fingerprints" => options.fingerprints.push((namespace, path)),
            "--method-input" => {
                let dirs = roots.entry(namespace).or_default();
                anyhow::ensure!(
                    dirs.len() < 32 && !dirs.contains(&path),
                    "too many or duplicate Method inputs"
                );
                dirs.push(path);
            }
            _ => bail!("unknown literature export option {flag}"),
        }
    }
    if watch && !root_selected {
        bail!("literature export --watch requires an explicit --root");
    }
    for ns in roots.keys() {
        anyhow::ensure!(
            native
                && options
                    .corpora
                    .iter()
                    .any(|(kind, name, _)| *kind == CorpusKind::Method && name == ns),
            "--method-input needs --native-fingerprints and a selected Method namespace"
        );
    }
    let resolver = if native {
        anyhow::ensure!(
            root_selected,
            "--native-fingerprints needs an explicit --root"
        );
        let resolve = resolver.ok_or_else(|| {
            anyhow::anyhow!("use fuzukue-server research-harness for --native-fingerprints")
        })?;
        Some(super::index::NativeInputs {
            resolve,
            roots: &roots,
        })
    } else {
        None
    };
    let mut exporter = Exporter::new(root, options)?;
    let report = |result: &Refresh| -> Result<()> {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer(&mut stdout, result)?;
        writeln!(stdout)?;
        stdout.flush()?;
        Ok(())
    };
    if watch {
        exporter.watch_with_resolver(resolver, report)
    } else {
        report(&exporter.refresh_with_resolver(resolver)?)
    }
}
