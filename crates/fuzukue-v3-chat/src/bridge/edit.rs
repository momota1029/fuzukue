//! Validate changes against one immutable read. Only the server handles
//! publication, after the desktop has displayed the replacement pairs.
use super::Project;
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{stamp, ProjectEdit};

impl Project {
    pub fn prepare_edit(&self, edit: &ProjectEdit) -> Result<(String, Vec<usize>)> {
        let ext = edit
            .path
            .rsplit_once('.')
            .context("Missing extension")?
            .1
            .to_ascii_lowercase();
        ensure!(
            matches!(
                ext.as_str(),
                "yu" | "tex" | "md" | "markdown" | "bib" | "bibtex" | "lean"
            ),
            "This project file is read-only"
        );
        ensure!(
            (1..=64).contains(&edit.replacements.len())
                && serde_json::to_vec(edit)?.len() <= 512 * 1024,
            "Invalid replacement count or size"
        );
        let text = String::from_utf8(self.read_bytes(&edit.path, false)?)?;
        ensure!(
            !text.contains('\0') && stamp(&text) == edit.revision,
            "ファイルが更新されました。読み直してください"
        );
        let crlf = text.contains("\r\n") && !text.replace("\r\n", "").contains('\n');
        let normalize = |s: &str| {
            if crlf {
                s.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                s.to_owned()
            }
        };
        let mut ranges = vec![];
        let mut lines = vec![];
        for change in &edit.replacements {
            let before = normalize(&change.before);
            let after = normalize(&change.after);
            ensure!(
                !before.is_empty()
                    && before != after
                    && !before.contains('\u{feff}')
                    && !after.contains(['\u{feff}', '\0']),
                "Invalid or empty change"
            );
            let start = text.find(&before).context("Excerpt not found")?;
            ensure!(
                text.rfind(&before) == Some(start),
                "Ambiguous excerpt. Include more context"
            );
            lines.push(text[..start].bytes().filter(|b| *b == b'\n').count() + 1);
            ranges.push((start, start + before.len(), after));
        }
        ranges.sort_unstable_by_key(|r| r.0);
        let mut result = String::new();
        let mut pos = 0;
        for (start, end, insert) in ranges {
            result.push_str(text.get(pos..start).context("Overlapping changes")?);
            result.push_str(&insert);
            pos = end;
        }
        result.push_str(&text[pos..]);
        let limit = if ext == "yu" {
            1024 * 1024
        } else {
            4 * 1024 * 1024
        };
        ensure!(
            result.len() <= limit
                && !result.trim_start_matches('\u{feff}').trim().is_empty()
                && result != text,
            "Invalid resulting file"
        );
        Ok((result, lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_v3::Replacement;
    #[test]
    fn preserves_bom_crlf_and_rejects_ambiguous_excerpts() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "test".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let source = "\u{feff}A\r\nA\r\nB\r\n";
        std::fs::write(project.root.join("paper.yu"), source)?;
        let mut edit = ProjectEdit {
            path: "paper.yu".into(),
            revision: stamp(source),
            replacements: vec![Replacement {
                before: "A".into(),
                after: "新\n版".into(),
            }],
        };
        assert!(project.prepare_edit(&edit).is_err());
        edit.replacements[0].before = "A\nB".into();
        assert_eq!(
            project.prepare_edit(&edit)?,
            ("\u{feff}A\r\n新\r\n版\r\n".into(), vec![2])
        );
        assert_eq!(
            std::fs::read_to_string(project.root.join("paper.yu"))?,
            source
        );
        Ok(())
    }
}
