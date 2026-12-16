//! Explicit typesetting of a trusted Writing deck. The hook, editor and
//! watcher never enter this path. Never interpret a builder from the deck.
use super::{build, check, editor, hash, hook, html, render, structure::Structure, Harness};
use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::{
    latex_book::Engine,
    tex_build::{self, DirectBuild},
};
use hayro_syntax::Pdf;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_FILE: u64 = 128 * 1024 * 1024;

fn bytes(path: &Path) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE,
        "invalid or oversized typesetting file: {}",
        path.display()
    );
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX_FILE, "oversized typesetting file");
    Ok(data)
}

fn pdf_pages(data: Vec<u8>) -> Result<usize> {
    let pdf = Pdf::new(data).map_err(|_| anyhow::anyhow!("invalid or locked typeset PDF"))?;
    let count = pdf.pages().len();
    ensure!(
        (1..=20_000).contains(&count),
        "invalid typeset PDF page count"
    );
    Ok(count)
}

// A blank PATH must never resolve tools in the project or working directory.
fn tool_paths(root: &Path) -> Vec<PathBuf> {
    tex_build::search_paths(env::var_os("PATH").as_deref())
        .into_iter()
        .filter(|p| p.is_absolute() && p.canonicalize().is_ok_and(|dir| !dir.starts_with(root)))
        .collect()
}

// Resolve the same external engine as invoke, without running a probe. An
// unreadable or ambiguous installation may still build, but cannot be reused.
fn engine_identity(root: &Path, engine: Engine) -> Option<Vec<u8>> {
    // Lua I/O and XeTeX can open files outside the recorder.
    if matches!(engine, Engine::LuaLaTeX | Engine::XeLaTeX) {
        return None;
    }
    let paths = tool_paths(root);
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    if matches!(engine, Engine::UpLaTeX | Engine::PLaTeX) {
        digest_tool(&mut digest, root, &paths, "dvipdfmx")?;
        for key in [
            "TEXMF",
            "TEXMFHOME",
            "TEXMFCNF",
            "TEXFONTMAPS",
            "DVIPDFMXINPUTS",
        ] {
            digest.update(env::var_os(key).unwrap_or_default().as_encoded_bytes());
            digest.update(&[0]);
        }
    }
    digest_tool(&mut digest, root, &paths, tex_build::engine_program(engine))?;
    Some(digest.finish().as_ref().to_vec())
}

fn digest_tool(
    digest: &mut ring::digest::Context,
    root: &Path,
    paths: &[PathBuf],
    name: &str,
) -> Option<()> {
    use rustix::fs::{access, Access};
    let program = paths
        .iter()
        .map(|dir| dir.join(name))
        .find(|path| path.is_file() && access(path, Access::EXEC_OK).is_ok())?;
    let file = program.canonicalize().ok()?;
    if file.starts_with(root) {
        return None;
    }
    // Stream even large engines through the accelerated implementation in
    // debug builds. Retain only the 32-byte digest for the current batch.
    for item in [
        file.as_os_str(),
        env::join_paths(paths).ok()?.as_os_str(),
        env::var_os("TEXINPUTS").unwrap_or_default().as_os_str(),
    ] {
        digest.update(item.as_encoded_bytes());
        digest.update(&[0]);
    }
    let mut reader = fs::File::open(file).ok()?.take(MAX_FILE + 1);
    let mut buffer = [0; 32 * 1024];
    loop {
        let n = reader.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    (reader.limit() > 0).then_some(())
}

fn invoke(root: &Path, mut command: Command) -> Result<fs::File> {
    let paths = tool_paths(root);
    ensure!(!paths.is_empty(), "no external TeX tool directories");
    let program = command.get_program().to_string_lossy().into_owned();
    let mut log = tempfile::tempfile()?;
    let mut child = command
        .env("PATH", env::join_paths(paths)?)
        .env("openout_any", "p")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .spawn()
        .with_context(|| format!("start {program} (TeX Live or MacTeX)"))?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(log);
            }
            let start = log.metadata()?.len().saturating_sub(2048);
            log.seek(SeekFrom::Start(start))?;
            let mut tail = Vec::new();
            log.take(2048).read_to_end(&mut tail)?;
            bail!("{program} failed: {}", String::from_utf8_lossy(&tail));
        }
        if started.elapsed() >= Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{program} timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

type Inputs = BTreeMap<PathBuf, String>;

