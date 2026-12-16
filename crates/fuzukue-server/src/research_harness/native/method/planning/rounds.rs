//! Local review assignments. The default inspection never consults a meter.
//! Only a second, explicitly pinned request can add a plan or a supplied receipt.
use super::*;
use std::io::{Read, Write};
mod matching;
mod meter;

fn bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "invalid Method input"
    );
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "Method input too large");
    Ok(data)
}
fn seconds() -> Result<f64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs_f64())
}
fn relative<'a>(root: &Path, path: &'a Path) -> Result<&'a str> {
    path.strip_prefix(root)?
        .to_str()
        .context("expected UTF-8 workspace path")
}

fn assignment(root: &Path, job: &Path, name: &str, assist: Option<&str>) -> Result<Json> {
    ensure!(
        matches!(assist, None | Some("locate" | "compare")),
        "unknown assistant"
    );
    let mut task = pending(root, name)?;
    let stage = task["stage"].as_str().context("missing stage")?.to_owned();
    if stage == "checked" {
        task["state"] = json!("CHECKED");
        return Ok(task);
    }
    let (source, _) = record(&local(job, "source.json")?)?;
    let meter = match source.get("meter") {
        Some(path) => path.as_str().context("invalid job meter path")?,
        None => "local/review/book-pace.jsonl",
    };
    let meter = local(root, meter)?;
    let pace = meter::read(&meter, seconds()?);
    let role = assist.unwrap_or(&stage);
    // Families are routing hints. Never freeze a model version in a queue.
    // The host resolves current versions and honors fixed role settings.
    let (class, family, instruction) = match role {
        "locate" => (
            "light",
            "terra",
            "指定範囲の式、実装行、表示崩れの場所だけを報告する。",
        ),
        "compare" => ("light", "luna", "指定した入力の機械的な照合だけを行う。"),
        "plan" => (
            "analysis",
            "sol",
            "原著の版、既存の読解、実装を照合し、各範囲と問いを計画する。",
        ),
        "write" => (
            "substantive",
            "astra",
            "指定範囲の訳と根拠を整え、式と実装、計算と実行記録を照合する。",
        ),
        "review" => (
            "analysis",
            "sol",
            "執筆者とは別の担当で、原文、証明、配列の各成分と図の出典を確認する。",
        ),
        "assemble" => (
            "substantive",
            "astra",
            "原著順に統合し、忠実訳、通読、付録、講義、検査結果を用意する。",
        ),
        "inspect" => (
            "analysis",
            "sol",
            "統合担当とは別の担当で、出典範囲、未確認事項、初見答案、HTML と印刷を点検する。",
        ),
        _ => anyhow::bail!("invalid stage"),
    };
    let (existing, lectures) =
        if assist.is_none() && matches!(stage.as_str(), "plan" | "write" | "assemble") {
            matching::discover(root, source["sha256"].as_str().context("missing PDF hash")?)?
        } else {
            (vec![], vec![])
        };
    task["state"] = json!(if pace["hold"] == true {
        "HOLD"
    } else {
        "READY"
    });
    task["task_class"] = json!(class);
    task["family_hint"] = json!(family);
    task["task"] = json!(instruction);
    task["role"] = json!(role);
    task["pdf"] = source["pdf"].clone();
    task["existing"] = source
        .get("existing")
        .cloned()
        .unwrap_or_else(|| json!(existing));
    task["lectures"] = json!(lectures);
    task["budget"] = pace;
    task["assistance_only"] = json!(assist.is_some());
    task["proposal_only"] = json!(true);
    Ok(task)
}

// Recheck the same physical files when resuming a saved receipt, including
// legacy jobs that stored absolute paths inside the workspace.
#[derive(Default)]
pub(super) struct Deliverables {
    #[cfg(unix)]
    seen: BTreeSet<(u64, u64)>,
}
impl Deliverables {
    pub(super) fn check(&mut self, root: &Path, job: &Path, name: &str) -> Result<PathBuf> {
        let file = local(root, name)?;
        ensure!(
            (relative(root, &file)? == name || file.to_str() == Some(name))
                && !file.starts_with(job.join("accepted"))
                && file != job.join("source.json")
                && file != job.join("plan.json"),
            "invalid or reserved receipt file"
        );
        #[cfg(unix)]
        if file.try_exists()? {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata()?;
            ensure!(
                self.seen.insert((meta.dev(), meta.ino())),
                "duplicate deliverable"
            );
        }
        Ok(file)
    }
}

