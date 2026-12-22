//! Folder copies publish a new directory. For TeX siblings, prepare and
//! verify the entire group before publishing the draft last, without replacement.
use super::*;
use fuzukue_v3::{Upload, UPLOAD_LIMIT};
use std::io::Write;

pub(crate) struct FolderCopy {
    stage: tempfile::TempDir,
    key: String,
    target: PathBuf,
    revision: String,
    remaining: usize,
    budget: usize,
}

impl Folders {
    fn copy_target(&self, key: &str) -> Result<PathBuf> {
        ensure!(
            key.contains('/') && key.len() <= 3800,
            "保存先のフォルダ名を指定してください"
        );
        let target = self.resolve(key, true)?;
        ensure!(
            !target.try_exists()?,
            "同名のファイルかフォルダが既にあります"
        );
        Ok(target)
    }
    /// New whole-document proposals use the TeX directory. A nonempty
    /// folder still denotes an explicit section or an older proposal.
    pub(crate) fn save_migration(
        &self,
        workspace: &str,
        folder: &str,
        source: &str,
        map: &serde_json::Value,
    ) -> Result<Reply> {
        let data = serde_json::to_vec_pretty(map)?;
        ensure!(
            !source.trim().is_empty()
                && source.len() <= fuzukue_v3::MANUSCRIPT_BYTES
                && data.len() <= fuzukue_v3::SOURCE_MAP_BYTES,
            "下書きまたは対応表のサイズが範囲外です"
        );
        if folder.is_empty() {
            return self.save_siblings(workspace, source, map, &data);
        }
        ensure!(
            legal(folder)
                && fuzukue_v3_chat::project_component(folder)
                && !folder.eq_ignore_ascii_case("reference"),
            "移行先のフォルダ名を確認してください"
        );
        let key = format!("{workspace}/{folder}");
        let target = self.copy_target(&key)?;
        let stage = tempfile::Builder::new()
            .prefix(".fuzukue-")
            .tempdir_in(target.parent().context("保存先が不正です")?)?;
        fs::File::create_new(stage.path().join("main.yu"))?.write_all(source.as_bytes())?;
        fs::File::create_new(stage.path().join("main.yu.map.json"))?.write_all(&data)?;
        for (name, data) in self
            .project(workspace)?
            .verify_migration(folder, source, map)?
        {
            fs::File::create_new(stage.path().join(name))?.write_all(data.as_bytes())?;
        }
        ensure!(self.copy_target(&key)? == target, "保存先が変わりました");
        publish(stage.path(), &target)?;
        let _ = stage.keep();
        Ok(Reply::Saved {
            revision: stamp(source),
        })
    }

