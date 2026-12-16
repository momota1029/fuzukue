//! Read existing Method evidence. A recorded command is data, never an invocation.
use super::*;
use std::fmt::Write;

pub(super) fn run(workspace: &Path, root: &Path, id: &str, cards: &Cards) -> Result<String> {
    ensure!(
        Regex::new("^[a-z][a-z0-9-]*$")?.is_match(id),
        "invalid Method run id"
    );
    let path = workspace_paths::resolve(workspace, root, Path::new(&format!("runs/{id}.json")))?;
    ensure!(path.is_file(), "missing Method run record {id}");
    let record: Value = serde_json::from_slice(&fs::read(path)?)?;
    let meta = &cards[id].1;
    // Keep the exact form stored by Method, including argument boundaries.
    let command = serde_json::to_value(&meta["command"])?;
    ensure!(
        match &command {
            Value::String(s) => !s.trim().is_empty(),
            Value::Array(args) => {
                args.first()
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
                    && args.iter().all(Value::is_string)
            }
            _ => false,
        },
        "missing or invalid Method command"
    );
    ensure!(
        record["exit"] == 0
            && record["command"] == command
            && record["cwd"] == meta["cwd"].as_str().unwrap_or("."),
        "failed or stale Method run {id}"
    );
    let stdout = record["stdout_fp"]
        .as_str()
        .context("missing run output fingerprint")?;
    ensure!(
        Regex::new("^[0-9a-f]{8}$")?.is_match(stdout),
        "invalid run output fingerprint"
    );
    let files = record["files"].as_object().context("missing run files")?;
    let declared = if meta["files"].is_null() {
        &[][..]
    } else {
        meta["files"]
            .as_sequence()
            .context("invalid run files")?
            .as_slice()
    };
    ensure!(
        files.len() == declared.len()
            && files
                .keys()
                .all(|f| declared.iter().any(|s| s.as_str() == Some(f))),
        "stale Method run file list"
    );
    if !files.is_empty() {
        let src = meta["src"]
            .as_str()
            .and_then(|name| cards.get(name))
            .context("missing run source")?;
        let code_root = src.1["code_root"].as_str().context("missing code root")?;
        let base = workspace_paths::resolve(workspace, root, Path::new(code_root))?;
        for (file, hash) in files {
            let p = workspace_paths::resolve(workspace, &base, Path::new(file))?;
            ensure!(p.is_file(), "missing Method run file {file}");
            let text = fs::read_to_string(p)?
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            let actual = format!("{:x}", Sha256::digest(text));
            ensure!(
                hash.as_str() == Some(&actual[..8]),
                "stale Method run file {file}"
            );
        }
    }
    Ok(tokens(&json!([0, stdout, files, "ok"]), true))
}

pub(super) fn basis(
    workspace: &Path,
    root: &Path,
    basis: &Yaml,
    books: &mut BTreeMap<PathBuf, book::Book>,
) -> Result<String> {
    let path = workspace_paths::resolve(workspace, root, Path::new("harness.toml"))?;
    let cfg: toml::Table = toml::from_str(&fs::read_to_string(path)?)?;
    let (alias, id) = basis["ref"]
        .as_str()
        .and_then(|s| s.split_once(':'))
        .context("missing Method book_basis ref")?;
    let spec = cfg
        .get("book_harnesses")
        .and_then(|t| t.get(alias))
        .context("unknown Method book_harnesses alias")?;
    let route = spec
        .get("route")
        .and_then(toml::Value::as_str)
        .context("missing Book route")?;
    let path = spec
        .get("root")
        .and_then(toml::Value::as_str)
        .context("missing Book root")?;
    let location = workspace_paths::resolve(workspace, workspace, Path::new(path))?;
    ensure!(
        location.starts_with(workspace.join("local")),
        "Method Book root must be in workspace/local"
    );
    let version = book::version(workspace, &location, route, id, books)?;
    ensure!(
        basis["version"].as_str() == Some(&version),
        "stale Method book_basis {alias}:{id}"
    );
    Ok(tokens(&serde_json::to_value(basis)?, false))
}

// The historical extra fingerprint uses json.dumps(sort_keys=True) with spaces.
// Run records use ASCII escapes, while Book bases retain their Unicode strings.
pub(super) fn tokens(value: &Value, ascii: bool) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(|v| tokens(v, ascii))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(items) => {
            let sorted = items.iter().collect::<BTreeMap<_, _>>();
            format!(
                "{{{}}}",
                sorted
                    .into_iter()
                    .map(|(k, v)| format!("{}: {}", tokens(&json!(k), ascii), tokens(v, ascii)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        Value::String(_) if ascii => {
            let mut out = String::new();
            for unit in value.to_string().encode_utf16() {
                if unit < 127 {
                    out.push(unit as u8 as char);
                } else {
                    write!(out, "\\u{unit:04x}").unwrap();
                }
            }
            out
        }
        _ => value.to_string(),
    }
}