fn receipt(root: &Path, job: &Path, task: &Json, mut data: Json) -> Result<(String, Json)> {
    let stage = task["stage"].as_str().context("missing stage")?;
    ensure!(
        matches!(stage, "write" | "review" | "assemble" | "inspect"),
        "stage does not accept a receipt"
    );
    let id = task["unit"]["id"].as_str().context("missing unit")?;
    ensure!(
        data["basis"] == task["basis"] && data.get("at").is_none(),
        "receipt does not match assignment"
    );
    let names = data["files"]
        .as_array()
        .filter(|v| (1..=256).contains(&v.len()))
        .context("expected receipt file list")?;
    let mut files = BTreeMap::new();
    let mut outputs = Deliverables::default();
    for name in names {
        let name = name.as_str().context("invalid receipt file")?;
        ensure!(
            Path::new(name).is_relative(),
            "expected a relative receipt file"
        );
        let file = outputs.check(root, job, name)?;
        ensure!(
            files.insert(name.to_owned(), digest(&file)?).is_none(),
            "duplicate file"
        );
    }
    data["files"] = json!(files);
    let previous = match stage {
        "review" => Some("write"),
        "inspect" => Some("assemble"),
        _ => None,
    };
    let author = if let Some(prev) = previous {
        let (prior, sha) = record(&local(job, &format!("accepted/{id}/{prev}.json"))?)?;
        ensure!(task["basis"] == sha, "previous receipt changed");
        prior["worker"]
            .as_str()
            .context("missing previous worker")?
            .to_owned()
    } else {
        String::new()
    };
    validate_receipt(&data, id, stage, &author)?;
    Ok((format!("accepted/{id}/{stage}.json"), data))
}

fn start(root: &Path, pdf: &str, meter: Option<&str>) -> Result<Json> {
    let mut file = local(root, pdf)?;
    if file.is_dir() {
        let choices = fs::read_dir(&file)?
            .collect::<std::io::Result<Vec<_>>>()?
            .into_iter()
            .map(|e| e.path())
            .filter(|f| f.extension().is_some_and(|s| s.eq_ignore_ascii_case("pdf")))
            .collect::<Vec<_>>();
        ensure!(choices.len() == 1, "select one PDF");
        file = local(root, relative(root, &choices[0])?)?;
    }
    let raw = bounded(&file, 128 << 20)?;
    let sha = hash(&raw);
    let doc = hayro_syntax::Pdf::new(raw).map_err(|_| anyhow::anyhow!("invalid PDF"))?;
    let pages = doc.pages().len();
    ensure!((1..=20000).contains(&pages), "invalid PDF page count");
    let meter = local(root, meter.unwrap_or("local/review/book-pace.jsonl"))?;
    let (existing, _) = matching::discover(root, &sha)?;
    Ok(
        json!({"pdf":relative(root,&file)?,"sha256":sha,"pages":pages,"meter":relative(root,&meter)?,"existing":existing}),
    )
}

