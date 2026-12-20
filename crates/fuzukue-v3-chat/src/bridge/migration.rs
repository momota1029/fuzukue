//! A TeX draft is tied to a source revision and a section byte offset.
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
        let mut reply = convert(
            &text,
            path,
            Some(section),
            Some(format!("{folder}/main.yu")),
        )?;
        let draft = reply["source"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .context("Empty draft")?;
        let map = &reply["map"];
        ensure!(
            map["origin"]["revision"] == revision
                && map["origin"]["path"] == path
                && map["origin"]["section_start"] == section,
            "Source revision mismatch"
        );
        check_draft(folder, draft, map)?;
        collation::link(&self.root, path, &text, &mut reply["map"])?;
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
            "TeX が更新されました。節を選び直してください"
        );
        check_draft(folder, source, map)?;
        let mut host = Host::launch("FUZUKUE_YUMARK_CANVAS", &["--check-map"])?;
        let verified = host.request(json!({"tex":tex, "yu":source, "map":map}))?;
        ensure!(
            verified["review"] == "pending"
                && verified["items"] == map["items"].as_array().context("Missing items")?.len(),
            "対応表の照合に失敗しました。節を選び直してください"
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
    let mut host = Host::launch("FUZUKUE_YUMARK_CANVAS", &["--tex-draft"])?;
    let response =
        host.request(json!({"source":text,"section":section,"path":path,"draft_path":draft_path}))?;
    if let Some(message) = response["error"].as_str() {
        anyhow::bail!("Cannot import this section: {message}");
    }
    Ok(response)
}
