//! Compare every source against the version shown in the editor. Keep
//! original files in one dated directory, using their project-relative
//! paths. Revalidate input versions immediately before publishing.
use super::super::super::{plain, project_component, InputKind, Project};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::stamp;
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

pub(super) type Files = BTreeMap<String, Vec<u8>>;
pub(super) type Pins = BTreeMap<String, Option<String>>;

pub(super) fn sibling(entry: &str, name: &str) -> Result<String> {
    ensure!(project_component(name), "保存先のファイル名が不正です");
    Ok(match entry.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{name}"),
        None => name.to_owned(),
    })
}

fn destination(project: &Project, key: &str) -> Result<PathBuf> {
    let (dir, name) = key.rsplit_once('/').unwrap_or(("", key));
    ensure!(
        project_component(name)
            && !dir
                .split('/')
                .any(|c| c.eq_ignore_ascii_case("Fuzukue-backups")),
        "退避先や非公開の名前には同期できません"
    );
    Ok(project.resolve(dir)?.join(name))
}

pub(super) fn dependency(project: &Project, key: &str) -> Result<PathBuf> {
    project
        .resolve_input(key, InputKind::Attachment)
        .or_else(|_| project.resolve_input(key, InputKind::Style))
}
pub(super) fn input(project: &Project, key: &str) -> Result<Vec<u8>> {
    let path = dependency(project, key)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        plain(&meta) && meta.is_file() && meta.len() <= (128 << 20),
        "同期できない入力です: {key}"
    );
    Ok(fs::read(path)?)
}

fn read(project: &Project, key: &str) -> Result<Option<Vec<u8>>> {
    let path = destination(project, key)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                plain(&meta)
                    && meta.is_file()
                    && meta.len() <= (128 << 20)
                    && project.resolve(key)? == path,
                "通常のファイルではありません: {key}"
            );
            Ok(Some(fs::read(path)?))
        }
    }
}

/// A read set covers the unchanged contributing files too. A new
/// manuscript has explicit None entries for each absent destination.
#[derive(Default)]
pub(super) struct Batch {
    pub pins: Pins,
    pub old: Files,
    pub new: Files,
}

impl Batch {
    pub fn watch(&mut self, project: &Project, key: &str) -> Result<()> {
        if !self.pins.contains_key(key) {
            let bytes = read(project, key)?;
            self.pins.insert(key.to_owned(), bytes.as_ref().map(stamp));
            if let Some(bytes) = bytes {
                self.old.insert(key.to_owned(), bytes);
            }
        }
        Ok(())
    }

    pub fn put(&mut self, project: &Project, key: &str, bytes: Vec<u8>) -> Result<()> {
        self.watch(project, key)?;
        if self.old.get(key) != Some(&bytes) {
            ensure!(
                self.new.insert(key.to_owned(), bytes).is_none(),
                "同期先が重複しています: {key}"
            );
        }
        Ok(())
    }

    fn check(&self, project: &Project, key: &str) -> Result<()> {
        let actual = if self.new.contains_key(key) {
            read(project, key)?.as_ref().map(stamp)
        } else {
            Some(stamp(input(project, key)?))
        };
        ensure!(
            self.pins[key] == actual,
            "確認後にファイルが変更されました。もう一度同期してください: {key}"
        );
        Ok(())
    }

