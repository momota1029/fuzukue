use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

mod method;
mod writing;

pub(super) const USAGE: &str = "Usage: secretaire research-harness <command>\n\
    \x20 export-skills <new-dir>\n\
    \x20 cards <workspace> <deck>\n\
    \x20 method [--root DIR] <init|check|status|anchor|set-status|run|html|reader|list|show|search|new|closure|impact|graph|fingerprints>\n\
    \x20 writing [--root DIR] <init|check|build|render|read|anchor|load|html|exemplar|status|graph|impact|terms|new|inspect|preview-edit|save-edit|save-comments>\n\
    \x20 comment-layer PAGE [--lang TAG] [--out FILE]";

pub(super) fn dispatch(args: &[OsString]) -> i32 {
    match run(args) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{error:#}");
            1
        }
    }
}

fn run(args: &[OsString]) -> Result<i32> {
    let Some(args) = args.iter().map(|arg| arg.to_str()).collect::<Option<Vec<_>>>() else {
        eprintln!("{USAGE}\nArguments must be UTF-8.");
        return Ok(2);
    };
    let group = args[0];
    let mut args = &args[1..];
    let mut root = None;
    if group != "comment-layer" {
        if let Some([value, tail @ ..]) = args.strip_prefix(&["--root"]) {
            root = Some(Path::new(value));
            args = tail;
        } else if let Some(value) = args.first().and_then(|arg| arg.strip_prefix("--root=")) {
            root = Some(Path::new(value));
            args = &args[1..];
        }
    }
    if matches!(args, ["--help" | "-h"]) || args.is_empty() && group != "comment-layer" {
        println!("{USAGE}");
        return Ok(if args.is_empty() { 2 } else { 0 });
    }

    let (command, rest) = if group == "comment-layer" {
        ("comment-layer", args)
    } else {
        (args[0], &args[1..])
    };
    let spec = match group {
        "method" => method::spec(command),
        "writing" => writing::spec(command),
        "comment-layer" => Some(Spec::new("PAGE [--lang TAG] [--out FILE]", 1, 1, &["--lang", "--out"], &[])),
        _ => unreachable!(),
    };
    let Some(spec) = spec else {
        eprintln!("{USAGE}\nUnknown {group} command: {command}");
        return Ok(2);
    };
    let prefix = if group == command { group.to_owned() } else { format!("{group} {command}") };
    let usage = format!("Usage: secretaire research-harness {prefix} {}", spec.usage);
    let parsed = match spec.parse(rest) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            println!("{}", usage.trim_end());
            return Ok(0);
        }
        Err(error) => {
            eprintln!("{}\n{error}", usage.trim_end());
            return Ok(2);
        }
    };
    match group {
        "method" => method::run(command, root, &parsed),
        "writing" => writing::run(command, root, &parsed),
        "comment-layer" => {
            let source = Path::new(parsed.pos[0]);
            let output = parsed.get("--out").map(Path::new).unwrap_or(source);
            let html = fuzukue_reading::html::inject_comment_layer(&read(source)?, parsed.get("--lang"));
            fs::write(output, html).with_context(|| format!("write {}", output.display()))?;
            println!("-> {}", display_path(output));
            Ok(0)
        }
        _ => unreachable!(),
    }
}

struct Spec {
    usage: &'static str,
    min: usize,
    max: usize,
    values: &'static [&'static str],
    flags: &'static [&'static str],
    required: Option<&'static str>,
    variadic: Option<&'static str>,
    repeatable: Option<&'static str>,
}

