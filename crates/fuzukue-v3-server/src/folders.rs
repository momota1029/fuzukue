//! Public folder names are stable workspace identities. Only the server knows
//! their native paths until a workspace manager requests them. Reads and
//! directory enumeration run outside the store lock.
use crate::store::{legal, regular, replace, stage};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_v3::{stamp, Entry, Reply, PRIMARY};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

mod copy;
pub(super) use copy::FolderCopy;

const LIMIT: usize = fuzukue_v3::INLINE_FILE_BYTES;

#[derive(Clone)]
pub struct Folders {
    roots: Vec<(String, PathBuf)>,
    home: PathBuf,
    registered: BTreeMap<String, PathBuf>,
    remote_registry: bool,
}

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        } // reparse point
    }
    !meta.is_symlink() && (meta.is_file() || meta.is_dir())
}

// A reviewed card keeps the harness's conventional recovery path. Never
// accept a destination (or a history path) from a proposal or a card.
fn card_backup(path: &Path, prior: &[u8]) -> Result<tempfile::TempDir> {
    let root = path.ancestors().nth(3).context("カードの位置が不正です")?;
    let history = root.join(".history");
    match fs::create_dir(&history) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let meta = history.symlink_metadata()?;
    ensure!(
        plain(&meta) && meta.is_dir() && history.canonicalize()? == history,
        "履歴の保存先を確認してください"
    );
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    let folder = tempfile::Builder::new()
        .prefix(&format!("{time}-"))
        .tempdir_in(&history)?;
    let file = folder.path().join(path.strip_prefix(root)?);
    fs::create_dir_all(file.parent().context("履歴を作成できません")?)?;
    stage(&file, prior)?.persist_noclobber(file)?;
    Ok(folder)
}

impl Folders {
    pub fn new(root: &Path, home: &Path) -> Self {
        Self {
            roots: vec![(PRIMARY.to_owned(), root.to_owned())],
            home: home.to_owned(),
            registered: BTreeMap::new(),
            remote_registry: false,
        }
    }

    pub fn register(&mut self, extra: Vec<String>) -> Result<()> {
        // An alias must never silently inherit another folder's conversation.
        let index = self.home.join("folders.json");
        let mut past: BTreeMap<String, PathBuf> = if index.try_exists()? {
            serde_json::from_slice(&fs::read(&index)?)?
        } else {
            BTreeMap::new()
        };
        for item in extra {
            let (name, path) = item.split_once('=').context("--folder NAME=DIR")?;
            ensure!(
                legal(name) && !path.is_empty() && name.len() <= 90,
                "公開名とフォルダを確認してください"
            );
            let dir = Path::new(path).canonicalize()?;
            ensure!(
                dir.is_dir() && !dir.starts_with(&self.home),
                "公開するフォルダが不正です"
            );
            ensure!(
                self.roots
                    .iter()
                    .all(|(other, d)| other != name && !dir.starts_with(d) && !d.starts_with(&dir)),
                "公開名が重複しているか、公開フォルダが重なっています"
            );
            ensure!(
                past.get(name).is_none_or(|old| old == &dir),
                "別のフォルダで使用済みの公開名です"
            );
            past.insert(name.to_owned(), dir.clone());
            self.roots.push((name.to_owned(), dir));
        }
        if self.roots.len() > 1 {
            replace(&index, &serde_json::to_vec(&past)?)?;
        }
        Ok(())
    }
    pub fn names(&self) -> Vec<String> {
        self.roots.iter().map(|(name, _)| name.clone()).collect()
    }

