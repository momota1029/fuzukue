use crate::support;
use anyhow::{ensure, Context, Result};
use fuzukue_reading::study;
use std::io::Write;
use std::{fs, path::Path};

fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub fn build(input: &Path, out: &Path) -> Result<bool> {
    ensure!(
        input.to_string_lossy().ends_with(".study.md")
            && out
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("html")),
        "use INPUT.study.md --out OUTPUT.html"
    );
    if out.try_exists()? {
        ensure!(
            input.canonicalize()? != out.canonicalize()?,
            "study output would overwrite the source"
        );
    }
    let text = fs::read_to_string(input)?;
    let html = study::render(&text)?;
    // A moved HTML cannot resolve siblings relative to the Markdown directory.
    let html =
        if directory(input).canonicalize()? == directory(out).canonicalize().unwrap_or_default() {
            html
        } else {
            html.replacen("data-siblings=\"yes\"", "data-siblings=\"no\"", 1)
        };
    support::write(out, html)?;
    println!("wrote private study reader {}", out.display());
    Ok(true)
}

pub fn print(input: &Path, out: &Path) -> Result<bool> {
    ensure!(
        input.to_string_lossy().ends_with(".study.md")
            && out
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("html")),
        "use INPUT.study.md --out OUTPUT.html"
    );
    let text = fs::read_to_string(input).with_context(|| format!("read {}", input.display()))?;
    let html = study::render_print(&text)?;
    let mut tmp = tempfile::NamedTempFile::new_in(directory(out))
        .with_context(|| format!("open output directory {}", directory(out).display()))?;
    tmp.write_all(html.as_bytes())?;
    tmp.persist_noclobber(out)
        .with_context(|| format!("create new handout {}", out.display()))?;
    println!("wrote private study handout {}", out.display());
    Ok(true)
}