fn installed_tex_resource(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && path.iter().any(|part| {
            part.to_str()
                .is_some_and(|s| s == "texmf" || s.starts_with("texmf-") || s == "texmf.cnf")
        })
}

// Account for local figures and included files beyond the configured sources.
// System packages and fonts are local build environment, not manuscript files.
fn dependencies(root: &Path, recorder: &Path) -> Result<(Inputs, bool)> {
    let mut inputs = Inputs::new();
    let mut recorded = false;
    let mut external = false;
    for line in String::from_utf8(bytes(recorder)?)?.lines() {
        let Some(name) = line.strip_prefix("INPUT ") else {
            continue;
        };
        let path = root.join(name);
        recorded |= path == recorder.with_extension("tex");
        let Ok(relative) = path.strip_prefix(root) else {
            // Absolute manuscript inputs outside the deck cannot be rechecked.
            external |= !path.starts_with(recorder.parent().context("missing TeX stage")?)
                && !installed_tex_resource(&path);
            continue;
        };
        let relative = relative
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .collect::<PathBuf>();
        let file = editor::scoped(root, &relative)?;
        if !inputs.contains_key(&relative) {
            ensure!(inputs.len() < 4096, "too many local TeX inputs");
            inputs.insert(relative, hash(bytes(&file)?));
        }
    }
    Ok((inputs, recorded && !external))
}

fn recheck(root: &Path, inputs: &Inputs, outputs: &hook::Outputs) -> Result<()> {
    ensure!(inputs.len() <= 4096, "too many local TeX inputs");
    for (name, digest) in inputs {
        let path = editor::scoped(root, name)?;
        ensure!(
            !outputs.contains_key(&path)
                && !outputs.keys().any(|p| p
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())),
            "TeX input overlaps an output: {}",
            name.display()
        );
        ensure!(
            hash(bytes(&path)?) == *digest,
            "local TeX input changed: {}",
            name.display()
        );
    }
    Ok(())
}

// The TeX recorder misses files loaded by DVI specials, including images
// named by macros. Walk the actual DVI instructions, accepting only plain
// typesetting and the metadata/link specials emitted by the Japanese template.
// An unknown opcode or incomplete file only disables reuse.
fn plain_dvi(mut data: &[u8]) -> Option<()> {
    if !data.starts_with(&[247, 2]) {
        return None;
    }
    data = data.get(15 + usize::from(*data.get(14)?)..)?;
    let mut post = false;
    loop {
        let (&op, rest) = data.split_first()?;
        data = rest;
        let n = usize::from(op);
        let skip = match op {
            0..=127 | 138 | 140..=142 | 147 | 152 | 161 | 166 | 171..=234 => 0,
            128..=131 => n - 127,
            132 | 137 => 8,
            133..=136 => n - 132,
            139 => 44,
            143..=146 => n - 142,
            148..=151 => n - 147,
            153..=156 => n - 152,
            157..=160 => n - 156,
            162..=165 => n - 161,
            167..=170 => n - 166,
            235..=238 => n - 234,
            239..=242 => {
                let (size, rest) = data.split_at_checked(n - 238)?;
                let len = size.iter().fold(0usize, |v, &b| (v << 8) | usize::from(b));
                let (special, rest) = rest.split_at_checked(len)?;
                if special != b"dvipdfmx:config C 0x0010"
                    && special != b"pdf:eann"
                    && ![
                        "pdf:docinfo<<",
                        "pdf:docview<<",
                        "pdf:dest (",
                        "pdf:outline ",
                        "pdf:bann<<",
                        "pdf:majorversion ",
                        "pdf:minorversion ",
                    ]
                    .iter()
                    .any(|prefix| special.starts_with(prefix.as_bytes()))
                {
                    return None;
                }
                data = rest;
                continue;
            }
            243..=246 => {
                // Font definition: number, checksum, scale, design size, area and name.
                let head = n - 242 + 12;
                head + 2 + usize::from(*data.get(head)?) + usize::from(*data.get(head + 1)?)
            }
            248 if !post => {
                post = true;
                28
            }
            249 if post => {
                let padding = data.get(5..)?;
                return (data[4] == 2 && padding.len() >= 4 && padding.iter().all(|b| *b == 223))
                    .then_some(());
            }
            _ => return None,
        };
        data = data.get(skip..)?;
    }
}

