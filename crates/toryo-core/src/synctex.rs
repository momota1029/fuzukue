//! Low-level SyncTeX lookups shared with the workspace editor.
//! Callers resolve and authorize input paths and validate returned source paths.

use std::path::Path;

use anyhow::{bail, Context, Result};
use tokio::process::Command;

pub(crate) async fn page_size(pdf: &Path, page: usize) -> Result<(f64, f64)> {
    let p = page.to_string();
    let out = Command::new("pdfinfo")
        .args(["-f", &p, "-l", &p])
        .arg(pdf)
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
        [w, h, ..] => Ok((*w, *h)),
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
        .output()
        .await
        .context("synctex を起動できない")?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (file, line) = reverse_hit(&text)?;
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
    anyhow::ensure!(line > 0, "Expected a positive TeX line number");
    let spec = format!("{line}:1:{}", source.display());
    let output = Command::new("synctex")
        .args(["view", "-i", &spec, "-o"])
        .arg(pdf)
        .current_dir(project)
        .kill_on_drop(true)
        .output()
        .await
        .context("Could not run synctex")?;
    let text = String::from_utf8_lossy(&output.stdout);
    let page = field(&text, "Page:")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|page| *page > 0)
        .context("No SyncTeX result")?;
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

pub fn reverse_hit(text: &str) -> Result<(&str, u64)> {
    let file = field(text, "Input:")
        .context("synctex: 対応する tex が見つからない（.synctex.gz があるか確かめて）")?;
    let line = field(text, "Line:")
        .and_then(|l| l.trim().parse().ok())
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
}
