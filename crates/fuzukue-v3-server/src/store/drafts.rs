//! Untitled work lives under server state. Each draft has a private sibling
//! directory for dropped images. A used key stays reserved after naming.
use super::*;
use fuzukue_v3::{document_key, is_draft, DRAFT};

type DraftApps = std::collections::BTreeMap<String, String>;

impl Document {
    fn proposals(&self) -> impl Iterator<Item = (&str, &Turn)> {
        std::iter::once(("", &self.previous))
            .chain(self.rooms.iter().map(|(name, room)| (name.as_str(), room)))
            .flat_map(|(app, room)| room.turns.iter().map(move |turn| (app, turn)))
    }
}

impl Store {
    pub fn drafts(&self) -> Result<(Vec<String>, DraftApps)> {
        let mut owners = DraftApps::new();
        let mut files = vec![];
        for entry in fs::read_dir(self.folders.draft_root()?)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !entry.file_type()?.is_dir() || manuscript(&name).is_err() {
                continue;
            }
            let key = format!("{DRAFT}{name}");
            if self.folders.manuscript(&key).is_ok() {
                let owner = entry.path().join(".app");
                if owner.try_exists()? {
                    regular(&owner, 128)?;
                    owners.insert(key.clone(), fs::read_to_string(owner)?);
                }
                files.push(key);
            }
        }
        files.sort_by_cached_key(|file| {
            let number = file
                .strip_suffix(".yu")
                .and_then(|stem| stem.rsplit_once(' '))
                .and_then(|(_, n)| n.parse::<u64>().ok())
                .unwrap_or_default();
            std::cmp::Reverse(number)
        });
        Ok((files, owners))
    }

    pub fn create_draft(&self, slides: bool, source: &str, app: &str) -> Result<Reply> {
        ensure!(app.len() <= 128, "アプリ名が長すぎます");
        ensure!(
            source.len() <= fuzukue_v3::MANUSCRIPT_BYTES,
            "原稿は 4 MiB までです"
        );
        let dir = self.folders.draft_root()?;
        let title = if slides {
            "無題のスライド"
        } else {
            "無題の文書"
        };
        // The store lock serializes allocation. Keep the number monotone, even
        // when a client still holds a tab with an old revision.
        let sequence = dir.join("sequence");
        let next = if sequence.try_exists()? {
            fs::read_to_string(&sequence)?
                .parse::<u64>()?
                .checked_add(1)
                .context("下書きの番号が上限に達しました")?
        } else {
            1
        };
        replace(&sequence, next.to_string().as_bytes())?;
        let name = format!("{title} {next}.yu");
        let folder = dir.join(&name);
        fs::create_dir(&folder)?;
        if !app.is_empty() {
            replace(&folder.join(".app"), app.as_bytes())?;
        }
        let path = folder.join(&name);
        stage(&path, source.as_bytes())?.persist_noclobber(path)?;
        Ok(Reply::Draft {
            file: format!("{DRAFT}{name}"),
        })
    }

    pub fn name_draft(&mut self, file: &str, base: &str, destination: &str) -> Result<Reply> {
        ensure!(is_draft(file), "下書きを選んでください");
        let source = self.source(file)?;
        let revision = stamp(&source);
        if revision != base {
            return Ok(Reply::Conflict);
        }
        let old_path = self.folders.manuscript(file)?;
        let new_path = self.folders.new_manuscript(destination)?;
        let target = document_key(destination);
        let doc = self.doc(file)?;
        ensure!(!doc.active(), "対話が完了してから保存してください");
        ensure!(
            !self.path(target).try_exists()? && !self.cache.contains_key(target),
            "保存先には別の原稿の履歴があります。別の名前を指定してください"
        );

        // All writes are no-clobber. Check the whole set before publishing
        // any file. Install the manuscript last, keeping the draft on error.
        let mut pending = Vec::new();
        for item in fs::read_dir(old_path.parent().unwrap())? {
            let entry = item?;
            let name = entry.file_name();
            if !name.to_str().is_some_and(picture) {
                continue;
            }
            regular(&entry.path(), MAX_IMAGE)?;
            let dest = new_path.with_file_name(&name);
            let bytes = fs::read(entry.path())?;
            if dest.try_exists()? {
                regular(&dest, MAX_IMAGE)?;
                ensure!(
                    fs::read(&dest)? == bytes,
                    "同名の画像があります。別のフォルダを選んでください"
                );
            } else {
                pending.push((stage(&dest, &bytes)?, dest));
            }
        }
        for (app, turn) in doc.proposals() {
            let from = self.proposal(file, app, &turn.id);
            if from.try_exists()? {
                let dest = self.proposal(target, app, &turn.id);
                pending.push((stage(&dest, &fs::read(from)?)?, dest));
            }
        }
        self.watch_inbox(target, &doc)?;
        let history = self.path(target);
        pending.push((stage(&history, &serde_json::to_vec(&doc)?)?, history));
        pending.push((stage(&new_path, source.as_bytes())?, new_path));
        let mut installed = Vec::new();
        let result = (|| -> Result<()> {
            for (temp, dest) in pending {
                temp.persist_noclobber(&dest)?;
                installed.push(dest);
            }
            fs::remove_file(&old_path)?;
            Ok(())
        })();
        if let Err(error) = result {
            for dest in installed.into_iter().rev() {
                if let Err(e) = fs::remove_file(&dest) {
                    eprintln!("draft rollback: {e}");
                }
            }
            return Err(error);
        }
        self.cache.remove(file);
        self.cache.insert(target.to_owned(), doc);
        // From now on the named files are authoritative. No directory
        // cleanup is allowed to follow links or remove unknown contents.
        for (app, turn) in self.cache[target].proposals() {
            let _ = fs::remove_file(self.proposal(file, app, &turn.id));
        }
        let _ = fs::remove_file(self.path(file));
        let folder = old_path.parent().unwrap();
        let _ = fs::remove_file(folder.join(".app"));
        if let Ok(entries) = fs::read_dir(folder) {
            for entry in entries.flatten() {
                if entry.file_name().to_str().is_some_and(picture) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = fs::remove_dir(folder);
        Ok(Reply::Saved { revision })
    }
}