    fn save_siblings(
        &self,
        workspace: &str,
        source: &str,
        map: &serde_json::Value,
        data: &[u8],
    ) -> Result<Reply> {
        // The verifier derives and checks draft.path from the original .tex
        // entry and re-reads every input before we use any name on disk.
        let project = self.project(workspace)?;
        let images = map["project"]["media_outputs"].is_array();
        let (extra, assets) = project.verify_export("", source, map, images)?;
        let path = map["draft"]["path"]
            .as_str()
            .context("移行先がありません")?;
        let key = format!("{workspace}/{path}");
        let (dir, name) = key.rsplit_once('/').context("移行先が不正です")?;
        let mut outputs = Vec::new();
        let mut prepare = |leaf: &str, bytes: &[u8]| -> Result<()> {
            ensure!(legal(leaf), "移行先のファイル名を確認してください ({leaf})");
            let key = format!("{dir}/{leaf}");
            let target = self
                .copy_target(&key)
                .with_context(|| format!("移行先を作成できません ({leaf})"))?;
            let file = stage(&target, bytes)?;
            let handle = same_file::Handle::from_file(file.as_file().try_clone()?)?;
            outputs.push((key, target, file, handle, stamp(bytes)));
            Ok(())
        };
        for (leaf, text) in &extra {
            prepare(leaf, text.as_bytes())?;
        }
        for (leaf, bytes) in &assets {
            prepare(leaf, bytes)?;
        }
        prepare(&format!("{name}.map.json"), data)?;
        prepare(name, source.as_bytes())?;
        ensure!(
            self.project(workspace)?.root == project.root,
            "保存先が変わりました"
        );
        let mut published = Vec::new();
        let result = (|| -> Result<()> {
            for (key, target, file, handle, revision) in outputs {
                ensure!(self.copy_target(&key)? == target, "保存先が変わりました");
                file.persist_noclobber(&target)?;
                published.push((key, target, handle, revision));
            }
            Ok(())
        })();
        if let Err(error) = result {
            // A concurrent writer may have replaced or edited an earlier
            // sidecar. Only remove the unchanged file that we published.
            for (key, target, handle, revision) in published.into_iter().rev() {
                if self.resolve(&key, false).is_ok_and(|p| p == target)
                    && same_file::Handle::from_path(&target).is_ok_and(|h| h == handle)
                    && fs::read(&target).is_ok_and(|bytes| stamp(bytes) == revision)
                {
                    fs::remove_file(target)?;
                }
            }
            return Err(error);
        }
        Ok(Reply::Saved {
            revision: stamp(source),
        })
    }

    pub(crate) fn start_copy(
        &self,
        key: String,
        source: String,
        count: usize,
    ) -> Result<FolderCopy> {
        ensure!(
            source.len() <= fuzukue_v3::MANUSCRIPT_BYTES && count <= 512,
            "原稿または添付の数が上限を超えています"
        );
        let target = self.copy_target(&key)?;
        let stage = tempfile::Builder::new()
            .prefix(".fuzukue-")
            .tempdir_in(target.parent().context("保存先が不正です")?)?;
        fs::File::create_new(stage.path().join("main.yu"))?.write_all(source.as_bytes())?;
        fs::create_dir(stage.path().join("inbox"))?;
        Ok(FolderCopy {
            stage,
            key,
            target,
            revision: stamp(source),
            remaining: count,
            budget: 512 * 1024 * 1024,
        })
    }
}

impl FolderCopy {
    pub fn add(&mut self, upload: Upload) -> Result<()> {
        let name = upload.name;
        ensure!(
            self.remaining > 0 && legal(&name) && !name.ends_with('.'),
            "添付名または件数が不正です"
        );
        let data = STANDARD.decode(upload.data)?;
        ensure!(
            data.len() <= UPLOAD_LIMIT && data.len() <= self.budget,
            "添付の上限を超えています"
        );
        let mut file = fs::File::create_new(self.stage.path().join("inbox").join(&name))
            .with_context(|| {
                format!("添付を保存できません。名前の重複を確認してください ({name})")
            })?;
        file.write_all(&data)?;
        self.budget -= data.len();
        self.remaining -= 1;
        Ok(())
    }
    pub fn finish(self, folders: &Folders) -> Result<Reply> {
        ensure!(self.remaining == 0, "未転送の添付があります");
        ensure!(
            folders.copy_target(&self.key)? == self.target,
            "保存先が変わりました"
        );
        publish(self.stage.path(), &self.target)?;
        let _ = self.stage.keep();
        Ok(Reply::Saved {
            revision: self.revision,
        })
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn publish(stage: &Path, destination: &Path) -> Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, stage, CWD, destination, RenameFlags::NOREPLACE)?;
    Ok(())
}
#[cfg(windows)]
fn publish(stage: &Path, destination: &Path) -> Result<()> {
    // On Windows rename cannot replace a destination directory.
    Ok(fs::rename(stage, destination)?)
}
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn publish(_stage: &Path, _destination: &Path) -> Result<()> {
    bail!("この環境ではフォルダの一括保存に対応していません")
}