struct Proposal {
    target: String,
    payload: Json,
    prior: Option<String>,
    preview: Json,
    token: String,
}
fn proposal(root: &Path, job: &Path, name: &str, args: &Args<'_>) -> Result<Proposal> {
    let (target, payload, inputs) = if let Some(pdf) = args.get("--start") {
        (
            "source.json".to_owned(),
            start(root, pdf, args.get("--meter"))?,
            json!({}),
        )
    } else {
        let task = pending(root, name)?;
        let (source, source_sha) = record(&local(job, "source.json")?)?;
        let file = args
            .get("--plan-file")
            .or_else(|| args.get("--accept"))
            .context("missing proposal")?;
        let (raw, sha) = record(&local(root, file)?)?;
        let plan = local(job, "plan.json")?;
        let plan_sha = plan.try_exists()?.then(|| digest(&plan)).transpose()?;
        let inputs = json!({"source":source_sha,"plan":plan_sha,"request":sha,"task":task});
        if args.get("--plan-file").is_some() {
            ensure!(task["stage"] == "plan", "plan already exists");
            validate_plan(
                &raw,
                source["sha256"].as_str().context("missing source hash")?,
                source["pages"].as_u64().context("missing pages")?,
            )?;
            ("plan.json".to_owned(), raw, inputs)
        } else {
            let (target, data) = receipt(root, job, &task, raw)?;
            (target, data, inputs)
        }
    };
    let path = local(job, &target)?;
    let prior = path.try_exists()?.then(|| digest(&path)).transpose()?;
    ensure!(
        prior.is_none() || args.get("--accept").is_some(),
        "existing plan or source is immutable; use --next"
    );
    let preview = json!({"destination":relative(root,&path)?,"previous_sha256":prior,"record":payload,"inputs":inputs});
    let token = hash(json_tokens(&preview, true));
    Ok(Proposal {
        target,
        payload,
        prior,
        preview,
        token,
    })
}

fn persist(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn command(root: &Path, args: &Args<'_>) -> Result<Json> {
    let name = args.get("--job").context("missing job")?;
    let job = local(root, name)?;
    let actions = ["--start", "--plan-file", "--accept"]
        .into_iter()
        .filter(|k| args.get(k).is_some())
        .count();
    let next = args.flags.contains("--next");
    let confirm = args.get("--confirm");
    ensure!(
        actions + usize::from(next) <= 1
            && (args.get("--assist").is_none() || next)
            && (args.get("--meter").is_none() || args.get("--start").is_some())
            && (confirm.is_none() || actions == 1),
        "invalid rounds options"
    );
    if next {
        return assignment(root, &job, name, args.get("--assist"));
    }
    if actions == 0 {
        return pending(root, name);
    }
    ensure!(root != job, "choose a separate job directory");
    let mut p = proposal(root, &job, name, args)?;
    let Some(confirm) = confirm else {
        p.preview["confirmation"] = json!(p.token);
        p.preview["written"] = json!(false);
        return Ok(p.preview);
    };
    ensure!(confirm == p.token, "changed proposal; preview again");
    // Serialize updates to a job on its immutable source. Initial creation
    // needs no lock: it can only create source.json if it is still absent.
    let mut _guard = None;
    if p.target != "source.json" {
        let lock = fs::File::open(local(&job, "source.json")?)?;
        lock.try_lock().context("job is busy")?;
        _guard = Some(lock);
        p = proposal(root, &job, name, args)?;
        ensure!(confirm == p.token, "job or files changed; preview again");
    }
    let path = local(&job, &p.target)?;
    fs::create_dir_all(path.parent().context("missing job parent")?)?;
    ensure!(
        local(root, relative(root, &path)?)? == path,
        "unsafe job path"
    );
    if let Some(previous) = &p.prior {
        let raw = bounded(&path, 16 << 20)?;
        ensure!(hash(&raw) == *previous, "receipt changed");
        let backup = path.with_extension(format!("{previous}.json"));
        persist(&backup, &raw, false)?;
    }
    if p.target == "source.json" {
        p.payload["started"] = json!(seconds()?)
    }
    if args.get("--accept").is_some() {
        p.payload["at"] = json!(seconds()?)
    }
    let bytes = serde_json::to_vec(&p.payload)?;
    ensure!(bytes.len() <= 16 << 20, "oversized proposal");
    if let Some(previous) = &p.prior {
        ensure!(digest(&path)? == *previous, "receipt changed")
    }
    persist(&path, &bytes, p.prior.is_some())?;
    Ok(
        json!({"written":true,"destination":p.preview["destination"],"fingerprint":hash(bytes),"previous_sha256":p.prior}),
    )
}