impl Spec {
    const fn new(
        usage: &'static str,
        min: usize,
        max: usize,
        values: &'static [&'static str],
        flags: &'static [&'static str],
    ) -> Self {
        Self { usage, min, max, values, flags, required: None, variadic: None, repeatable: None }
    }

    const fn requiring(mut self, option: &'static str) -> Self {
        self.required = Some(option);
        self
    }

    const fn variadic(mut self, option: &'static str) -> Self {
        self.variadic = Some(option);
        self
    }

    const fn repeatable(mut self, option: &'static str) -> Self {
        self.repeatable = Some(option);
        self
    }

    fn parse<'a>(&self, args: &[&'a str]) -> Result<Option<Args<'a>>> {
        let mut parsed = Args::default();
        let mut args = args.iter().copied().peekable();
        let mut positional = false;
        while let Some(arg) = args.next() {
            if !positional && arg == "--" {
                positional = true;
                continue;
            }
            if !positional && matches!(arg, "--help" | "-h") {
                return Ok(None);
            }
            if !positional && arg.starts_with('-') && arg != "-" {
                let (key, inline) = arg.split_once('=').map_or((arg, None), |(k, v)| (k, Some(v)));
                if self.variadic == Some(key) {
                    let values = if let Some(value) = inline {
                        vec![value]
                    } else {
                        let mut values = Vec::new();
                        while let Some(value) = args.next_if(|value| !value.starts_with('-') || *value == "-") {
                            values.push(value);
                        }
                        values
                    };
                    anyhow::ensure!(!values.is_empty(), "{key} requires one or more values");
                    parsed.multi = values;
                } else if self.values.contains(&key) || self.repeatable == Some(key) {
                    let value = inline
                        .or_else(|| args.next().filter(|value| !value.starts_with('-') || *value == "-" || value.parse::<i64>().is_ok()))
                        .with_context(|| format!("{key} requires a value"))?;
                    if self.repeatable == Some(key) {
                        parsed.multi.push(value);
                    } else {
                        parsed.values.insert(key, value);
                    }
                } else if inline.is_none() && self.flags.contains(&key) {
                    parsed.flags.insert(key);
                } else {
                    bail!("unknown option {arg}");
                }
            } else {
                parsed.pos.push(arg);
            }
        }
        if !(self.min..=self.max).contains(&parsed.pos.len()) {
            bail!("wrong number of positional arguments");
        }
        if let Some(required) = self.required {
            if !parsed.values.contains_key(required) {
                bail!("{required} is required");
            }
        }
        Ok(Some(parsed))
    }
}

#[derive(Default)]
struct Args<'a> {
    pos: Vec<&'a str>,
    values: BTreeMap<&'a str, &'a str>,
    multi: Vec<&'a str>,
    flags: HashSet<&'a str>,
}

impl<'a> Args<'a> {
    fn get(&self, option: &str) -> Option<&'a str> {
        self.values.get(option).copied()
    }
}

fn read(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn create(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    File::create_new(path)
        .and_then(|mut file| file.write_all(contents.as_ref()))
        .with_context(|| format!("create {}", path.display()))
}

/// Resolve existing components, preserving the path of a destination that has
/// not been created yet.
fn resolve(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut result = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => { result.pop(); }
            Component::CurDir => {}
            part => {
                result.push(part);
                match result.canonicalize() {
                    Ok(path) => result = path,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error).with_context(|| format!("resolve {}", result.display())),
                }
            }
        }
    }
    // Keep native paths usable on Windows while avoiding the extended prefix
    // in displayed paths when the standard library accepts a normal path.
    #[cfg(windows)]
    if let Some(path) = result.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        if let Some(share) = path.strip_prefix(r"UNC\") {
            return Ok(PathBuf::from(format!(r"\\{share}")));
        }
        return Ok(PathBuf::from(path));
    }
    Ok(result)
}

fn display_path(path: &Path) -> String {
    let path: PathBuf = path.components().collect();
    if path.as_os_str().is_empty() { ".".into() } else { path.display().to_string() }
}

fn portable_path(path: &Path) -> String {
    let path = display_path(path);
    if cfg!(windows) { path.replace('\\', "/") } else { path }
}

fn normalize_space(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}

/// Walk the ordered dependency edges, returning targets when first seen.
fn reachable<'a>(
    seeds: impl IntoIterator<Item = &'a str>,
    mut neighbors: impl FnMut(&str) -> Vec<&'a str>,
    include_seeds: bool,
) -> Vec<&'a str> {
    let mut todo: Vec<_> = seeds.into_iter().collect();
    let mut reached = if include_seeds { todo.clone() } else { Vec::new() };
    let mut seen: HashSet<_> = reached.iter().copied().collect();
    while let Some(node) = todo.pop() {
        for target in neighbors(node) {
            if seen.insert(target) {
                reached.push(target);
                todo.push(target);
            }
        }
    }
    reached
}

fn files(root: &Path, pattern: &str) -> Result<Vec<PathBuf>> {
    let root = glob::Pattern::escape(root.to_str().context("harness path must be UTF-8")?);
    let mut paths = glob::glob(&format!("{root}/{pattern}"))?
        .filter_map(Result::ok)
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}
