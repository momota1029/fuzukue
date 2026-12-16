//! Check only the bundle and the selected installation. Do not scan unrelated
//! skills, run programs, download files or write cache entries during startup.
use super::{worker, ASSETS, FAMILIES};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, ffi::OsString, fs, io::Read, path::Path};

fn compare(root: &Path, expected: &[(&str, &[u8])]) -> Result<()> {
    use crate::confined_fs::{open_beneath, open_root};
    use rustix::fs::OFlags;
    let dir = open_root(root)?;
    let mut directories = BTreeSet::new();
    for &(name, bytes) in expected {
        let fd = open_beneath(
            &dir,
            Path::new(name),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            false,
        )
        .with_context(|| format!("missing or unsafe asset: {name}"))?;
        let file = fs::File::from(fd);
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() == bytes.len() as u64,
            "unexpected asset: {name}"
        );
        let mut actual = Vec::with_capacity(bytes.len());
        file.take(meta.len() + 1).read_to_end(&mut actual)?;
        ensure!(actual == bytes, "asset differs: {name}");
        directories.insert(name.split('/').next().unwrap());
    }
    // Inspect only directories owned by the harness. Unknown files can
    // shadow a guide or leave an old scripts/ entry point active.
    let names = expected
        .iter()
        .map(|(n, _)| Path::new(n))
        .collect::<BTreeSet<_>>();
    let allowed = names
        .iter()
        .flat_map(|n| n.ancestors())
        .collect::<BTreeSet<_>>();
    for family in directories {
        for entry in walkdir::WalkDir::new(root.join(family))
            .follow_root_links(false)
            .follow_links(false)
        {
            let entry = entry?;
            let rel = entry.path().strip_prefix(root)?;
            ensure!(
                allowed.contains(rel)
                    && !entry.file_type().is_symlink()
                    && entry.file_type().is_file() == names.contains(rel),
                "unexpected entry in {family}"
            );
        }
    }
    Ok(())
}

pub(super) fn check(args: &[OsString]) -> Result<()> {
    let mut assets = None;
    let mut workers = None;
    let mut launcher = None;
    for pair in args.chunks(2) {
        let [flag, dir] = pair else {
            anyhow::bail!("missing audit directory")
        };
        let slot = match flag.to_str() {
            Some("--assets") => &mut assets,
            Some("--workers") => &mut workers,
            Some("--launcher") => &mut launcher,
            _ => anyhow::bail!("unknown audit option"),
        };
        ensure!(
            slot.replace(Path::new(dir)).is_none(),
            "duplicate audit option"
        );
    }
    ensure!(
        workers.is_some() || launcher.is_none(),
        "--launcher requires --workers"
    );
    let instructions = worker::instructions(launcher)?;
    let mut digest = Sha256::new();
    let mut unique = BTreeSet::new();
    for &(name, bytes) in ASSETS {
        ensure!(
            !bytes.is_empty()
                && unique.insert(name)
                && !name.contains("/scripts/")
                && matches!(
                    name.rsplit_once('.').map(|(_, s)| s),
                    Some("toml" | "yaml" | "md" | "css" | "html" | "js")
                ),
            "invalid bundled asset: {name}"
        );
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(Sha256::digest(bytes));
    }
    if let Some(dir) = assets {
        let mut full = ASSETS.to_vec();
        let paths = FAMILIES
            .iter()
            .map(|f| format!("{f}-harness/fuzukue-server-path.txt"))
            .collect::<Vec<_>>();
        let exe = std::env::current_exe()?;
        let bytes = exe.to_str().context("non-UTF8 binary path")?.as_bytes();
        full.extend(paths.iter().map(|s| (s.as_str(), bytes)));
        compare(dir, &full)?;
    }
    if let Some(dir) = workers {
        let paths = instructions
            .iter()
            .map(|(name, _)| format!("{name}/SKILL.md"))
            .collect::<Vec<_>>();
        let files = paths
            .iter()
            .zip(&instructions)
            .map(|(name, (_, text))| (name.as_str(), text.as_bytes()))
            .collect::<Vec<_>>();
        compare(dir, &files)?;
    }
    println!(
        "{}",
        json!({"families":FAMILIES,"files":ASSETS.len(),"sha256":format!("{:x}",digest.finalize()),
        "worker_bytes":instructions.iter().map(|(_,s)|s.len()).sum::<usize>(),
        "checked_assets":assets.is_some(),"checked_workers":workers.is_some()})
    );
    Ok(())
}