    pub fn apply<G>(
        &self,
        project: &Project,
        entry: &str,
        commit_guard: impl FnOnce() -> G,
    ) -> Result<Option<PathBuf>> {
        if self.new.is_empty() {
            return Ok(None);
        }
        for key in self.pins.keys() {
            if self.pins[key].is_some() || self.new.contains_key(key) {
                self.check(project, key)?;
            }
        }
        let parent = sibling(entry, "Fuzukue-backups")?;
        let dir = destination(project, &parent)?;
        fs::create_dir_all(&dir)?;
        ensure!(
            dir == project.resolve(&parent)? && dir.is_dir(),
            "退避先が変わりました"
        );
        let lock = dir.join(".sync.lock");
        if let Ok(m) = lock.symlink_metadata() {
            ensure!(plain(&m) && m.is_file(), "同期ロックが不正です");
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock)?;
        // Different chapters can finish converting at the same time.
        // Serialize only publication. Recheck all inputs after waiting
        // so a competing edit can never inherit the earlier plan.
        lock.lock().context("退避先をロックできません")?;
        for key in self.pins.keys() {
            if self.pins[key].is_some() || self.new.contains_key(key) {
                self.check(project, key)?;
            }
        }
        let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let backup = tempfile::Builder::new()
            .prefix(&format!("sync-{time}-"))
            .tempdir_in(&dir)?;
        let mut staged = Vec::new();
        for (key, bytes) in &self.new {
            let path = destination(project, key)?;
            let mut file = NamedTempFile::new_in(path.parent().context("保存先が不正です")?)?;
            file.write_all(bytes)?;
            if let Some(original) = self.old.get(key) {
                let permissions = path.symlink_metadata()?.permissions();
                ensure!(!permissions.readonly(), "読み取り専用のファイルです: {key}");
                // A rename into the archive makes inode-following editors
                // (notably Zed) move the active buffer to the backup. Give
                // the backup its own identity before touching any target.
                let saved = backup.path().join(key);
                fs::create_dir_all(saved.parent().context("退避先が不正です")?)?;
                let mut copy = fs::File::create_new(&saved)?;
                copy.write_all(original)?;
                copy.set_permissions(permissions.clone())?;
                copy.sync_all()?;
                ensure!(
                    fs::read(&saved)? == *original,
                    "退避先の照合に失敗しました: {key}"
                );
                file.as_file().set_permissions(permissions)?;
            }
            file.as_file().sync_all()?;
            staged.push((key, path, file));
        }
        // Publish the map last. Never leave a map claiming a partially
        // synchronized revision when opening the pair from another process.
        staged.sort_by_key(|(key, _, _)| key.ends_with(".yu.map.json"));
        let replaced = self.new.keys().any(|key| self.old.contains_key(key));
        let mut installed = Vec::new();
        // Share the server's save lock just for the final checks and
        // publication. Layout, backup copies and fsync stay off that lock.
        let _guard = commit_guard();
        let archive = backup.keep();
        let result = (|| -> Result<()> {
            for (key, path, file) in staged {
                ensure!(
                    destination(project, key)? == path && dir == project.resolve(&parent)?,
                    "同期先が変わりました"
                );
                self.check(project, key)?;
                if self.old.contains_key(key) {
                    file.persist(&path).map_err(|e| e.error)?;
                } else {
                    file.persist_noclobber(&path).map_err(|e| e.error)?;
                }
                installed.push((key, path));
            }
            // An external checkout can replace a read-only dependency
            // while other files are being staged. Roll back in that case.
            for (key, expected) in &self.pins {
                if expected.is_some() && !self.new.contains_key(key) {
                    self.check(project, key)?;
                }
            }
            for (key, bytes) in &self.new {
                ensure!(
                    read(project, key)?.as_ref() == Some(bytes),
                    "保存後の照合に失敗しました: {key}"
                );
            }
            Ok(())
        })();
        if let Err(err) = result {
            for (key, path) in installed.into_iter().rev() {
                if !read(project, key).is_ok_and(|v| v.as_ref() == Some(&self.new[key])) {
                    continue;
                }
                if let Some(original) = self.old.get(key) {
                    let old = archive.join(key);
                    if fs::read(&old).is_ok_and(|v| v == *original) {
                        let _ = fs::rename(old, path);
                    }
                } else {
                    let _ = fs::remove_file(path);
                }
            }
            return Err(err.context(format!(
                "同期を中断しました。復元できなかった原本の退避先は {}",
                archive.display()
            )));
        }
        if !replaced {
            let _ = fs::remove_dir(&archive);
            Ok(None)
        } else {
            Ok(Some(archive))
        }
    }
}
