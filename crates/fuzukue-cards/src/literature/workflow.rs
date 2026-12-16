//! Named, local-only reading workflows over immutable published editions.
//! No shell steps, background dispatch, network requests or implicit approvals.
mod catalog;
mod engine;
mod history;
mod recipe;
use super::*;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};

fn valid_name(s: &str) -> bool {
    s.len() <= 48
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn is_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Default)]
struct Options<'a> {
    others: BTreeMap<String, String>,
    query: Option<&'a str>,
    since: Option<&'a str>,
    confirm: Option<&'a str>,
    basis: Option<&'a str>,
    keep: Option<BTreeSet<String>>,
    stats: bool,
}

impl<'a> Options<'a> {
    fn parse(op: &str, flags: &'a [String]) -> Result<Self> {
        let mut opts = Self::default();
        let mut it = flags.iter().map(String::as_str);
        while let Some(flag) = it.next() {
            let mut arg = || {
                it.next()
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    .context("missing workflow option value")
            };
            match (op, flag) {
                (_, "--query") if opts.query.is_none() => {
                    let value = arg()?.trim();
                    ensure!(
                        !value.is_empty()
                            && value.len() <= 512
                            && !value.chars().any(char::is_control),
                        "invalid workflow search"
                    );
                    opts.query = Some(value);
                }
                (_, "--also") => {
                    let (a, b) = arg()?
                        .split_once('=')
                        .context("--also requires alias=Sibling")?;
                    ensure!(
                        valid_name(a) && opts.others.insert(a.into(), b.into()).is_none(),
                        "invalid or duplicate alias"
                    );
                }
                ("plan" | "save", "--since") if opts.since.is_none() => opts.since = Some(arg()?),
                ("save", "--confirm") if opts.confirm.is_none() => opts.confirm = Some(arg()?),
                ("decide", "--basis") if opts.basis.is_none() => opts.basis = Some(arg()?),
                ("decide", "--none") if opts.keep.is_none() => opts.keep = Some(BTreeSet::new()),
                ("decide", "--keep") if opts.keep.is_none() => {
                    let mut keep = BTreeSet::new();
                    for key in arg()?.split(',') {
                        ensure!(
                            !key.is_empty() && keep.insert(key.to_string()),
                            "empty or duplicate selection"
                        );
                    }
                    opts.keep = Some(keep);
                }
                ("plan" | "save", "--stats") if !opts.stats => opts.stats = true,
                _ => bail!("unknown or duplicate workflow option {flag}"),
            }
        }
        ensure!(
            op != "save" || opts.confirm.is_some_and(is_hash),
            "expected --confirm SHA256"
        );
        ensure!(
            op != "decide" || (opts.basis.is_some_and(is_hash) && opts.keep.is_some()),
            "expected --basis SHA256 and --keep KEY,... or --none"
        );
        Ok(opts)
    }
}

fn execute(root: &Path, args: &[String]) -> Result<Json> {
    let start = std::time::Instant::now();
    let mut input = Input::new(root)?;
    let (verb, args) = args
        .split_first()
        .context("expected workflow init, list, plan, decide, save or history")?;
    let op = verb.as_str();
    let writes = matches!(op, "init" | "save" | "decide");
    #[cfg(unix)]
    let _lock = if writes {
        let dir = input::open_directory(root)?;
        rustix::fs::flock(&dir, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context("another literature edit is active")?;
        Some(dir)
    } else {
        None
    };
    if writes {
        input.snapshot = Some(input::Snapshot::default());
    }
    Harness::parse_config(&input.read(Path::new("harness.toml"))?)?;
    let folder = Path::new("workflows");
    if op == "list" && args.is_empty() {
        let names: Vec<String> = input
            .list(folder, "toml")?
            .iter()
            .filter_map(|p| {
                p.file_stem()?
                    .to_str()
                    .filter(|s| valid_name(s))
                    .map(str::to_owned)
            })
            .collect();
        return Ok(json!({"workflows":names}));
    }
    let (name, args) = args.split_first().context("expected workflow name")?;
    ensure!(
        valid_name(name),
        "expected a workflow ID with 1..48 ASCII letters, digits, - or _, starting with a letter"
    );
    let file = folder.join(format!("{name}.toml"));
    if op == "init" {
        let template = match args {
            [] => "reading",
            [flag, value] if flag == "--template" => value,
            _ => bail!("expected workflow init NAME [--template reading|trace|review]"),
        };
        ledger::create_text(root, &file, recipe::template(template)?)?;
        return Ok(json!({"path":file,"template":template}));
    }
    if op == "history" && args.is_empty() {
        return history::list(&mut input, name);
    }
    ensure!(
        matches!(op, "plan" | "save" | "decide"),
        "invalid workflow command"
    );
    let (step, args) = if op == "decide" {
        let (step, args) = args.split_first().context("missing selection step")?;
        ensure!(valid_name(step), "invalid selection step");
        (Some(step), args)
    } else {
        (None, args)
    };
    let opts = Options::parse(op, args)?;
    let text = input.read(&file)?;
    let mut catalog = catalog::Catalog::load(root, &opts.others)?;
    let mut plan = engine::evaluate(
        name,
        &text,
        &mut input,
        &mut catalog,
        &opts.others,
        opts.query,
    )?;
    if let Some(previous) = opts.since {
        history::diff(&mut input, &mut plan, previous)?;
    }
    let markdown = history::render(&plan, &text)?;
    let confirmation = hash(markdown.as_bytes());
    let target = history::path(name, &confirmation);
    if writes {
        if op == "save" {
            ensure!(
                !plan.blocked,
                "narrow the plan or resolve pending choices before saving"
            );
            ensure!(
                opts.confirm == Some(&confirmation),
                "workflow changed since preview; plan again"
            );
        }
        catalog.verify()?;
        ensure!(
            input.snapshot.as_ref().unwrap().matches(root)?,
            "workflow inputs changed; plan again"
        );
    }
    let mut response = if let Some(step) = step {
        let gate = plan
            .pending
            .iter()
            .find(|p| &p.id == step && Some(p.basis.as_str()) == opts.basis)
            .context("pending review not found or candidates changed; plan again")?;
        gate.decide(root, name, opts.keep.unwrap())?
    } else if op == "save" {
        let old = input.read_optional(&target)?;
        if let Some(ref saved) = old {
            ensure!(saved == &markdown, "existing workflow snapshot has changed");
        } else {
            ledger::create_text(root, &target, &markdown)?;
        }
        json!({"path":target,"created":old.is_none(),"count":plan.count,"confirmation":confirmation})
    } else {
        let mut response = serde_json::to_value(&plan)?;
        response["confirmation"] = json!(confirmation);
        response["path"] = json!(target);
        response
    };
    if opts.stats {
        response["stats"] = json!({"elapsed_ms":start.elapsed().as_millis(),"model_calls":0,
            "items_indexed":catalog.nodes.len(),"collection_bytes":markdown.len(),"index_count":catalog.revisions.len()});
    }
    Ok(response)
}

pub(super) fn run(root: &Path, args: &[String]) -> Result<bool> {
    let result = execute(root, args)?;
    println!("{result}");
    Ok(true)
}
