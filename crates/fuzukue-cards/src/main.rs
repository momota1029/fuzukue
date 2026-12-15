//! fuzukue-cards: カードハーネスの CLI。エージェントも人も同じものを使う。
//!
//!   fuzukue-cards [--root DIR] [--cards DIR]... [--rules DIR]... check [--only PREFIX]
//!   fuzukue-cards ... show <id>              カード本文と前後のリンク
//!   fuzukue-cards ... context <id>...        入口から読むべきカードを依存順に
//!   fuzukue-cards ... files <path>           そのファイルを指すカード
//!   fuzukue-cards ... graph                  JSON でグラフ全体

use std::path::PathBuf;

use anyhow::{bail, Result};
use fuzukue_cards::{Graph, Severity};

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut root = PathBuf::from(".");
    let mut root_selected = false;
    let mut dirs = Vec::new();
    let mut rules = Vec::new();
    let mut only = None;
    while let Some(flag) = args.first().cloned() {
        match flag.as_str() {
            "--root" => {
                args.remove(0);
                if args.first().is_none_or(|arg| arg.is_empty() || arg.starts_with('-')) {
                    bail!("--root requires a directory");
                }
                root = PathBuf::from(args.remove(0));
                root_selected = true;
            }
            "--cards" => { args.remove(0); dirs.push(PathBuf::from(args.remove(0))); }
            "--rules" => {
                args.remove(0);
                if args.first().is_none_or(|arg| arg.is_empty() || arg.starts_with('-')) {
                    bail!("--rules requires a directory");
                }
                let path = PathBuf::from(args.remove(0));
                if !path.is_dir() {
                    bail!("{} is not a rule directory", path.display());
                }
                rules.push(path);
            }
            "--only" => {
                args.remove(0);
                if only.is_some() {
                    bail!("--only may be given once");
                }
                only = Some(code_prefix(&mut args)?);
            }
            _ => break,
        }
    }
    match args.first().map(String::as_str) {
        Some("slide") => {
            if !dirs.is_empty() || !rules.is_empty() || only.is_some() { bail!("slide accepts only --root before the subcommand"); }
            if !fuzukue_cards::slide_harness::run(&root, &args[1..])? { std::process::exit(1); }
            return Ok(());
        }
        Some("book") => {
            if !dirs.is_empty() || !rules.is_empty() || only.is_some() {
                bail!("book accepts only --root before the subcommand");
            }
            if !fuzukue_cards::book_harness::run(&root, &args[1..])? {
                std::process::exit(1);
            }
            return Ok(());
        }
        Some("literature") => {
            if !dirs.is_empty() || !rules.is_empty() || only.is_some() {
                bail!("literature accepts only --root before the subcommand");
            }
            return literature(&root, root_selected, &args[1..]);
        }
        Some("prh") => {
            let dictionary = match args.as_slice() {
                [_, source] | [_, source, _] => fuzukue_cards::prh::Dictionary::read(&root.join(source))?,
                _ => bail!("fuzukue-cards prh <source.yml> [<output.yml>]"),
            };
            if let Some(output) = args.get(2) {
                dictionary.write(&root.join(output))?;
            }
            return Ok(());
        }
        Some("import-latex") => {
            let (main, deck, verify) = match args.as_slice() {
                [_, main, deck] => (main, deck, true),
                [_, main, deck, flag] if flag == "--no-verify" => (main, deck, false),
                _ => bail!("fuzukue-cards import-latex <main.tex> <out-deck> [--no-verify]"),
            };
            let result = fuzukue_cards::latex_book::import(&root.join(main), &root.join(deck), verify)?;
            println!("{} cards, {} ({})", result.cards, result.verification, result.report.display());
            return Ok(());
        }
        Some("build-latex") => {
            let [_, deck] = args.as_slice() else { bail!("fuzukue-cards build-latex <deck>") };
            println!("{}", fuzukue_cards::latex_book::build(&root.join(deck))?.display());
            return Ok(());
        }
        _ => {}
    }
    // --cards を指定しなければ、デッキの設定（cards.toml / harness.toml）に従う。
    let g = match (dirs.is_empty(), rules.is_empty()) {
        (true, true) => Graph::open(&root)?,
        (false, true) => Graph::load(&root, &dirs)?,
        (true, false) => Graph::open_with_rules(&root, &rules)?,
        (false, false) => Graph::load_with_rules(&root, &dirs, &rules)?,
    };
    let cmd = if args.is_empty() { "check".to_string() } else { args.remove(0) };
    if only.is_some() && cmd != "check" {
        bail!("--only is available for check");
    }
    match cmd.as_str() {
        "check" => {
            if args.first().is_some_and(|arg| arg == "--only") {
                args.remove(0);
                if only.is_some() {
                    bail!("--only may be given once");
                }
                only = Some(code_prefix(&mut args)?);
            }
            if let Some(arg) = args.first() {
                bail!("unknown check argument `{arg}`");
            }
            let diagnostics = g.diagnostics.iter().filter(|d| {
                only.as_ref().is_none_or(|prefix| d.code.is_some_and(|code| code.starts_with(prefix)))
            });
            let mut count = 0;
            let mut has_errors = false;
            for d in diagnostics {
                count += 1;
                has_errors |= d.severity == Severity::Error;
                let s = match d.severity { Severity::Error => "error", Severity::Warning => "warning" };
                if let Some(code) = d.code {
                    println!("{s}[{code}]: {}: {}", d.path.display(), d.display_message());
                } else {
                    println!("{s}: {}: {}", d.path.display(), d.display_message());
                }
            }
            println!("{} cards, {count} diagnostics", g.cards.len());
            if has_errors {
                std::process::exit(1);
            }
        }
        "show" => {
            let id = args.first().map(String::as_str).unwrap_or_default();
            let Some(c) = g.cards.get(id) else { bail!("no card `{id}`") };
            println!("# {} [{}] {}  ({})", c.id, c.kind, c.title, c.path.display());
            for l in &c.links { println!("→ {} {}", l.rel, l.to); }
            for (from, rel) in g.backlinks.get(id).into_iter().flatten() { println!("← {rel} {from}"); }
            for f in &c.files { println!("📄 {f}"); }
            println!("{}", c.body);
        }
        "context" => {
            for id in g.context(&args) {
                let c = &g.cards[&id];
                println!("{}\t{}\t{}", id, c.path.display(), c.title);
            }
        }
        "files" => {
            let p = args.first().map(String::as_str).unwrap_or_default();
            for id in g.cards_for_file(p) { println!("{id}\t{}", g.cards[&id].path.display()); }
        }
        "graph" => println!("{}", serde_json::to_string_pretty(&g.cards)?),
        other => bail!("unknown command `{other}`"),
    }
    Ok(())
}

