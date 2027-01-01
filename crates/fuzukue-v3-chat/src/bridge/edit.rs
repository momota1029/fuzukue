//! Validate changes against one immutable read. Only the server handles
//! publication, after the desktop has displayed the replacement pairs.
use super::Project;
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{stamp, ProjectEdit};

pub(super) const MAX_REPLACEMENTS: usize = 64;

// Validate before forwarding to the desktop (which hides path errors), and
// again at the file boundary for requests from other clients.
pub(super) fn check_size(edit: &ProjectEdit) -> Result<()> {
    ensure!(
        (1..=MAX_REPLACEMENTS).contains(&edit.replacements.len()),
        "project_edit needs 1 to {MAX_REPLACEMENTS} replacements. Split changes and use the latest revision after each save."
    );
    ensure!(
        serde_json::to_vec(edit)?.len() <= 512 * 1024,
        "project_edit exceeds 512 KiB of UTF-8 JSON. Split changes and use the latest revision after each save."
    );
    Ok(())
}

pub(super) fn normalize_lines(original: &str, s: &str) -> String {
    if original.contains("\r\n") && !original.replace("\r\n", "").contains('\n') {
        s.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        s.to_owned()
    }
}

impl Project {
    pub fn prepare_edit(&self, edit: &ProjectEdit) -> Result<(String, Vec<usize>)> {
        let (checked, text, lines) = self.review_edit(edit)?;
        ensure!(
            &checked == edit,
            "カードの変更案を作り直してください。検証状態や参照先が変わりました"
        );
        Ok((text, lines))
    }

    /// Only the complete, displayed set of replacements is eligible for
    /// publication. Surface an automatic status reset in the review itself.
    pub(super) fn review_edit(
        &self,
        edit: &ProjectEdit,
    ) -> Result<(ProjectEdit, String, Vec<usize>)> {
        let (original, draft, lines) = self.patch(edit)?;
        let Some(deck) = self.card_deck(&edit.path)? else {
            ensure!(edit.card.is_none(), "カードの構成が変わりました");
            return Ok((edit.clone(), draft, lines));
        };
        let (card, text) = self.review_card(deck, &edit.path, &original, &draft)?;
        let mut checked = edit.clone();
        checked.card = Some(card);
        if draft == text {
            return Ok((checked, text, lines));
        }
        // Add the status line as a separate hunk if possible. An excerpt
        // spanning the header must be shown as one combined replacement.
        if checked.replacements.len() < MAX_REPLACEMENTS {
            checked
                .replacements
                .push(super::cards::excerpt(&draft, &text)?);
            if let Ok((_, updated, lines)) = self.patch(&checked) {
                if updated == text {
                    return Ok((checked, text, lines));
                }
            }
        }
        checked.replacements = vec![super::cards::excerpt(&original, &text)?];
        let (_, updated, lines) = self.patch(&checked)?;
        ensure!(updated == text, "変更内容を検証できません");
        Ok((checked, text, lines))
    }

    fn patch(&self, edit: &ProjectEdit) -> Result<(String, String, Vec<usize>)> {
        let ext = edit
            .path
            .rsplit_once('.')
            .context("Missing extension")?
            .1
            .to_ascii_lowercase();
        ensure!(
            matches!(
                ext.as_str(),
                "yu" | "tex"
                    | "sty"
                    | "cls"
                    | "inc"
                    | "def"
                    | "md"
                    | "markdown"
                    | "bib"
                    | "bibtex"
                    | "lean"
            ),
            "This project file is read-only"
        );
        check_size(edit)?;
        let text = String::from_utf8(self.read_bytes(&edit.path, false)?)?;
        ensure!(
            !text.contains('\0') && stamp(&text) == edit.revision,
            "ファイルが更新されました。読み直してください"
        );
        let normalize = |s: &str| normalize_lines(&text, s);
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
            fuzukue_v3::MANUSCRIPT_BYTES
        } else {
            4 * 1024 * 1024
        };
        ensure!(
            result.len() <= limit
                && !result.trim_start_matches('\u{feff}').trim().is_empty()
                && result != text,
            "Invalid resulting file"
        );
        Ok((text, result, lines))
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
            card: None,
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