// dvipdfmx can also find local font maps, virtual fonts and configuration
// without any specials. Require Kpathsea's file-open trace and decline reuse
// for anything outside the staged DVI and the installed TeX trees.
fn converter_tracked(root: &Path, dvi: &Path, mut log: fs::File) -> Option<()> {
    const MAX_TRACE: u64 = 4 * 1024 * 1024;
    log.rewind().ok()?;
    let mut trace = String::new();
    log.take(MAX_TRACE + 1).read_to_string(&mut trace).ok()?;
    if trace.len() as u64 > MAX_TRACE {
        return None;
    }
    let mut recorded = false;
    let mut config = false;
    for line in trace.lines() {
        // Progress characters such as "[1" may precede the trace.
        let Some((_, open)) = line.split_once("kdebug:fopen(") else {
            continue;
        };
        let (path, mode) = open.split_once(") => ")?.0.rsplit_once(", ")?;
        match mode {
            "wb" | "w" => continue,
            "rb" | "r" => (),
            _ => return None,
        }
        let path = Path::new(path);
        if path == dvi {
            recorded = true;
            continue;
        }
        if !installed_tex_resource(path)
            || path.starts_with(root)
            || path.canonicalize().ok()?.starts_with(root)
        {
            return None;
        }
        config |= path.ends_with("dvipdfmx.cfg");
    }
    (recorded && config).then_some(())
}

struct Compiled {
    _stage: tempfile::TempDir,
    pdf: PathBuf,
    digest: String,
    pages: usize,
    inputs: Inputs,
    passes: usize,
    tracked: bool,
}

fn compile(root: &Path, engine: Engine, tex: &str) -> Result<Compiled> {
    let stage = tempfile::tempdir()?;
    let out = stage.path().canonicalize()?;
    let staged = out.join("draft.tex");
    fs::write(&staged, tex)?;
    let mut build = DirectBuild::new(engine, root, &staged, &out)?;
    let mut passes = 0;
    let mut inputs = Inputs::new();
    // The engine recorder does not see every file read by helper programs.
    // When an optional input is absent it leaves no recorder entry.
    let mut tracked = !tex.contains(r"\IfFileExists") && !tex.contains(r"\InputIfFileExists");
    loop {
        invoke(root, build.engine_command())?;
        passes += 1;
        let data = bytes(&out.join("draft.log"))?;
        let log = String::from_utf8_lossy(&data);
        let (pass_inputs, recorded) = dependencies(root, &out.join("draft.fls"))?;
        tracked &= recorded;
        for (file, digest) in pass_inputs {
            if let Some(previous) = inputs.get(&file) {
                ensure!(
                    previous == &digest,
                    "local TeX input changed between passes"
                );
            } else {
                ensure!(inputs.len() < 4096, "too many local TeX inputs");
                inputs.insert(file, digest);
            }
        }
        if let Some(command) = build.bibliography_command(&log)? {
            tracked = false;
            invoke(root, command)?;
        }
        if !build.should_rerun(&log) {
            for unresolved in [
                "There were undefined references",
                "There were undefined citations",
                "There were multiply-defined labels",
                "Rerun to get cross-references right",
                "Please (re)run Biber",
                "Please rerun LaTeX",
            ] {
                ensure!(
                    !log.contains(unresolved),
                    "typesetting incomplete: {unresolved}"
                );
            }
            break;
        }
    }
    if let Some(mut converter) = build.converter_command() {
        let dvi = out.join("draft.dvi");
        tracked = tracked && bytes(&dvi).ok().and_then(|data| plain_dvi(&data)).is_some();
        if tracked {
            converter.env("KPATHSEA_DEBUG", "4");
        }
        let log = invoke(root, converter)?;
        tracked = tracked && converter_tracked(root, &dvi, log).is_some();
    }
    let pdf = out.join("draft.pdf");
    let data = bytes(&pdf)?;
    let digest = hash(&data);
    let pages = pdf_pages(data)?;
    Ok(Compiled {
        _stage: stage,
        pdf,
        digest,
        pages,
        inputs,
        passes,
        tracked,
    })
}

struct Target {
    tex: PathBuf,
    text: String,
    pdf: PathBuf,
    key: String,
    sections: Option<i64>,
    stamp: PathBuf,
    prior: Option<(Value, usize)>,
}

// Bind the complete dependency list to the engine and the checked stamp. A
// legacy stamp can establish ownership, but never certifies a cache hit.
fn receipt(record: &Value, identity: &[u8]) -> String {
    hash(
        json!([
            "writing-typeset-v2",
            identity,
            record["engine"],
            record["source"],
            record["tex"],
            record["digest"],
            record["pages"],
            record["inputs"],
            record["output"],
            record["path"]
        ])
        .to_string(),
    )
}