fn code_prefix(args: &mut Vec<String>) -> Result<String> {
    if args.first().is_none_or(|arg| arg.is_empty() || arg.starts_with('-')) {
        bail!("--only requires a diagnostic code prefix");
    }
    Ok(args.remove(0))
}

fn literature(root: &std::path::Path, root_selected: bool, args: &[String]) -> Result<()> {
    if let [export, options @ ..] = args {
        if export == "export" {
            return literature_export(root, root_selected, options);
        }
    }
    let json = match args {
        [status] if status == "status" => false,
        [compare, flag] if compare == "compare" && flag == "--json" => true,
        _ => bail!("usage: fuzukue-cards [--root DIR] literature (status | compare --json | export [--watch])"),
    };
    let harness = fuzukue_cards::literature::Harness::load(root)?;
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
                diagnostic.path.display(), diagnostic.code, diagnostic.target,
                diagnostic.field, diagnostic.owner
            );
        }
    }
    if !harness.diagnostics.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

fn literature_export(root: &std::path::Path, root_selected: bool, args: &[String]) -> Result<()> {
    use fuzukue_cards::literature::index::{CorpusKind, Exporter, Options, Refresh};
    use std::io::{self, Write};

    let mut options = Options::default();
    let mut watch = false;
    let mut flags = args.iter();
    while let Some(flag) = flags.next() {
        if flag == "--watch" {
            watch = true;
            continue;
        }
        let value = flags.next().filter(|arg| !arg.starts_with("--"))
            .ok_or_else(|| anyhow::anyhow!("{flag} requires a value"))?;
        if flag == "--literature-namespace" {
            options.namespace.clone_from(value);
            continue;
        }
        let (namespace, path) = value.split_once('=')
            .ok_or_else(|| anyhow::anyhow!("{flag} requires NAMESPACE=RELATIVE_PATH"))?;
        let (namespace, path) = (namespace.into(), path.into());
        match flag.as_str() {
            "--method" => options.corpora.push((CorpusKind::Method, namespace, path)),
            "--writing" => options.corpora.push((CorpusKind::Writing, namespace, path)),
            "--fingerprints" => options.fingerprints.push((namespace, path)),
            _ => bail!("unknown literature export option {flag}"),
        }
    }
    if watch && !root_selected {
        bail!("literature export --watch requires an explicit --root");
    }
    let mut exporter = Exporter::new(root, options)?;
    let report = |result: &Refresh| -> Result<()> {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer(&mut stdout, result)?;
        writeln!(stdout)?;
        stdout.flush()?;
        Ok(())
    };
    if watch {
        exporter.watch(report)
    } else {
        report(&exporter.refresh()?)
    }
}