    fn library_key(&self) -> Result<String> {
        let path = self.home.join("library.json");
        if !path.try_exists()? {
            return Ok(String::new());
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }
    pub fn bind_library(&self, path: &str) -> Result<Reply> {
        if !path.is_empty() {
            ensure!(
                self.resolve(path, false)?.is_dir(),
                "資料庫のフォルダを選んでください"
            );
        }
        replace(&self.home.join("library.json"), &serde_json::to_vec(path)?)?;
        self.library()
    }
    pub fn library(&self) -> Result<Reply> {
        let path = self.library_key()?;
        let mut keys = vec![];
        if !path.is_empty() {
            if let Ok(Reply::Entries { entries }) = self.browse(&path) {
                keys = entries
                    .into_iter()
                    .filter(|e| e.folder && fuzukue_v3_chat::project_component(&e.name))
                    .map(|e| e.name)
                    .collect();
            }
        }
        Ok(Reply::Library { path, keys })
    }
    pub fn references(
        &self,
        keys: &[String],
    ) -> Result<BTreeMap<String, fuzukue_v3_chat::Project>> {
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let library = self.library_key()?;
        ensure!(
            !library.is_empty() && keys.len() <= 64,
            "登録済みの資料庫から64件まで選んでください"
        );
        keys.iter()
            .map(|path| {
                let (base, name) = path.rsplit_once('/').context("資料キーが必要です")?;
                ensure!(
                    base == library && fuzukue_v3_chat::project_component(name),
                    "資料を選び直してください"
                );
                let root = self.resolve(path, false)?;
                ensure!(root.is_dir(), "資料のフォルダが見つかりません");
                Ok((
                    name.to_owned(),
                    fuzukue_v3_chat::Project {
                        root,
                        label: name.into(),
                        private: self.home.clone(),
                        library: None,
                    },
                ))
            })
            .collect()
    }

    pub fn development_path(&self, key: &str) -> Result<PathBuf> {
        let project = self.project(key)?;
        ensure!(
            !self.home.starts_with(&project.root)
                && !project
                    .library
                    .is_some_and(|p| p.starts_with(&project.root)),
            "状態や資料庫を含まない作業先を選んでください"
        );
        Ok(PathBuf::from(display(&project.root)))
    }
    pub fn project(&self, key: &str) -> Result<fuzukue_v3_chat::Project> {
        let root = self.resolve(key, false)?;
        ensure!(
            root.is_dir()
                && !root.starts_with(&self.home)
                && key.split('/').all(fuzukue_v3_chat::project_component),
            "研究フォルダを選んでください"
        );
        let library = self.library_key()?;
        let library = if library.is_empty() {
            None
        } else {
            self.resolve(&library, false).ok()
        };
        ensure!(
            !library.as_ref().is_some_and(|p| root.starts_with(p))
                && !key.split('/').any(|n| n.eq_ignore_ascii_case("reference")),
            "資料庫は資料キーを選んでください"
        );
        Ok(fuzukue_v3_chat::Project {
            label: key.into(),
            root,
            private: self.home.clone(),
            library,
        })
    }

    fn resolve(&self, key: &str, new_leaf: bool) -> Result<PathBuf> {
        ensure!(key.len() <= 4096, "パスが長すぎます");
        let mut parts = key.split('/').peekable();
        let label = parts.next().context("公開名が必要です")?;
        let root = &self
            .roots
            .iter()
            .find(|(name, _)| name == label)
            .context("未登録のフォルダです")?
            .1;
        let mut dir = root.clone();
        ensure!(
            plain(&dir.symlink_metadata()?) && dir.canonicalize()? == *root,
            "公開先が変わりました"
        );
        while let Some(name) = parts.next() {
            ensure!(
                legal(name) && !name.ends_with('.'),
                "パスを確認してください"
            );
            dir.push(name);
            ensure!(!dir.starts_with(&self.home), "非公開のフォルダです");
            let meta = match dir.symlink_metadata() {
                Err(e)
                    if new_leaf
                        && parts.peek().is_none()
                        && e.kind() == io::ErrorKind::NotFound =>
                {
                    break
                }
                other => other?,
            };
            ensure!(
                plain(&meta) && (parts.peek().is_none() || meta.is_dir()),
                "リンクや特殊ファイルは使えません"
            );
            #[cfg(windows)]
            ensure!(
                dir.canonicalize()?.file_name() == dir.file_name(),
                "パスの大文字と小文字を確認してください"
            );
        }
        Ok(dir)
    }

    /// Draft directories are siblings of the history store's index files.
    /// They cannot be reached by browsing a public root.
    pub(super) fn draft_root(&self) -> Result<PathBuf> {
        let root = self.home.join("drafts");
        match fs::create_dir(&root) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let meta = root.symlink_metadata()?;
        ensure!(meta.is_dir() && plain(&meta), "下書きの保存先が不正です");
        Ok(root)
    }

    pub(super) fn new_manuscript(&self, destination: &str) -> Result<PathBuf> {
        let (_, name) = destination
            .rsplit_once('/')
            .context("保存先を選んでください")?;
        super::store::manuscript(name)?;
        let file = self.resolve(destination, true)?;
        ensure!(!file.try_exists()?, "保存先がすでに存在します");
        Ok(file)
    }

    pub fn manuscript(&self, file: &str) -> Result<PathBuf> {
        if let Some(name) = file.strip_prefix(fuzukue_v3::DRAFT) {
            super::store::manuscript(name)?;
            let folder = self.draft_root()?.join(name);
            let meta = folder.symlink_metadata()?;
            ensure!(
                meta.is_dir() && plain(&meta) && folder.canonicalize()? == folder,
                "下書きの場所が不正です"
            );
            let path = folder.join(name);
            ensure!(
                path.try_exists()?,
                "この下書きには別の端末で名前が付けられました。原稿を開き直してください"
            );
            ensure!(plain(&path.symlink_metadata()?), "下書きの形式が不正です");
            return Ok(path);
        }
        let leaf = file.rsplit('/').next().unwrap_or(file);
        super::store::manuscript(leaf)?;
        if !file.contains('/') {
            return Ok(self.roots[0].1.join(leaf));
        }
        ensure!(
            fuzukue_v3::document_key(file) == file,
            "原稿の識別子が不正です"
        );
        self.resolve(file, false)
    }
    pub fn browse(&self, path: &str) -> Result<Reply> {
        let mut entries = Vec::new();
        let mut total = 0;
        for item in fs::read_dir(self.resolve(path, false)?)? {
            let item = item?;
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !legal(&name) || name.ends_with('.') || item.path().starts_with(&self.home) {
                continue;
            }
            let Ok(ty) = item.file_type() else { continue };
            if !(ty.is_dir() || ty.is_file()) {
                continue;
            }
            #[cfg(windows)]
            if !item.metadata().is_ok_and(|m| plain(&m)) {
                continue;
            }
            total += name.len() + 64;
            ensure!(total < 16 * 1024 * 1024, "フォルダ内の項目が多すぎます");
            entries.push(Entry {
                name,
                folder: ty.is_dir(),
            });
        }
        entries.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
        Ok(Reply::Entries { entries })
    }
    pub fn material(&self, path: &str) -> Result<Reply> {
        let file = self.resolve(path, false)?;
        regular(&file, LIMIT)?;
        Ok(Reply::Material {
            bytes: STANDARD.encode(fs::read(file)?),
        })
    }
    fn target(&self, path: &str) -> Result<(PathBuf, Option<String>)> {
        ensure!(path.contains('/'), "ファイル名を指定してください");
        let file = self.resolve(path, true)?;
        let extension = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        ensure!(
            extension == "yu"
                || extension.eq_ignore_ascii_case("pdf")
                || extension.eq_ignore_ascii_case("zip")
                || extension.eq_ignore_ascii_case("tex"),
            "保存形式が不正です"
        );
        if !file.try_exists()? {
            return Ok((file, None));
        }
        regular(
            &file,
            if extension.eq_ignore_ascii_case("pdf") {
                fuzukue_v3::PDF_BYTES
            } else if extension.eq_ignore_ascii_case("zip") {
                fuzukue_v3::TEX_ZIP_BYTES
            } else {
                LIMIT
            },
        )?;
        ensure!(
            !file.metadata()?.permissions().readonly(),
            "読み取り専用のファイルです"
        );
        let previous = stamp(fs::read(&file)?);
        Ok((file, Some(previous)))
    }
    pub fn check(&self, path: &str) -> Result<Reply> {
        Ok(Reply::Destination {
            current: self.target(path)?.1,
        })
    }
    pub fn apply_project_edit(
        &self,
        workspace: &str,
        edit: &fuzukue_v3::ProjectEdit,
    ) -> Result<Reply> {
        let project = self.project(workspace)?;
        let key = format!("{workspace}/{}", edit.path);
        let path = self.resolve(&key, false)?;
        let (text, _) = project.prepare_edit(edit)?;
        let permissions = path.metadata()?.permissions();
        ensure!(!permissions.readonly(), "読み取り専用のファイルです");
        let temp = stage(&path, text.as_bytes())?;
        temp.as_file().set_permissions(permissions)?;
        if self.resolve(&key, false)? != path
            || self.project(workspace)?.root != project.root
            || stamp(fs::read(&path)?) != edit.revision
        {
            return Ok(Reply::Conflict);
        }
        let backup = if edit.card.is_some() {
            let prior = fs::read(&path)?;
            if stamp(&prior) != edit.revision {
                return Ok(Reply::Conflict);
            }
            let copy = card_backup(&path, &prior)?;
            if self.resolve(&key, false)? != path || stamp(fs::read(&path)?) != edit.revision {
                return Ok(Reply::Conflict);
            }
            Some(copy)
        } else {
            None
        };
        temp.persist(&path)?;
        if let Some(copy) = backup {
            let _ = copy.keep();
        }
        Ok(Reply::Saved {
            revision: stamp(&text),
        })
    }

    pub fn write(&self, path: &str, base: Option<String>, body: String) -> Result<Reply> {
        let data = STANDARD.decode(body)?;
        ensure!(data.len() <= LIMIT, "保存上限は20 MiBです");
        self.save_file(path, base, data)
    }

    pub fn write_pdf(
        &self,
        path: &str,
        base: Option<String>,
        body: fuzukue_v3::wire::Pdf,
    ) -> Result<Reply> {
        ensure!(
            path.to_ascii_lowercase().ends_with(".pdf"),
            "PDF の保存先が不正です"
        );
        self.save_file(path, base, body.into_bytes())
    }

    pub fn write_tex_zip(
        &self,
        path: &str,
        base: Option<String>,
        body: fuzukue_v3::wire::TexZip,
    ) -> Result<Reply> {
        ensure!(
            path.to_ascii_lowercase().ends_with(".zip"),
            "TeX 一式の保存先が不正です"
        );
        self.save_file(path, base, body.into_bytes())
    }

    fn save_file(&self, path: &str, base: Option<String>, data: Vec<u8>) -> Result<Reply> {
        let (file, previous) = self.target(path)?;
        if previous != base {
            return Ok(Reply::Conflict);
        }
        match file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "pdf" => ensure!(data.starts_with(b"%PDF-"), "PDF 形式を確認してください"),
            "zip" => crate::tex_package::verify(&data)?,
            "yu" => ensure!(
                data.len() <= fuzukue_v3::MANUSCRIPT_BYTES && std::str::from_utf8(&data).is_ok(),
                "原稿は UTF-8、4 MiB までです"
            ),
            "tex" => {
                std::str::from_utf8(&data)?;
            }
            _ => bail!("保存形式が不正です"),
        }
        let temp = stage(&file, &data)?;
        if previous.is_some() {
            if self.target(path)?.1 != previous {
                return Ok(Reply::Conflict);
            }
            temp.as_file()
                .set_permissions(file.metadata()?.permissions())?;
            temp.persist(&file)?;
        } else {
            temp.persist_noclobber(&file)?;
        }
        Ok(Reply::Saved {
            revision: stamp(&data),
        })
    }
}

