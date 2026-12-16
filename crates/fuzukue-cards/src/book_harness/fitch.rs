//! Read-only checks and local line references for canonical Fitch derivations.
//! A successful check covers rule applications, not an exercise's stated goal.
mod formula;
mod labels;
mod proof;

use super::*;
use regex::Regex;
use std::sync::LazyLock;

static ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]+|@[a-z][a-z0-9-]*)\. \$([^$\n]+)\$　([^\n]+?) \[\[([^\]\n]+)\]\]$")
        .unwrap()
});

static BROKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^\s*(?:[0-9]+|@[a-z][a-z0-9-]*)\. .*?(?:（(?:PR|AS|R|[∧∨→↔¬∀∃=][IE]|X|IP|DS|MT|DNE|LEM|DeM|CQ)）|\[\[fxc-(?:nd|dr|pr)-)"
).unwrap()
});

static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9-]*$").unwrap());

#[derive(Default)]
struct Options {
    fol: bool,
    additional: bool,
    partial: BTreeSet<String>,
    candidates: BTreeSet<String>,
}

#[derive(Default, Serialize)]
struct Report {
    groups: usize,
    lines: usize,
    rule_uses: BTreeMap<&'static str, usize>,
    excluded_candidate_lines: usize,
}

impl Options {
    fn verify(&self, id: &str, text: &str, report: &mut Report) -> Result<()> {
        let mut proof = proof::Derivation::default();
        let partial = self.partial.contains(id);
        let mut found = false;
        for (offset, line) in text.lines().enumerate() {
            let row = ROW.captures(line);
            let candidate = line.contains("候補は") || line.contains("書こうとしている");
            if row.as_ref().is_none_or(|r| &r[1] == "1") || candidate {
                proof.finish(partial, report)?;
            }
            match row {
                Some(row) if row[1].starts_with('@') => {
                    bail!("expand named Fitch rows before verification")
                }
                Some(_) if candidate => {
                    ensure!(
                        self.candidates.contains(id),
                        "unapproved erroneous candidate at line {}",
                        offset + 1
                    );
                    report.excluded_candidate_lines += 1;
                    found = true;
                }
                Some(row) => {
                    found = true;
                    proof.row(&row, self, report).with_context(|| {
                        format!("Fitch row {} at source line {}", &row[1], offset + 1)
                    })?;
                }
                None => ensure!(
                    !BROKEN.is_match(line),
                    "incomplete Fitch row or missing link at line {}",
                    offset + 1
                ),
            }
        }
        proof.finish(partial, report)?;
        ensure!(found, "no Fitch rows");
        Ok(())
    }
}

fn text_file(path: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "expected ordinary file {}",
        path.display()
    );
    fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
}

pub(super) fn rewrite(workspace: &Path, action: &str, args: &[String]) -> Result<()> {
    let [file, output @ ..] = args else {
        bail!("{USAGE}")
    };
    ensure!(matches!(action, "freeze" | "expand"), "{USAGE}");
    let path = workspace_paths::resolve(workspace, workspace, Path::new(file))?;
    let out = output_path(workspace, output)?;
    let draft = labels::rewrite(&text_file(&path)?, action == "freeze")?;
    emit(out.as_deref(), draft.as_bytes())
}

pub(super) fn check(
    workspace: &Path,
    deck: &Path,
    cfg: &DeckConfig,
    route: Option<legacy::Route>,
    args: &[String],
) -> Result<()> {
    let mut opts = Options::default();
    let mut ids = Vec::new();
    let mut list = false;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--fol" => opts.fol = true,
            "--additional" => opts.additional = true,
            "--card" if !list => ids.push(it.next().context("missing card ID")?.clone()),
            "--ids" if !list && ids.is_empty() => {
                list = true;
                let file = it.next().context("missing ID list")?;
                let path = workspace_paths::resolve(workspace, workspace, Path::new(file))?;
                ids.extend(text_file(&path)?.split_whitespace().map(str::to_owned));
            }
            "--candidate" | "--partial" => {
                let id = it.next().context("missing exception ID")?;
                let set = if flag == "--partial" {
                    &mut opts.partial
                } else {
                    &mut opts.candidates
                };
                ensure!(set.insert(id.clone()), "duplicate {flag} {id}");
            }
            _ => bail!("{USAGE}"),
        }
    }
    let selected: BTreeSet<_> = ids.iter().collect();
    ensure!(
        !ids.is_empty() && selected.len() == ids.len(),
        "expected distinct Fitch card IDs"
    );
    ensure!(
        opts.partial
            .iter()
            .chain(&opts.candidates)
            .all(|id| selected.contains(id)),
        "Fitch exception outside selection"
    );
    let mut report = Report::default();
    if list && route.is_none() {
        // Support the original ID list and flat card directory without loading
        // an entire pool. Never interpolate an arbitrary path from the list.
        for id in &ids {
            ensure!(KEY.is_match(id), "invalid Fitch card ID {id}");
            let text = text_file(&deck.join(format!("{id}.md")))?;
            opts.verify(id, &text, &mut report)
                .with_context(|| format!("card {id}"))?;
        }
    } else {
        let loaded;
        let graph = if let Some(route) = &route {
            &route.graph
        } else {
            loaded = load_cards(workspace, deck, cfg)?;
            &loaded
        };
        let mut seen = BTreeSet::new();
        for id in &ids {
            let key = route.as_ref().map_or(id.as_str(), |r| r.canonical(id));
            ensure!(seen.insert(key), "repeated Fitch card {key}");
            let card = graph
                .cards
                .get(key)
                .with_context(|| format!("unknown card {id}"))?;
            let text = text_file(&workspace_paths::resolve(workspace, deck, &card.path)?)?;
            opts.verify(id, &text, &mut report)
                .with_context(|| format!("card {id}"))?;
        }
    }
    ensure!(report.groups > 0, "no Fitch proofs to verify");
    write_json(&report)
}
