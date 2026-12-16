//! Reproducible excerpts are data. No subprocess, interpreter or implicit
//! traversal of a source tree is needed to package or compare a calculation.
use super::*;
use crate::research_harness::native::method::hash;
use std::io::Read;

const FILE: usize = 16 * 1024 * 1024;
const TOTAL: usize = 64 * 1024 * 1024;

pub(super) fn bounded(file: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = file.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        "invalid or oversized Method file"
    );
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "Method file grew while being read");
    Ok(bytes)
}

fn portable(name: &str) -> bool {
    name.len() <= 512
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && part.len() <= 200
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

#[derive(Default)]
struct Workbook {
    files: Artifacts,
    runs: BTreeMap<String, Json>,
    calculations: Vec<Json>,
    used: usize,
    names: HashSet<String>,
}

impl Workbook {
    fn put(&mut self, name: String, data: Vec<u8>) -> Result<()> {
        ensure!(
            self.names.insert(name.to_ascii_lowercase()),
            "duplicate workbook path"
        );
        self.used += data.len();
        ensure!(
            self.used <= TOTAL && self.files.len() < 1024,
            "workbook budget exceeded"
        );
        self.files.insert(name, data);
        Ok(())
    }

    fn include_run(&mut self, root: &Root, id: &str, source_id: &str, src: &Card) -> Result<()> {
        let run = root
            .card(id)
            .filter(|c| c.kind() == "run" && c.get("src").as_str() == Some(source_id))
            .context("step and recorded run need the same local source")?;
        ensure!(
            src.get("origin").as_str() != Some("original"),
            "cannot redistribute original source files"
        );
        let base = paths::local(
            &root.path,
            &root.path,
            src.get("code_root").as_str().context("missing code root")?,
        )?;
        // Only an explicitly recorded, direct Python launch has an unambiguous
        // entry point. Never infer sibling dependencies or copy a directory.
        let cmd = run.get("command");
        let argv = if let Some(s) = cmd.as_str() {
            shlex::split(s)
        } else {
            cmd.as_sequence().and_then(|v| {
                v.iter()
                    .map(|s| s.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
        }
        .context("invalid recorded command")?;
        ensure!(
            argv.len() == 2
                && matches!(argv[0].as_str(), "{python}" | "python3")
                && portable(&argv[1])
                && argv[1].ends_with(".py")
                && !argv[1].starts_with('-'),
            "source packaging needs a direct Python script"
        );
        let cwd = run.text("cwd", ".");
        let entry = if cwd == "." {
            argv[1].clone()
        } else {
            ensure!(portable(&cwd), "invalid run working directory");
            format!("{cwd}/{}", argv[1])
        };
        let path = paths::local(&root.path, &root.path, &format!("runs/{id}.json"))?;
        let raw = bounded(&path, FILE)?;
        let record: Json = serde_json::from_slice(&raw)?;
        let stdout = record["stdout"].as_str().context("missing saved output")?;
        let files = record["files"]
            .as_object()
            .context("missing recorded file list")?;
        let declared = run
            .get("files")
            .as_sequence()
            .context("missing run files")?;
        let names = declared
            .iter()
            .map(|v| v.as_str().context("invalid run file"))
            .collect::<Result<BTreeSet<_>>>()?;
        ensure!(
            record.get("id").is_none_or(|value| value == id)
                && record["exit"].as_i64() == Some(0)
                && record["cwd"] == cwd
                && record["command"] == serde_json::to_value(cmd)?
                && record["stdout_fp"].as_str() == Some(&hash(stdout)[..8])
                && serde_json::from_str::<Json>(stdout)?.is_object()
                && names.len() == declared.len()
                && names.len() == files.len()
                && names.contains(entry.as_str())
                && names.len() <= 256,
            "{id}: missing, stale or failed recorded run"
        );
        let mut pinned = BTreeMap::new();
        for name in names {
            ensure!(
                portable(name) && name.ends_with(".py"),
                "unapproved source path"
            );
            let file = paths::local(&base, &base, name)?;
            let bytes = bounded(&file, FILE)?;
            let normalized = std::str::from_utf8(&bytes)?
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            ensure!(
                files.get(name).and_then(Json::as_str) == Some(&hash(normalized)[..8]),
                "{id}: stale source file {name}"
            );
            pinned.insert(name.to_owned(), hash(&bytes));
            self.put(format!("code/sources/{id}/{name}"), bytes)?;
        }
        let expected = format!("code/expected/{id}.json");
        self.put(expected.clone(), stdout.as_bytes().to_vec())?;
        self.runs.insert(id.to_owned(),json!({"entry":entry,"cwd":cwd,"expected":expected,
            "sha256":hash(stdout),"record_sha256":hash(raw),"card_sha256":hash(bounded(&run.path,FILE)?),
            "files":pinned,"status":"recorded_sources"}));
        Ok(())
    }
}

pub(super) fn build(root: &Root, selection: &Json, full: bool) -> Result<Artifacts> {
    let rows = selection["calculations"]
        .as_array()
        .context("missing excerpt calculations")?;
    ensure!(
        (1..=256).contains(&rows.len()),
        "workbook needs 1–256 selected calculations"
    );
    let mut book = Workbook::default();
    let mut guide = String::from(
        "# 計算の抜粋\n\n教材の対象行を元の行番号とともに収録した。コードの実行は行っていない。\n",
    );
    if full {
        guide.push_str("\n実行記録が指定した Python ファイルと保存済み出力を収録した。依存環境や配布条件は別に確認すること。再計算した JSON は同じ選択条件で `--bundle PLAN_ID --with-sources --check --compare-output RUN=FILE` に渡す。\n");
    }
    for row in rows {
        let id = row["card"]
            .as_str()
            .filter(|id| ID.is_match(id))
            .context("invalid calculation")?;
        let step = root
            .card(id)
            .filter(|c| c.kind() == "step")
            .context("missing calculation card")?;
        let code = step.get("code");
        let src_id = code["src"].as_str().context("missing source ID")?;
        let src = root
            .card(src_id)
            .filter(|c| c.kind() == "source")
            .context("missing local source")?;
        let file = code["file"]
            .as_str()
            .context("missing implementation file")?;
        let lines = check::code_lines(root, step)?.map_err(anyhow::Error::msg)?;
        let text = lines.lines.join("\n");
        ensure!(
            row["sha256"] == hash(&text)
                && !text.trim().is_empty()
                && code
                    .get("fp")
                    .is_none_or(|fp| fp.as_str() == Some(lines.fingerprint().as_str())),
            "{id}: changed or empty code range"
        );
        let snippet = format!("code/ranges/{id}.txt");
        book.put(snippet.clone(), text.as_bytes().to_vec())?;
        writeln!(
            guide,
            "\n## {id}\n\n[対象行](ranges/{id}.txt)（{}–{} 行）",
            lines.first, lines.last
        )?;
        let mut info = row.clone();
        info["snippet"] = json!(snippet);
        if full {
            let evidence = step.refs("evidence");
            ensure!(
                evidence.len() == 1 && ID.is_match(evidence[0]) && code.get("fp").is_some(),
                "{id}: pin the code and select exactly one run before packaging its sources"
            );
            let run = evidence[0];
            if !book.runs.contains_key(run) {
                book.include_run(root, run, src_id, src)?;
            }
            let name = format!("code/sources/{run}/{file}");
            let raw = book
                .files
                .get(&name)
                .context("implementation is not in the recorded files")?;
            let copied = std::str::from_utf8(raw)?
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            ensure!(
                root.card(run).unwrap().get("src").as_str() == Some(src_id)
                    && copied
                        .split('\n')
                        .skip(lines.first as usize - 1)
                        .take(lines.lines.len())
                        .eq(lines.lines.iter().map(String::as_str)),
                "recorded implementation and selected range differ"
            );
            info["run"] = json!(run);
            info["source"] = json!(name);
            writeln!(
                guide,
                "\n[実装](sources/{run}/{file}) · [保存済み出力](expected/{run}.json)"
            )?;
        }
        book.calculations.push(info);
    }
    let checks =
        json!({"schema":"method-workbook-v1","calculations":book.calculations,"runs":book.runs});
    book.put(
        "code/checks.json".to_owned(),
        serde_json::to_vec_pretty(&checks)?,
    )?;
    book.put("code/README.md".to_owned(), guide.into_bytes())?;
    Ok(book.files)
}

// Preserve exact integer comparisons. Only JSON floats get the historical
// tolerance, including inside arrays and objects. Booleans never equal numbers.
fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) if x.is_f64() || y.is_f64() => {
            match (x.as_f64(), y.as_f64()) {
                (Some(x), Some(y)) => (x - y).abs() <= 1e-14_f64.max(1e-12 * x.abs().max(y.abs())),
                _ => false,
            }
        }
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, v)| y.get(key).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

pub(super) fn compare(root: &Root, files: &Artifacts, request: &str) -> Result<()> {
    let (id, name) = request
        .split_once('=')
        .filter(|(id, _)| ID.is_match(id))
        .context("expected RUN=FILE")?;
    let expected = files
        .get(&format!("code/expected/{id}.json"))
        .context("run outside this workbook")?;
    let path = paths::local(&root.path, &root.path, name)?;
    let actual: Json = serde_json::from_slice(&bounded(&path, FILE)?)?;
    ensure!(
        same(&actual, &serde_json::from_slice(expected)?),
        "{id}: computation result differs"
    );
    Ok(())
}
