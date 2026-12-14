//! Low-level SyncTeX lookups shared with the workspace editor.
//! Callers resolve and authorize input paths and validate returned source paths.

use std::path::Path;

use anyhow::{bail, Context, Result};
use fuzukue_server_protocol::SourcePdfLocation;
use tokio::process::Command;

pub(crate) async fn page_size(pdf: &Path, page: usize) -> Result<(f64, f64)> {
    let p = page.to_string();
    let out = Command::new("pdfinfo")
        .args(["-f", &p, "-l", &p])
        .arg(pdf)
        .kill_on_drop(true)
        .output()
        .await
        .context("pdfinfo を起動できない")?;
    let text = String::from_utf8_lossy(&out.stdout);
    // "Page    3 size:  595.28 x 841.89 pts (A4)"
    let line = text
        .lines()
        .find(|l| l.contains("size:"))
        .context("pdfinfo: ページの寸法がない")?;
    let nums: Vec<f64> = line
        .split_once("size:")
        .map(|(_, r)| r)
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|t| t.parse().ok())
        .collect();
    match nums.as_slice() {
        [w, h, ..] if w.is_finite() && h.is_finite() && *w > 0. && *h > 0. => Ok((*w, *h)),
        _ => bail!("pdfinfo の寸法を読めない: {line}"),
    }
}

/// `% card <id>` / `% card <id> (status)` の行から id を取り出す。
pub fn card_marker(line: &str) -> Option<&str> {
    let rest = line
        .trim_start()
        .strip_prefix('%')?
        .trim_start()
        .strip_prefix("card ")?;
    rest.split_whitespace().next()
}

/// Return the raw SyncTeX input path and one-based line for a zero-based
/// page and normalized top-left coordinates. The input path may be external.
pub async fn reverse(
    project: &Path,
    pdf: &Path,
    page: usize,
    nx: f32,
    ny: f32,
) -> Result<(String, u64)> {
    anyhow::ensure!(
        page < i32::MAX as usize && (0.0..=1.0).contains(&nx) && (0.0..=1.0).contains(&ny),
        "Invalid PDF position"
    );
    let (w, h) = page_size(pdf, page + 1).await?;
    let spec = format!(
        "{}:{:.2}:{:.2}:{}",
        page + 1,
        nx as f64 * w,
        ny as f64 * h,
        pdf.display()
    );
    let out = Command::new("synctex")
        .args(["edit", "-o", &spec])
        .current_dir(project)
        .kill_on_drop(true)
        .output()
        .await
        .context("synctex を起動できない")?;
    let text = std::str::from_utf8(&out.stdout)?;
    let (file, line) = reverse_hit(text)?;
    Ok((file.to_owned(), line))
}

/// Locate an authorized source line in a PDF. Returns a zero-based page
/// and, when available, the vertical fraction from the top.
pub async fn forward(
    project: &Path,
    pdf: &Path,
    source: &Path,
    line: usize,
) -> Result<(usize, Option<f32>)> {
    let (page, text) = view(project, pdf, source, line, 1).await?;
    let vertical = field(&text, "y:")
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite());
    let offset = if let Some(vertical) = vertical {
        page_size(pdf, page)
            .await
            .ok()
            .filter(|(_, height)| *height > 0.)
            .map(|(_, height)| (vertical / height).clamp(0., 1.) as f32)
    } else {
        None
    };
    Ok((page - 1, offset))
}

async fn view(
    project: &Path,
    pdf: &Path,
    source: &Path,
    line: usize,
    column: u64,
) -> Result<(usize, String)> {
    anyhow::ensure!(
        (1..=i32::MAX as usize).contains(&line) && (1..=i32::MAX as u64).contains(&column),
        "Invalid source position"
    );
    let spec = format!("{line}:{column}:{}", source.display());
    let output = Command::new("synctex")
        .args(["view", "-i", &spec, "-o"])
        .arg(pdf)
        .current_dir(project)
        .kill_on_drop(true)
        .output()
        .await
        .context("Could not run synctex")?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (_, first) = text.split_once("Page:").context("No SyncTeX result")?;
    let first = first.split("Page:").next().unwrap_or_default();
    let page = first
        .lines()
        .next()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|page| *page > 0)
        .context("Invalid SyncTeX page")?;
    Ok((page, first.to_owned()))
}

/// SyncTeX h,v describe the lower left of the enclosing box in PDF points.
/// With no usable box, expose the actual x,y point instead.
pub(crate) async fn forward_location(
    project: &Path,
    pdf: &Path,
    source: &Path,
    line: usize,
    column: u64,
) -> Result<SourcePdfLocation> {
    let (page, hit) = view(project, pdf, source, line, column).await?;
    let size = page_size(pdf, page).await?;
    location(page, &hit, size)
}

fn location(page: usize, hit: &str, (w, h): (f64, f64)) -> Result<SourcePdfLocation> {
    let number = |key| {
        field(hit, key)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    };
    let fraction = |v: f64| (v as f32).try_into().ok();
    let rect = || {
        let x = number("h:")? / w;
        let width = number("W:")? / w;
        let height = number("H:")? / h;
        let y = number("v:")? / h - height;
        if width <= 0. || height <= 0. || x >= 1. || y >= 1. {
            return None;
        }
        Some((
            fraction(x)?,
            fraction(y)?,
            Some(fraction(width.min(1. - x))?),
            Some(fraction(height.min(1. - y))?),
        ))
    };
    let point = || {
        Some((
            fraction(number("x:")? / w)?,
            fraction(number("y:")? / h)?,
            None,
            None,
        ))
    };
    let (x, y, width, height) = rect().or_else(point).context("Unmapped SyncTeX location")?;
    Ok(SourcePdfLocation {
        page: page - 1,
        x,
        y,
        width,
        height,
        stale: false,
    })
}

pub fn reverse_hit(text: &str) -> Result<(&str, u64)> {
    let file = field(text, "Input:")
        .context("synctex: 対応する tex が見つからない（.synctex.gz があるか確かめて）")?;
    let line = field(text, "Line:")
        .and_then(|l| l.trim().parse().ok())
        .filter(|line| *line > 0)
        .context("synctex: 行がない")?;
    Ok((file, line))
}

pub fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.strip_prefix(key))
}

#[cfg(test)]
mod tests {
    #[test]
    fn writing_synctex_preserves_raw_input_and_first_hit() {
        let text = "Input:./章 1.tex\nLine: 17\nInput:other.tex\nLine:42\n";
        assert_eq!(super::reverse_hit(text).unwrap(), ("./章 1.tex", 17));
        assert!(super::reverse_hit("Input:main.tex\n").is_err());
        assert_eq!(super::card_marker("% card a-proof (lean)"), Some("a-proof"));
    }

    #[test]
    fn normalizes_the_box_or_falls_back_to_the_point() {
        let hit = super::location(2, "h:20\nv:55\nW:40\nH:5", (80., 100.)).unwrap();
        assert_eq!(
            (hit.page, f32::from(hit.x), f32::from(hit.y)),
            (1, 0.25, 0.5)
        );
        assert_eq!(hit.width.map(f32::from), Some(0.5));
        let hit = super::location(1, "x:30\ny:75", (60., 100.)).unwrap();
        assert_eq!(
            (f32::from(hit.x), f32::from(hit.y), hit.width),
            (0.5, 0.75, None)
        );
        assert!(super::location(1, "x:NaN\ny:12", (60., 100.)).is_err());
    }
}
