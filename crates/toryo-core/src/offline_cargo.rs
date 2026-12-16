use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use toml::{Table, Value};

mod manifest;

/// Use an operator-prepared Cargo vendor directory for this exact lockfile.
/// Only the generated config goes in the test home. Seatbelt keeps the
/// management cache outside the test's writable roots.
pub(crate) fn configure(
    cache: &Path,
    work: &Path,
    scratch: &Path,
    argv: &[String],
) -> io::Result<Option<PathBuf>> {
    let lock_path = manifest::lock_path(work, argv)?;
    let seeds = cache.join("offline-cargo");
    if !real_directory(&seeds)? {
        return Ok(None);
    }
    let Some(mut lock) = crate::git::open_regular(work, &lock_path)
        .map_err(io::Error::other)?
    else {
        return Ok(None);
    };
    let (_, digest) = crate::git::hash_file(&mut lock)?;
    let digest = sha2::digest::Output::<sha2::Sha256>::from(digest);
    let bundle = seeds.join(format!("{digest:x}"));
    let vendor = bundle.join("vendor");
    if !real_directory(&bundle)? || !real_directory(&vendor)? {
        return Ok(None);
    }

    lock.rewind()?;
    let config = source_config(lock, &vendor)?;
    let home = scratch.join(".cargo");
    fs::create_dir(&home)?;
    fs::write(home.join("config.toml"), config)?;
    Ok(Some(home))
}

fn real_directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && path.canonicalize()? == path => Ok(true),
        Ok(_) => Err(invalid("offline Cargo cache must use real directories")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn source_config(mut lock: File, vendor: &Path) -> io::Result<String> {
    #[derive(serde::Deserialize)]
    struct Lockfile {
        package: Vec<Package>,
    }
    #[derive(serde::Deserialize)]
    struct Package {
        source: Option<String>,
    }

    let mut content = String::new();
    lock.read_to_string(&mut content)?;
    let lock: Lockfile = toml::from_str(&content).map_err(|_| invalid("invalid Cargo.lock"))?;
    let vendor = vendor
        .to_str()
        .ok_or_else(|| invalid("offline Cargo vendor path must be UTF-8"))?;
    let mut sources = Table::new();
    sources.insert(
        "vendored-sources".into(),
        Value::Table(Table::from_iter([("directory".into(), Value::String(vendor.into()))])),
    );
    for source in lock.package.into_iter().filter_map(|package| package.source) {
        let mut replacement = Table::from_iter([(
            "replace-with".into(),
            Value::String("vendored-sources".into()),
        )]);
        let name = if source == "registry+https://github.com/rust-lang/crates.io-index" {
            "crates-io"
        } else if let Some(reference) = source.strip_prefix("git+") {
            let (name, _) = source
                .rsplit_once('#')
                .ok_or_else(|| invalid("Cargo.lock git source has no locked revision"))?;
            let mut url = url::Url::parse(reference)
                .map_err(|_| invalid("invalid Cargo.lock git source"))?;
            if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
                return Err(invalid("offline Cargo vendoring requires HTTPS git sources without credentials"));
            }
            if let Some((key, value)) = url.query_pairs().next() {
                if !matches!(key.as_ref(), "rev" | "tag" | "branch") || url.query_pairs().count() != 1 {
                    return Err(invalid("invalid Cargo.lock git source reference"));
                }
                replacement.insert(key.into_owned(), Value::String(value.into_owned()));
            }
            url.set_query(None);
            url.set_fragment(None);
            replacement.insert("git".into(), Value::String(url.into()));
            name
        } else {
            return Err(invalid("unsupported Cargo.lock source for offline vendoring"));
        };
        sources.entry(name).or_insert(Value::Table(replacement));
    }
    toml::to_string(&Table::from_iter([("source".into(), Value::Table(sources))]))
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests;
