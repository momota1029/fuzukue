//! PDF の位置から、そこを書いているカードを逆引きする。
//!
//! 1. `pdfinfo` でページの寸法（pt）を得て、正規化座標を pt に直す。
//! 2. `synctex edit -o page:x:y:pdf` で tex のファイルと行を得る。
//! 3. ハーネスのソースマップ、フォルダの `card.md`、または `% card <id>` の目印からカードを得る。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
pub(crate) use toryo_core::synctex::{card_marker, field, reverse_hit};

use crate::build::harness::{map_path, SourceMap};

pub struct Located {
    pub file: String,
    pub line: u64,
    pub card: Option<String>,
}

/// `page` は 0 始まり（クライアントの表示と同じ）。`nx` / `ny` はページ左上を原点とする 0〜1。
pub async fn locate(project: &Path, pdf_rel: &str, page: usize, nx: f32, ny: f32) -> Result<Located> {
    let pdf = project.join(pdf_rel).canonicalize()?;
    let (file, line) = toryo_core::synctex::reverse(project, &pdf, page, nx, ny).await?;
    resolve_source(project, &pdf, &file, line).await
}

/// Map a workspace TeX line to a PDF page and its vertical position.
pub(crate) async fn forward(project: &Path, pdf_rel: &str, source: &str, line: usize) -> Result<(usize, Option<f32>)> {
    use anyhow::ensure;

    ensure!(line > 0, "Expected a positive TeX line number");
    let project = project.canonicalize()?;
    let pdf = crate::safe_join(&project, pdf_rel)?.canonicalize()?;
    let source = crate::safe_join(&project, source)?.canonicalize()?;
    for path in [&pdf, &source] {
        let relative = path.strip_prefix(&project)?;
        ensure!(path.is_file() && !crate::workspace_layout::private_records(relative), "Expected a workspace file");
    }
    ensure!(pdf.extension().is_some_and(|ext| ext == "pdf")
        && crate::tex_editor::is_source(&source), "Expected a PDF and TeX source");
    toryo_core::synctex::forward(&project, &pdf, &source, line).await
}

pub(crate) async fn resolve_source(project: &Path, pdf: &Path, file: &str, line: u64) -> Result<Located> {
    let root = project.canonicalize()?;
    let build = pdf.parent().context("PDF の親ディレクトリがない")?;
    let input = Path::new(file);
    // TeX の作業ディレクトリを基準にした相対パスも SyncTeX に記録される。
    let full = manuscript_directory(&root, pdf).map(|dir| dir.join(input).canonicalize())
        .unwrap_or_else(|| build.join(input).canonicalize())
        .or_else(|_| root.join(input).canonicalize())
        .or_else(|_| build.join("..").join(input).canonicalize())
        .unwrap_or_else(|_| input.to_path_buf());
    let relative = full.strip_prefix(&root).context("SyncTeX source is outside the workspace")?;
    anyhow::ensure!(!crate::workspace_layout::private_records(relative), "SyncTeX source is private");
    if let Ok(input) = full.strip_prefix(build) {
        if let Some(hit) = harness_source(&root, pdf, input, line).await? {
            return Ok(hit);
        }
    }
    // フォルダのカードの .tex なら、その card.md の id。
    let card = if let Some(id) = folder_card(&root, &pdf, &full) {
        Some(id)
    } else {
        tokio::fs::read_to_string(&full)
            .await
            .unwrap_or_default()
            .lines()
            .take(line as usize)
            .fold(None, |card, line| match line.trim() {
                "% end card" => None,
                line => card_marker(line).or(card),
            })
            .map(String::from)
    };
    let file = full.strip_prefix(&root).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| file.into());
    Ok(Located { file, line, card })
}

fn manuscript_directory(project: &Path, pdf: &Path) -> Option<PathBuf> {
    let deck = if let Some(entries) = pdf.ancestors().find(|path| path.ends_with("build/entries")) {
        entries.parent()?.parent()?
    } else {
        pdf.parent().filter(|dir| dir.ends_with("build"))?.parent()?
    };
    if !deck.starts_with(project) {
        return None;
    }
    let cfg = fuzukue_cards::DeckConfig::read(deck).ok()?;
    let settings = cfg.meta.build.as_ref()?;
    let relative = pdf.strip_prefix(deck).ok()?;
    let root = if let Some(entry) = settings.entry_for_pdf(relative) {
        &entry.tex_root
    } else {
        let root = settings.tex_root.as_ref()?;
        if relative != Path::new("build").join(root.file_name()?).with_extension("pdf") {
            return None;
        }
        root
    };
    let source = deck.join(root).canonicalize().ok()?;
    source.parent().filter(|parent| parent.starts_with(deck)).map(Path::to_path_buf)
}

async fn harness_source(project: &Path, pdf: &Path, input: &Path, line: u64) -> Result<Option<Located>> {
    let bytes = match tokio::fs::read(map_path(pdf)).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let map: SourceMap = serde_json::from_slice(&bytes).context("ハーネスのソースマップを読めない")?;
    let Some(source) = map.get(input) else { return Ok(None) };
    let deck = pdf.parent().and_then(Path::parent).context("デッキのディレクトリがない")?;
    let full = deck.join(&source.path).canonicalize()?;
    let file = full.strip_prefix(project).context("ハーネスカードがプロジェクトの外にある")?;
    // Suppress synthetic input boundaries by using the nearest source line.
    let line = source.lines.get(line.saturating_sub(1) as usize)
        .or_else(|| source.lines.last()).copied().context("ソースマップに行がない")?;
    Ok(Some(Located { file: file.to_string_lossy().replace('\\', "/"), line, card: Some(source.card.clone()) }))
}

pub(crate) fn folder_card(project: &Path, pdf: &Path, source: &Path) -> Option<String> {
    let frontmatter = std::fs::read_to_string(source.parent()?.join("card.md")).ok()?;
    let (yaml, _) = fuzukue_cards::split_frontmatter(&frontmatter)?;
    let value: serde_yaml::Value = serde_yaml::from_str(yaml).ok()?;
    Some(external_id(project, pdf, source, value["id"].as_str()?.to_owned()))
}

/// 外部カードは PDF を組み立てたデッキでの名前空間つき ID に戻す。
fn external_id(project: &Path, pdf: &Path, source: &Path, id: String) -> String {
    let Some(build) = pdf.parent().filter(|p| p.ends_with("build")) else { return id };
    let Some(deck) = build.parent() else { return id };
    let Ok(cfg) = fuzukue_cards::DeckConfig::read(deck) else { return id };
    let external = cfg.external_roots(project, deck).filter_map(|(namespace, path)| {
        let root = path.ok()?.canonicalize().ok()?;
        if root == deck || (source.starts_with(deck) && !root.starts_with(deck)) {
            return None;
        }
        source.starts_with(&root).then_some((root.components().count(), namespace))
    }).max();
    match external {
        Some((_, namespace)) => format!("{namespace}:{id}"),
        None => id,
    }
}

#[cfg(test)]
mod tests {
    use super::card_marker;

    #[test]
    fn markers() {
        assert_eq!(card_marker("% card x-intro"), Some("x-intro"));
        assert_eq!(card_marker("% card pre-def-prokhorov (lean)"), Some("pre-def-prokhorov"));
        assert_eq!(card_marker("% 概要"), None);
        assert_eq!(card_marker("\\begin{theorem}"), None);
    }
}
