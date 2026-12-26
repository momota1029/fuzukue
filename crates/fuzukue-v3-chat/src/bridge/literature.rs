//! A direct project query. No model tool, raw selections or source text
//! cross the workspace boundary.
use super::Project;
use anyhow::{ensure, Context, Result};
use fuzukue_cards::literature::{self, Reason, Report};
use std::io::{Cursor, ErrorKind};
use std::path::{Component, Path};

impl Project {
    pub(super) fn literature(&self) -> Result<String> {
        let plan = self.read_bytes("references/selection.toml", false)?;
        let mut budget = 256 * 1024 * 1024usize;
        let report = literature::check_with_reader(std::str::from_utf8(&plan)?, |dir, path| {
            let rel = relative(dir, path)?;
            // Project::read_bytes checks private roots, registered libraries,
            // symlinks and file sizes again on the host, including for PDFs.
            let pdf = rel.to_ascii_lowercase().ends_with(".pdf");
            let bytes = match self.read_bytes(&rel, pdf) {
                Ok(bytes) => bytes,
                Err(err)
                    if err
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
                {
                    return Ok(None)
                }
                Err(err) => return Err(err),
            };
            budget = budget
                .checked_sub(bytes.len())
                .context("literature review too large")?;
            Ok(Some(Box::new(Cursor::new(bytes))))
        })?;
        Ok(summary(report))
    }
}

fn relative(dir: &Path, path: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for part in dir.components().chain(path.components()) {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) => parts.push(name.to_str().context("non-UTF8 path")?),
            _ => anyhow::bail!("invalid library path"),
        }
    }
    ensure!(!parts.is_empty(), "empty library path");
    Ok(parts.join("/"))
}

fn reason(reason: &Reason) -> &'static str {
    match reason {
        Reason::NoDecision => "未判断",
        Reason::MissingBasis => "判断時の記録が不足",
        Reason::EvidenceUnavailable => "資料を確認できない",
        Reason::LedgerMismatch => "資料と台帳が不一致",
        Reason::EvidenceChanged => "資料の版の変更",
        Reason::CriteriaChanged => "選別条件の変更",
        Reason::SourceChanged => "出典の変更",
        Reason::TermsChanged => "利用条件の変更",
    }
}

// Labels enter conversation history. Admit short identifiers and relative
// project labels only, never arbitrary Markdown or absolute file paths.
fn label(text: &str) -> &str {
    if !text.is_empty()
        && text.len() <= 160
        && !text.starts_with('/')
        && !text.contains(":/")
        && !text.split('/').any(|part| part == "..")
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./: ".contains(c))
    {
        text
    } else {
        "（非表示）"
    }
}

fn summary(report: Report) -> String {
    let total = report.items.len();
    let pending: Vec<_> = report
        .items
        .iter()
        .filter(|row| row.decision.is_none())
        .collect();
    let mut reply = format!(
        "**文献の選別**　{total} 件中 {} 件が要確認です。",
        pending.len()
    );
    for (i, row) in pending.iter().enumerate() {
        let reasons = row
            .reasons
            .iter()
            .map(reason)
            .collect::<Vec<_>>()
            .join("、");
        let mut line = format!(
            "\n\n- **{} / {}**　{reasons}",
            label(&row.library),
            label(&row.item)
        );
        if !row.consumers.is_empty() {
            let names = row
                .consumers
                .iter()
                .take(6)
                .map(|s| label(s))
                .collect::<Vec<_>>();
            line.push_str(&format!("\n  - 利用先　{}", names.join("、")));
            if row.consumers.len() > names.len() {
                line.push_str(&format!(" ほか {} 件", row.consumers.len() - names.len()));
            }
        }
        if reply.len() + line.len() > 15000 || i == 40 {
            reply.push_str(&format!(
                "\n\n残り {} 件は CLI の `literature check references/selection.toml --review-only` で確認できます。",
                pending.len() - i
            ));
            break;
        }
        reply.push_str(&line);
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_honours_project_boundaries_and_never_reads_a_registered_library() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let refs = root.join("references");
        std::fs::create_dir(&refs)?;
        let selection = refs.join("selection.toml");
        let mut project = Project {
            root: root.clone(),
            label: "paper".into(),
            private: root.join("state"),
            library: Some(root.join("library")),
        };
        for dir in ["state", "library", ".hidden", "reference", "../outside"] {
            std::fs::write(&selection, format!(
                "schema=1\n[libraries]\nlab='{dir}'\n[[items]]\nlibrary='lab'\nitem='one'\ncriteria='text'\n"
            ))?;
            // Ensure these directories exist so a permissive lookup would
            // return a report for missing evidence instead of an error.
            if !dir.starts_with("..") {
                std::fs::create_dir_all(root.join(dir))?;
            }
            assert!(project.literature().is_err(), "{dir}");
        }
        std::fs::write(
            &selection,
            "schema=1\n[libraries]\nlab='.'\n[[items]]\nlibrary='lab'\nitem='one'\ncriteria='text'\n",
        )?;
        assert!(project.literature()?.contains("資料を確認できない"));
        project.library = Some(refs);
        assert!(project.literature().is_err());
        Ok(())
    }

    #[test]
    fn long_reports_hide_unsafe_labels_and_count_omissions() -> Result<()> {
        let plan = format!("schema=1\n[libraries]\nlab='.'\n{}", (0..44).map(|i|
            format!("[[items]]\nlibrary='lab'\nitem='paper{i}'\ncriteria='secret'\nconsumers=['/private','../private','[link](private)']\n")
        ).collect::<String>());
        let text = summary(literature::check_with_reader(&plan, |_, _| Ok(None))?);
        assert!(text.contains("残り 4 件") && text.len() < 15500);
        assert!(!text.contains("private") && !text.contains("secret"));
        Ok(())
    }
}
