//! Only a registered manuscript can anchor an import. Resolve its parent on
//! the owning host, then publish a completed copy without replacing any file.
use super::*;
use fuzukue_server_protocol::yumark_images::{matches_image, valid_name, MAX_YUMARK_IMAGE_BYTES};
use std::io::Write;

impl ToryoCore {
    fn image_parent(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        entry: &str,
    ) -> Result<PathBuf, Error> {
        if !Path::new(entry)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("yu"))
        {
            return Err(Error::InvalidInput);
        }
        // Native absolute locators can be canonicalized to a different file.
        // A replaced manuscript must not redirect the image to that directory.
        if workspace.0 == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            check_native_entry(Path::new(entry))?;
        }
        let source = self.resolve_document_path(actor, workspace, entry)?;
        if !fs::symlink_metadata(&source).map_err(read_error)?.is_file() {
            return Err(Error::InvalidInput);
        }
        Ok(source.parent().ok_or(Error::InvalidInput)?.to_owned())
    }

    pub(crate) fn import_yumark_image(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        entry: &str,
        names: &[String],
        data: &[u8],
    ) -> Result<String, Error> {
        let _lock = self
            .inner
            .document_write_lock
            .lock()
            .map_err(|_| Error::Unavailable)?;
        let parent = self.image_parent(actor, workspace, entry)?;
        import(&parent, names, data)
    }

    pub(crate) fn read_yumark_image(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        entry: &str,
        name: &str,
    ) -> Result<BinarySnapshot, Error> {
        let parent = self.image_parent(actor, workspace, entry)?;
        read(&parent, name)
    }
}

fn check_native_entry(path: &Path) -> Result<(), Error> {
    if !path.is_absolute() || !fs::symlink_metadata(path).map_err(read_error)?.is_file() {
        return Err(Error::OutsideWorkspace);
    }
    for parent in path.ancestors().skip(1) {
        let metadata = fs::symlink_metadata(parent).map_err(read_error)?;
        if !metadata.is_dir() {
            return Err(Error::OutsideWorkspace);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // Directory junctions also redirect a native path.
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(Error::OutsideWorkspace);
            }
        }
    }
    Ok(())
}

fn import(parent: &Path, names: &[String], data: &[u8]) -> Result<String, Error> {
    if names.is_empty() || names.len() > 256 || !names.iter().all(|n| matches_image(n, data)) {
        return Err(Error::InvalidInput);
    }
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(read_error)?;
    staged.write_all(data).map_err(read_error)?;
    staged.as_file().sync_all().map_err(read_error)?;
    for name in names {
        match staged.persist_noclobber(parent.join(name)) {
            Ok(_) => {
                crate::store::sync_directory(parent).map_err(read_error)?;
                return Ok(name.clone());
            }
            Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => staged = err.file,
            Err(err) => return Err(read_error(err.error)),
        }
    }
    Err(Error::DocumentDestinationExists)
}

fn read(parent: &Path, name: &str) -> Result<BinarySnapshot, Error> {
    if !valid_name(name) {
        return Err(Error::InvalidInput);
    }
    let path = document_path(parent, name)?;
    let meta = fs::symlink_metadata(&path).map_err(read_error)?;
    if !meta.is_file() || path.parent() != Some(parent) {
        return Err(Error::OutsideWorkspace);
    }
    if meta.len() > MAX_YUMARK_IMAGE_BYTES as u64 {
        return Err(Error::DocumentTooLarge);
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(read_error)?
        .take(MAX_YUMARK_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if !matches_image(name, &bytes) {
        return Err(Error::InvalidInput);
    }
    Ok(BinarySnapshot {
        revision: format!("{:x}", Sha256::digest(&bytes)),
        media_type: binary_type(&path).ok_or(Error::InvalidInput)?,
        pdf_revision: None,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collisions_keep_both_and_read_only_direct_images() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let parent = dir.path().canonicalize()?;
        let names = ["花.PNG".to_owned(), "花-2.PNG".to_owned()];
        let bytes = b"\x89PNG\r\n\x1a\nfirst";
        fs::write(parent.join(&names[0]), b"original")?;
        assert_eq!(import(&parent, &names, bytes)?, names[1]);
        assert_eq!(fs::read(parent.join(&names[0]))?, b"original");
        assert_eq!(read(&parent, &names[1])?.bytes, bytes);
        assert_eq!(
            import(&parent, &names, bytes),
            Err(Error::DocumentDestinationExists)
        );
        assert!(read(&parent, &names[0]).is_err());
        assert!(read(&parent, "../other.png").is_err());
        assert!(import(&parent, &["file.jpg".into()], bytes).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(parent.join(&names[1]), parent.join("link.png"))?;
            assert!(read(&parent, "link.png").is_err());
            fs::write(parent.join("main.yu"), b"...")?;
            check_native_entry(&parent.join("main.yu"))?;
            std::os::unix::fs::symlink(&parent, parent.join("redirect"))?;
            assert!(check_native_entry(&parent.join("redirect/main.yu")).is_err());
        }
        Ok(())
    }
}
