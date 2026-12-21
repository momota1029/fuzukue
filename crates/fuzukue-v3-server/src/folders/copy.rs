//! Never expose a partial export. The connection owns a private staging
//! directory beside the destination and publishes it in one no-replace move.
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
    /// Publish both reviewed files in the same no-replace directory rename.
    pub(crate) fn save_migration(
        &self,
        workspace: &str,
        folder: &str,
        source: &str,
        map: &serde_json::Value,
    ) -> Result<Reply> {
        ensure!(
            legal(folder)
                && fuzukue_v3_chat::project_component(folder)
                && !folder.eq_ignore_ascii_case("reference"),
            "移行先のフォルダ名を確認してください"
        );
        let key = format!("{workspace}/{folder}");
        let target = self.copy_target(&key)?;
        let data = serde_json::to_vec_pretty(map)?;
        ensure!(
            !source.trim().is_empty()
                && source.len() <= 1024 * 1024
                && data.len() <= 4 * 1024 * 1024,
            "下書きまたは対応表のサイズが範囲外です"
        );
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

    pub(crate) fn start_copy(
        &self,
        key: String,
        source: String,
        count: usize,
    ) -> Result<FolderCopy> {
        ensure!(
            source.len() <= 1024 * 1024 && count <= 512,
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