impl Target {
    fn reusable(&self, source: &str, engine: Engine, identity: &[u8]) -> Option<Inputs> {
        let (record, pages) = self.prior.as_ref()?;
        if record["source"] != source
            || record["engine"] != engine.name()
            || record["tex"] != hash(&self.text)
            || record["pages"] != *pages
            || record["receipt"] != receipt(record, identity)
        {
            return None;
        }
        serde_json::from_value(record["inputs"].clone()).ok()
    }
}

enum Prepared {
    Reused(Inputs),
    Built(Compiled),
}

pub(super) fn run(root: &Path, engine: Option<&str>, incremental: bool) -> Result<i32> {
    let engine = engine
        .map(|name| {
            tex_build::engine_hint(name)
                .context("select pdflatex, lualatex, xelatex, platex or uplatex")
        })
        .transpose()?;
    let root = editor::editor_root(Some(root))?;
    let _lock = editor::lock_directory(&root)?;
    let config = editor::scoped(&root, Path::new("harness.toml"))?;
    let initial = fs::read(&config)?;
    let mut h = Harness::load(Some(&root))?;
    ensure!(
        !h.cfg.contains_key("html_index"),
        "shared html_index needs a manual build"
    );
    let settings = h.cfg.get("build").and_then(toml::Value::as_table);
    if let Some(pdf) = settings.and_then(|s| s.get("pdf")) {
        ensure!(
            pdf.as_bool() == Some(true),
            "PDF disabled or invalid [build] pdf"
        );
    }
    let names = build::targets(settings)?;
    ensure!(names.len() <= 32, "too many TeX targets");
    let paper = editor::configured_path(&h, "paper_dir", "paper")?;
    let cards_dir = editor::configured_path(&h, "cards_dir", "cards")?;
    let files = editor::card_paths(&cards_dir)?;
    let protected = hook::sources(&h)?;
    let source = h.source_hash()?;
    let (cards, errors) = h.parse_cards(files, |path| {
        editor::source_text(path).map(|s| editor::normalized(&s))
    })?;
    let structure = Structure::load(&h)?.context("no structure.yaml")?;
    let diagnostics = check::check(&h, &cards, errors, Some(&structure))?;
    ensure!(
        diagnostics.errors.is_empty(),
        "build stopped: {}",
        diagnostics.errors.join("; ")
    );
    let (current, mut outputs) = hook::snapshot(&h, &source)?;
    ensure!(
        current || engine.is_some(),
        "missing or outdated TeX/HTML outputs"
    );
    let mut targets = Vec::new();
    let mut seen = BTreeSet::new();
    for (name, sections) in names {
        let (tex, text) = render::document(&h, &cards, &structure, name, sections)?;
        let pdf = editor::scoped(&paper, &Path::new(name).with_extension("pdf"))?;
        ensure!(
            !protected.contains(&pdf) && seen.insert(pdf.to_string_lossy().to_lowercase()),
            "conflicting PDF target"
        );
        // The historical pdf:{name} stamp contains only the configured
        // command's exit status. Keep its lifecycle separate from ownership.
        let key = format!("typeset:{name}");
        let stamp = editor::scoped(
            &paper,
            Path::new(&format!(".build-stamps/{}.json", hash(&key))),
        )?;
        let record: Option<Value> = if stamp.try_exists()? {
            let data = bytes(&stamp)?;
            let record: Value = serde_json::from_slice(&data)?;
            ensure!(
                record["output"] == key
                    && record["path"].as_str() == pdf.strip_prefix(&root)?.to_str(),
                "PDF edited or untracked: {name}"
            );
            outputs.insert(stamp.clone(), Some(hash(data)));
            Some(record)
        } else {
            outputs.insert(stamp.clone(), None);
            None
        };
        let prior = if pdf.try_exists()? {
            let record = record.context("untracked PDF, review before typesetting")?;
            let data = bytes(&pdf)?;
            let digest = hash(&data);
            ensure!(
                record["ok"] == true && record["digest"] == digest,
                "PDF edited or untracked: {name}"
            );
            outputs.insert(pdf.clone(), Some(digest));
            Some((record, pdf_pages(data)?))
        } else {
            outputs.insert(pdf.clone(), None);
            None
        };
        if current {
            ensure!(
                outputs.get(&tex).and_then(Option::as_ref) == Some(&hash(&text)),
                "TeX differs from current rendering: {name}"
            );
        }
        targets.push(Target {
            tex,
            text,
            pdf,
            key,
            sections,
            stamp,
            prior,
        });
    }
    ensure!(
        fs::read(config)? == initial && h.source_hash()? == source,
        "writing inputs changed, retry"
    );
    let Some(engine) = engine else {
        let mut verified = Vec::new();
        for target in targets {
            let (record, pages) = target.prior.context("missing typeset PDF")?;
            ensure!(
                record["source"] == source
                    && record["tex"] == hash(&target.text)
                    && record["pages"] == pages,
                "outdated PDF: {}",
                target.key
            );
            recheck(
                &root,
                &serde_json::from_value(record["inputs"].clone())?,
                &outputs,
            )?;
            verified.push(json!({"path":record["path"],"engine":record["engine"],"pages":pages,"sha256":record["digest"]}));
        }
        ensure!(h.source_hash()? == source, "writing inputs changed, retry");
        println!(
            "{}",
            json!({"source":source,"verified":verified,"warnings":diagnostics.warnings})
        );
        return Ok(0);
    };
    let identity = engine_identity(&root, engine);
    // Stage every miss before publishing. A cached target may change while a
    // sibling is running TeX, so it remains part of the final batch checks.
    let mut prepared = Vec::with_capacity(targets.len());
    for target in &targets {
        let hit = identity
            .as_deref()
            .filter(|_| incremental && current)
            .and_then(|id| target.reusable(&source, engine, id))
            .filter(|inputs| recheck(&root, inputs, &outputs).is_ok());
        prepared.push(match hit {
            Some(inputs) => Prepared::Reused(inputs),
            None => Prepared::Built(compile(&root, engine, &target.text)?),
        });
    }
    // A previously checked input can change even when every target hits.
    ensure!(
        identity == engine_identity(&root, engine),
        "TeX engine changed during typesetting"
    );
    for item in &prepared {
        let inputs = match item {
            Prepared::Reused(inputs) => inputs,
            Prepared::Built(result) => &result.inputs,
        };
        recheck(&root, inputs, &outputs)?;
    }
    ensure!(h.source_hash()? == source, "writing inputs changed, retry");
    let (_, mut latest) = hook::snapshot(&h, &source)?;
    // Recheck the entire set before publishing the first TeX, HTML or PDF.
    // Per-file publication checks still guard changes after this point.
    for path in targets.iter().flat_map(|t| [&t.pdf, &t.stamp]) {
        let path = editor::scoped(&root, path.strip_prefix(&root)?)?;
        let digest = if path.try_exists()? {
            Some(hash(bytes(&path)?))
        } else {
            None
        };
        latest.insert(path, digest);
    }
    ensure!(latest == outputs, "outputs changed during typesetting");
    h.hook_outputs = Some(outputs);
    if !current {
        for t in &targets {
            let name = t
                .tex
                .file_name()
                .context("missing TeX target name")?
                .to_string_lossy();
            h.publish(&t.tex, &format!("tex:{name}"), &t.text, &source, t.sections)?;
        }
        html::viewer(&h, &cards, Vec::new(), Some(&structure), &source)?;
        html::reader(&h, &cards, &structure, &source)?;
    }
    for (t, item) in targets.into_iter().zip(prepared) {
        let Prepared::Built(result) = item else {
            println!("{}: reused, 0 passes", t.key);
            continue;
        };
        let data = bytes(&result.pdf)?;
        ensure!(hash(&data) == result.digest, "staged PDF changed");
        hook::publish(&h, h.hook_outputs.as_ref().unwrap(), &t.pdf, &data, &source)?;
        let mut record = json!({"output":t.key,"path":t.pdf.strip_prefix(&root)?,"ok":true,"source":source,
            "tex":hash(t.text),"digest":result.digest,"pages":result.pages,"inputs":result.inputs,
            "engine":engine.name(),"time":chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()});
        if let Some(id) = identity.as_deref().filter(|_| result.tracked) {
            record["receipt"] = Value::String(receipt(&record, id));
        }
        h.save_stamp(&t.key, &record)?;
        println!(
            "{}: {} pages, {} passes, {}",
            t.key, result.pages, result.passes, result.digest
        );
    }
    Ok(0)
}
