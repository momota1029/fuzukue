//! Portable TeX source and only the figures in the accepted composition.
//! Keep the original graphicx names. Never follow a path from TeX text,
//! a pasted listing, a source map, or the contents of an uploaded archive.
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{yumark_images::matches_figure, INLINE_FILE_BYTES, TEX_ZIP_BYTES};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read, Write},
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const ENTRY: &str = "main.tex";
const IMAGE_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_IMAGES: usize = 4096;

fn portable(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "NUL" | "CON" | "PRN" | "AUX")
        && !stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

pub(super) fn build(tex: &[u8], images: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    ensure!(
        (1..=INLINE_FILE_BYTES).contains(&tex.len()),
        "TeX のサイズが範囲外です"
    );
    std::str::from_utf8(tex)?;
    ensure!(images.len() <= MAX_IMAGES, "図の数が上限を超えています");
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    // Figures are already compressed. Stored entries also bound validation
    // work when saving a package to a second server.
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    zip.start_file(ENTRY, options)?;
    zip.write_all(tex)?;
    let mut remaining = IMAGE_BYTES;
    let mut names = BTreeSet::new();
    for (name, data) in images {
        ensure!(matches_figure(name, data), "図を読み込めません: {name}");
        ensure!(
            portable(name)
                && !name.eq_ignore_ascii_case("main.pdf")
                && names.insert(name.to_lowercase()),
            "展開先で使えるように図のファイル名を変更してください: {name}"
        );
        remaining = remaining
            .checked_sub(data.len())
            .context("図が合計 32 MiB を超えています")?;
        zip.start_file(name.as_str(), options)?;
        zip.write_all(data)?;
    }
    let bytes = zip.finish()?.into_inner();
    ensure!(bytes.len() <= TEX_ZIP_BYTES, "TeX 一式が大きすぎます");
    Ok(bytes)
}

/// Only the same plain, flat archive that this server can emit is accepted
/// at a remote destination. Read bounded buffers and never extract to disk.
pub(super) fn verify(data: &[u8]) -> Result<()> {
    ensure!(data.len() <= TEX_ZIP_BYTES, "TeX 一式が大きすぎます");
    let mut zip = ZipArchive::new(Cursor::new(data))?;
    ensure!(
        (1..=MAX_IMAGES + 1).contains(&zip.len()),
        "TeX 一式のファイル数が不正です"
    );
    let mut tex = None;
    let mut figures = BTreeMap::new();
    let mut remaining = IMAGE_BYTES;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let path = std::str::from_utf8(entry.name_raw())?.to_owned();
        let limit = if path == ENTRY {
            INLINE_FILE_BYTES
        } else {
            remaining
        };
        ensure!(
            entry.compression() == CompressionMethod::Stored
                && entry.size() == entry.compressed_size()
                && entry.size() <= limit as u64,
            "TeX 一式のファイル形式が不正です"
        );
        let mut bytes = Vec::new();
        entry.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        if path == ENTRY {
            ensure!(tex.replace(bytes).is_none(), "main.tex が重複しています");
        } else {
            remaining = remaining
                .checked_sub(bytes.len())
                .context("図が大きすぎます")?;
            ensure!(
                matches_figure(&path, &bytes) && figures.insert(path, bytes).is_none(),
                "図の名前または形式が不正です"
            );
        }
    }
    // This also rejects hidden entries, symlinks, altered local headers
    // and names that disagree between the two ZIP directories.
    ensure!(
        build(&tex.context("main.tex が見つかりません")?, &figures)? == data,
        "Fuzukue の TeX 一式を指定してください"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_contains_exact_text_and_unique_portable_images() -> Result<()> {
        let tex = "\\includegraphics{図 1_A.png}\n".as_bytes();
        let png = b"\x89PNG\r\n\x1a\n".to_vec();
        let good = BTreeMap::from([("図 1_A.png".into(), png.clone())]);
        let mut bytes = build(tex, &good)?;
        verify(&bytes)?;
        verify(&build(tex, &BTreeMap::new())?)?;
        let mut zip = ZipArchive::new(Cursor::new(&bytes))?;
        assert_eq!(zip.len(), 2);
        let mut doc = Vec::new();
        zip.by_name(ENTRY)?.read_to_end(&mut doc)?;
        assert_eq!(doc, tex);
        assert_eq!(zip.by_name("図 1_A.png")?.size(), png.len() as u64);
        drop(zip);
        bytes.push(0);
        assert!(verify(&bytes).is_err());
        for bad in [
            "../secret.png",
            "NUL.png",
            "out.tex",
            "a/b.png",
            "図 1_a.png",
        ] {
            let mut files = good.clone();
            files.insert(bad.into(), png.clone());
            assert!(build(tex, &files).is_err(), "{bad}");
        }
        assert!(build(
            tex,
            &BTreeMap::from([("main.pdf".into(), b"%PDF-".to_vec())])
        )
        .is_err());
        Ok(())
    }
}
