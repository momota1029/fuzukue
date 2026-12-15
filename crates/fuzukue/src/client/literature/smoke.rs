//! Opt-in parser reopening check. Reads only an explicit manifest and derived generation files.
use super::*;
use std::{fs::File, io::Read, path::{Component, Path}};
use rustix::fs::{open, openat, Mode, OFlags};

fn read_local(path: &Path, limit: usize) -> Result<String> {
    ensure!(path.is_absolute(), "invalid_path");
    let mut directory = open("/", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?;
    let mut parts = path.components().filter(|part| !matches!(part, Component::RootDir)).peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else { anyhow::bail!("invalid_path") };
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        if parts.peek().is_some() {
            directory = openat(&directory, name, flags | OFlags::DIRECTORY, Mode::empty())?;
        } else {
            let mut file: File = openat(&directory, name, flags | OFlags::NONBLOCK, Mode::empty())?.into();
            ensure!(file.metadata()?.is_file(), "invalid_file");
            let mut bytes = Vec::new();
            file.by_ref().take(limit as u64 + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= limit, "size_limit");
            return Ok(String::from_utf8(bytes)?);
        }
    }
    anyhow::bail!("invalid_path")
}

fn check(path: &Path) -> Result<[usize; 5]> {
    let name = path.file_name().and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(SUFFIX)).filter(|name| relative(name))
        .ok_or_else(|| anyhow::anyhow!("invalid_manifest_name"))?;
    let manifest = Manifest::parse(&read_local(path, MAX_DOCUMENT_VIEW_BYTES)?)?;
    let location = Location::new(&DocumentLocator {
        toryo_id: "smoke".into(), root_id: "smoke".into(),
        relative_path: path.file_name().unwrap().to_string_lossy().into_owned(),
    })?;
    let generation_dir = path.with_file_name(format!("{name}.literature-{}", manifest.generation));
    let mut reading = 0;
    for (ordinal, entry) in manifest.entries.iter().enumerate() {
        let detail_path = generation_dir.join(ordinal.div_euclid(BUCKET).to_string())
            .join(format!("{ordinal}.json"));
        let detail = Detail::parse(&read_local(&detail_path, DETAIL_LIMIT)?, &entry.id, entry.kind)?;
        let excerpt = reading::excerpt(fuzukue_i18n::Locale::JAPANESE, &location, entry, detail, None);
        ensure!(excerpt.len() <= MAX_DOCUMENT_VIEW_BYTES, "reading_limit");
        reading += excerpt.len();
    }
    for (ordinal, descriptor) in manifest.maps.iter().enumerate() {
        let text = read_local(&generation_dir.join(format!("maps-{ordinal}.json")), DETAIL_LIMIT)?;
        let _: navigation::Map = navigation::Sidecar::parse(&text, &descriptor.id, &manifest.generation)?;
    }
    for (ordinal, descriptor) in manifest.routes.iter().enumerate() {
        let text = read_local(&generation_dir.join(format!("routes-{ordinal}.json")), DETAIL_LIMIT)?;
        let route: navigation::Route = navigation::Sidecar::parse(&text, &descriptor.id, &manifest.generation)?;
        let selected = (0..route.sections.len()).collect();
        let _ = route.ordered_sections(&selected);
    }
    for (ordinal, node) in manifest.evidence.iter().enumerate() {
        let text = read_local(&generation_dir.join(format!("evidence-{ordinal}.json")), DETAIL_LIMIT)?;
        let _: evidence::Links = navigation::Sidecar::parse(&text, &node.id, &manifest.generation)?;
    }
    Ok([manifest.entries.len(), manifest.maps.len(), manifest.routes.len(), manifest.evidence.len(), reading])
}

#[test]
fn literature_reopen_explicit_local_manifest() {
    let Some(path) = std::env::var_os("FUZUKUE_LITERATURE_SMOKE_MANIFEST") else { return };
    match check(Path::new(&path)) {
        Ok([details, maps, routes, evidence, reading_bytes]) => {
            println!("reopened details={details} maps={maps} routes={routes} evidence={evidence} reading_bytes={reading_bytes}");
        }
        Err(error) => {
            let category = if error.to_string().contains("size") { "size" }
                else if error.downcast_ref::<std::io::Error>().is_some() { "io" }
                else { "validation" };
            panic!("literature reopen failed: {category}");
        }
    }
}
