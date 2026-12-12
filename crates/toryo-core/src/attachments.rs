use crate::{Error, ToryoCore};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_SIZE: u64 = 50 * 1024 * 1024;
const MAX_CHUNK: usize = 384 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentAttachment {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub size: u64,
}

impl AgentAttachment {
    pub(crate) fn is_image(&self) -> bool {
        matches!(
            self.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    }

    pub(crate) fn path(&self, job_dir: &Path, index: usize) -> PathBuf {
        // Prefixing keeps Windows device names ordinary and preserves the extension.
        let name: String = self
            .name
            .chars()
            .map(|c| {
                if c.is_control()
                    || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let name = name.trim_end_matches([' ', '.']);
        let native_extension = match self.media_type.as_str() {
            "image/png" => Some("png"),
            "image/jpeg" => Some("jpg"),
            "image/gif" => Some("gif"),
            "image/webp" => Some("webp"),
            _ => None,
        };
        let original_extension = Path::new(name).extension().and_then(|ext| ext.to_str());
        let extension = match (native_extension, original_extension) {
            (Some(native), Some(original))
                if original.eq_ignore_ascii_case(native)
                    || (native == "jpg" && original.eq_ignore_ascii_case("jpeg")) =>
            {
                Some(original)
            }
            (Some(native), _) => Some(native),
            (None, original) => original.filter(|ext| ext.len() <= 24),
        };
        let stem = if original_extension == extension {
            Path::new(name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(name)
        } else {
            name
        };
        // Leave enough space for the sequence prefix and extension on Unix and Windows.
        let stem = &stem[..stem.floor_char_boundary(220)];
        let mut filename = format!("{:02}-{stem}", index + 1);
        if let Some(ext) = extension {
            filename.push('.');
            filename.push_str(ext);
        }
        job_dir.join("attachments").join(filename)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn staged_root(root: &Path) -> PathBuf {
    root.join("staged-attachments")
}

impl ToryoCore {
    pub(crate) fn stage_generated_attachment(
        &self,
        id: &str,
        name: &str,
        mut command: std::process::Command,
    ) -> Result<AgentAttachment, Error> {
        if !valid_id(id) {
            return Err(Error::InvalidInput);
        }
        let dir = staged_root(&self.inner.store.root);
        fs::create_dir_all(&dir)?;
        let file = tempfile::NamedTempFile::new_in(&dir)?;
        command.stdout(file.reopen()?).stderr(std::process::Stdio::null());
        if !command.status()?.success() {
            return Err(Error::Unavailable);
        }
        let size = file.as_file().metadata()?.len();
        if size > MAX_SIZE {
            return Err(Error::InvalidInput);
        }
        file.as_file().sync_all()?;
        let _runtime = self.inner.lock()?;
        prune_staging(&dir, self.inner.retention.requests);
        file.persist(dir.join(id)).map_err(|error| error.error)?;
        Ok(AgentAttachment {
            id: id.into(),
            name: name.into(),
            media_type: "text/plain".into(),
            size,
        })
    }

    /// Accept a bounded, replayable chunk over the authenticated local agent route.
    pub(crate) fn stage_agent_attachment(
        &self,
        id: &str,
        size: u64,
        offset: u64,
        data: &str,
    ) -> Result<(), Error> {
        if !valid_id(id) || size > MAX_SIZE || data.len() > 4 * MAX_CHUNK / 3 {
            return Err(Error::InvalidInput);
        }
        let bytes = STANDARD.decode(data).map_err(|_| Error::InvalidInput)?;
        if offset > size || bytes.len() as u64 > size - offset || (bytes.is_empty() && size != 0) {
            return Err(Error::InvalidInput);
        }
        // The same lock protects pinning a complete file into an accepted job.
        let _runtime = self.inner.lock()?;
        let dir = staged_root(&self.inner.store.root);
        fs::create_dir_all(&dir)?;
        let path = dir.join(id);
        if offset == 0 && !path.exists() {
            prune_staging(&dir, self.inner.retention.requests);
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let len = file.metadata()?.len();
        if offset > len || len > size {
            return Err(Error::InvalidInput);
        }
        file.seek(SeekFrom::Start(offset))?;
        let overlap = ((len - offset) as usize).min(bytes.len());
        let mut previous = vec![0; overlap];
        file.read_exact(&mut previous)?;
        if previous != bytes[..overlap] {
            return Err(Error::RequestConflict);
        }
        file.write_all(&bytes[overlap..])?;
        file.sync_data()?;
        Ok(())
    }
}

pub(crate) fn pin(root: &Path, job_dir: &Path, files: &[AgentAttachment]) -> Result<(), Error> {
    if files.is_empty() {
        return Ok(());
    }
    if files.len() > 8
        || files
            .iter()
            .map(|file| &file.id)
            .collect::<HashSet<_>>()
            .len()
            != files.len()
    {
        return Err(Error::InvalidInput);
    }
    fs::create_dir(job_dir.join("attachments"))?;
    for (index, file) in files.iter().enumerate() {
        if !valid_id(&file.id)
            || file.size > MAX_SIZE
            || file.name.is_empty()
            || file.name.len() > 1024
            || file.media_type.len() > 127
        {
            return Err(Error::InvalidInput);
        }
        let pinned = file.path(job_dir, index);
        let source = staged_root(root).join(&file.id);
        if fs::metadata(&source)
            .map_err(|_| Error::InvalidInput)?
            .len()
            != file.size
        {
            return Err(Error::InvalidInput);
        }
        fs::copy(source, &pinned)?;
        crate::store::sync_file(&pinned)?;
    }
    crate::store::sync_directory(&job_dir.join("attachments"))?;
    crate::store::sync_directory(job_dir)?;
    Ok(())
}

pub(crate) fn release(root: &Path, files: &[AgentAttachment]) {
    for file in files {
        if valid_id(&file.id) {
            let _ = fs::remove_file(staged_root(root).join(&file.id));
        }
    }
}

fn prune_staging(dir: &Path, retention: Duration) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let outdated = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age > retention);
            if outdated {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}