// "folders.json" reserves identities even after removal. Only explicitly
// enabled registrations are restored. The desktop and TLS lists stay separate.
impl Folders {
    fn index(&self) -> PathBuf {
        self.home.join(if self.remote_registry {
            "remote-folders.json"
        } else {
            "desktop-folders.json"
        })
    }
    pub fn restore_workspaces(&mut self, remote: bool) -> Result<()> {
        self.remote_registry = remote;
        if !self.index().try_exists()? {
            return Ok(());
        }
        let saved: BTreeMap<String, PathBuf> = serde_json::from_slice(&fs::read(self.index())?)?;
        for (name, path) in saved {
            if self.roots.iter().any(|(n, _)| *n == name) {
                continue;
            }
            // Removable media may be missing. Keep its registration visible,
            // without retargeting an existing name to a replacement link.
            if path.canonicalize().is_ok_and(|p| p == path) && !self.home.starts_with(&path) {
                let _ = self.register(vec![format!("{name}={}", path.display())]);
            }
            self.registered.insert(name, path);
        }
        Ok(())
    }
    pub fn readable_workspaces(&self) -> Vec<String> {
        self.registered
            .keys()
            .filter(|n| self.project(n).is_ok())
            .cloned()
            .collect()
    }
    pub fn workspaces(&self) -> Vec<String> {
        self.registered.keys().cloned().collect()
    }
    fn registered(&self) -> fuzukue_v3::DesktopFolders {
        fuzukue_v3::DesktopFolders {
            fixed: self
                .roots
                .iter()
                .filter(|(n, _)| !self.registered.contains_key(n))
                .map(|(n, p)| (n.clone(), display(p)))
                .collect(),
            drafts: display(&self.home.join("drafts")),
            registered: self
                .registered
                .iter()
                .map(|(n, p)| (n.clone(), display(p)))
                .collect(),
            ..Default::default()
        }
    }
    pub fn change(&mut self, action: fuzukue_v3::FolderAction) -> Result<Reply> {
        use fuzukue_v3::FolderAction;
        let mut next = self.clone();
        match action {
            FolderAction::Add { path, name } => {
                ensure!(
                    !name.contains('=')
                        && !name.ends_with('.')
                        && !next.registered.contains_key(&name)
                        && next.registered.len() < 64,
                    "別の登録名を指定してください（上限 64 件）"
                );
                let dir = desktop_path(&path)?;
                ensure!(
                    dir.parent().is_some() && !self.home.starts_with(&dir) && display(&dir) == path,
                    "登録先をもう一度開いてください"
                );
                next.register(vec![format!("{name}={}", dir.display())])?;
                next.registered.insert(name, dir);
            }
            FolderAction::Remove { name } => {
                next.registered
                    .remove(&name)
                    .context("このフォルダは解除できません")?;
                next.roots.retain(|(key, _)| key != &name);
            }
            FolderAction::Browse { .. } => unreachable!(),
        }
        replace(&self.index(), &serde_json::to_vec(&next.registered)?)?;
        *self = next;
        Ok(Reply::DesktopFolders(self.registered()))
    }
    pub fn desktop_browse(&self, path: &str) -> Result<Reply> {
        let dir = desktop_path(path)?;
        ensure!(!dir.starts_with(&self.home), "履歴の保存先は登録できません");
        let mut reply = self.registered();
        reply.folder = display(&dir);
        reply.parent = dir.parent().map(display);
        for entry in fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            if path == self.home || !entry.file_name().to_str().is_some_and(legal) {
                continue;
            }
            if let Ok(m) = entry.path().symlink_metadata() {
                if m.is_dir() && plain(&m) {
                    reply.children.push(display(&path));
                }
            }
            if reply.children.len() >= 512 {
                break;
            }
        }
        reply.children.sort();
        Ok(Reply::DesktopFolders(reply))
    }
}

fn display(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(short) = s.strip_prefix(r"\\?\") {
        if !short.starts_with("UNC\\") {
            return short.to_owned();
        }
    }
    s.into_owned()
}

fn desktop_path(path: &str) -> Result<PathBuf> {
    let dir = if path.is_empty() || path == "~" || path.starts_with("~/") {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .context("ホームが見つかりません")?;
        PathBuf::from(home).join(path.strip_prefix("~/").unwrap_or_default())
    } else {
        PathBuf::from(path)
    };
    ensure!(dir.is_absolute(), "絶対パスを指定してください");
    #[cfg(windows)]
    ensure!(
        matches!(dir.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))),
        "ローカルドライブを指定してください"
    );
    let dir = dir.canonicalize()?;
    ensure!(
        dir.is_dir() && dir.to_str().is_some(),
        "フォルダを選択してください"
    );
    Ok(dir)
}
