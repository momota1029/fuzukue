//! Drafts preserve the source revision of a whole document or a selected section.
//! The project host reads one file. The converter sees relative names, not filesystem handles.
use super::{collation, project_component, Project};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{layout::Host, stamp};
use serde_json::{json, Value};

impl Project {
    fn tex(&self, path: &str) -> Result<String> {
        ensure!(
            path.to_ascii_lowercase().ends_with(".tex"),
            "Select a TeX source"
        );
        let text = String::from_utf8(self.read_bytes(path, false)?)?;
        ensure!(!text.contains('\0'), "Not a text file");
        Ok(text)
    }

    /// Listing only visits the same directories as the project browser.
    /// The converter receives a single selected file, never the project tree.
    pub fn migration_files(&self) -> Result<Vec<String>> {
        let mut pending = vec![String::new()];
        let mut paths = Vec::new();
        while let Some(dir) = pending.pop() {
            for (path, folder) in self.entries(&dir, false)? {
                if folder {
                    pending.push(path);
                } else if path.to_ascii_lowercase().ends_with(".tex") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        Ok(paths)
    }

    pub fn document_draft(&self, path: &str) -> Result<(String, String, Value)> {
        let text = self.tex(path)?;
        // Avoid collisions between nested main.tex files and between case variants.
        let leaf = fuzukue_v3::leaf(path);
        let stem: String = leaf[..leaf.len() - 4]
            .chars()
            .take(40)
            .map(|c| {
                if c.is_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let folder = format!("yumark-{stem}-{}", &stamp(path)[..12]);
        ensure!(
            !self.resolve("")?.join(&folder).try_exists()?,
            "{folder} は既に存在します"
        );
        let mut response = self.draft(&text, path, None, &folder)?;
        let map = response["map"].take();
        let source = response["source"].as_str().context("Empty draft")?;
        ensure!(
            source.len() <= 1024 * 1024
                && serde_json::to_vec_pretty(&map)?.len() <= 4 * 1024 * 1024,
            "下書きまたは対応表のサイズが範囲外です"
        );
        Ok((folder, source.to_owned(), map))
    }

    pub(super) fn tex_sections(&self, path: &str) -> Result<Value> {
        let text = self.tex(path)?;
        let mut page = convert(&text, path, None, None)?;
        ensure!(page["sections"].is_array(), "Missing section index");
        page["path"] = json!(path);
        page["revision"] = json!(stamp(&text));
        Ok(page)
    }

    pub(super) fn tex_draft(
        &self,
        path: &str,
        revision: &str,
        section: usize,
        folder: &str,
    ) -> Result<Value> {
        ensure!(
            project_component(folder)
                && !folder.eq_ignore_ascii_case("reference")
                && !self.resolve("")?.join(folder).try_exists()?,
            "Choose a new folder name"
        );
        let text = self.tex(path)?;
        ensure!(stamp(&text) == revision, "TeX changed, list sections again");
        self.draft(&text, path, Some(section), folder)
    }

    fn draft(&self, text: &str, path: &str, section: Option<usize>, folder: &str) -> Result<Value> {
        let mut reply = convert(text, path, section, Some(format!("{folder}/main.yu")))?;
        let draft = reply["source"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .context("Empty draft")?;
        let map = &reply["map"];
        ensure!(
            map["origin"]["revision"] == stamp(text)
                && map["origin"]["path"] == path
                && section.is_none_or(|start| map["origin"]["section_start"] == start),
            "Source revision mismatch"
        );
        check_draft(folder, draft, map)?;
        collation::link(&self.root, path, text, &mut reply["map"])?;
        Ok(reply)
    }

    /// The proposal is a snapshot. Editing either side invalidates its
    /// offsets. Never replace the reviewed bytes with a fresh conversion.
    pub fn verify_migration(&self, folder: &str, source: &str, map: &Value) -> Result<()> {
        let path = map["origin"]["path"]
            .as_str()
            .context("Missing source path")?;
        let tex = self.tex(path)?;
        ensure!(
            map["origin"]["revision"] == stamp(&tex),
            "TeX が更新されました。下書きを作り直してください"
        );
        check_draft(folder, source, map)?;
        let mut host = Host::launch("FUZUKUE_YUMARK_CANVAS", &["--check-map"])?;
        let verified = host.request(json!({"tex":tex, "yu":source, "map":map}))?;
        ensure!(
            verified["review"] == "pending"
                && verified["items"] == map["items"].as_array().context("Missing items")?.len(),
            "対応表の照合に失敗しました。下書きを作り直してください"
        );
        Ok(())
    }
}

fn check_draft(folder: &str, source: &str, map: &Value) -> Result<()> {
    ensure!(
        map["format"] == "yumark-tex-map"
            && map["version"] == 1
            && map["hash"] == "sha256"
            && map["offsets"] == "utf8-bytes"
            && map["draft"]["path"] == format!("{folder}/main.yu")
            && map["draft"]["revision"] == stamp(source)
            && map["draft"]["source"] == source
            && map["draft"]["review"] == "pending"
            && map["items"].as_array().is_some_and(|v| !v.is_empty()),
        "下書きと対応表の版が一致しません"
    );
    Ok(())
}

fn convert(
    text: &str,
    path: &str,
    section: Option<usize>,
    draft_path: Option<String>,
) -> Result<Value> {
    let mode = if section.is_none() && draft_path.is_some() {
        "--tex-document"
    } else {
        "--tex-draft"
    };
    let mut host = Host::launch("FUZUKUE_YUMARK_CANVAS", &[mode])?;
    let response =
        host.request(json!({"source":text,"section":section,"path":path,"draft_path":draft_path}))?;
    if let Some(message) = response["error"].as_str() {
        anyhow::bail!("Cannot import TeX: {message}");
    }
    Ok(response)
}
