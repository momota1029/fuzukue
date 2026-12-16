//! Publish complete staged output with an exclusive rename.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
pub(super) use unix::write;

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
mod unix {
    use std::fs::File;
    use std::io::Write;

    use anyhow::{ensure, Context};
    use rustix::fs::{
        fstat, mkdirat, openat, renameat_with, unlinkat, AtFlags, Mode, OFlags, RenameFlags,
    };
    use rustix::io::Errno;

    use super::*;
    use crate::literature::input::open_directory;

    const OPEN_DIR: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC);

    fn directory(parent: &File, name: &str) -> Result<File> {
        match mkdirat(parent, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(error).context("cannot create inhibitor directory"),
        }
        Ok(openat(parent, name, OPEN_DIR, Mode::empty())
            .context("expected an ordinary inhibitor directory")?
            .into())
    }

    pub(in super::super) fn write(
        root: &Path,
        parents: &[&str],
        destination: &str,
        files: &BTreeMap<String, String>,
        single_file: bool,
    ) -> Result<()> {
        let mut parent = open_directory(root)?;
        for name in parents {
            parent = directory(&parent, name)?;
        }

        // Tempfile only generates an exclusive name here. All filesystem
        // operations, including cleanup, use directory descriptors.
        let staged = tempfile::Builder::new()
            .prefix(".inhibitor-stage-")
            .disable_cleanup(true)
            .make_in(".", |path| {
                let name = path.file_name().expect("generated staging name");
                mkdirat(&parent, name, Mode::RUSR | Mode::WUSR | Mode::XUSR)?;
                Ok(())
            })?;
        let name = staged
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .expect("ASCII staging name");
        let dir: File = openat(&parent, name, OPEN_DIR, Mode::empty())?.into();
        let mut stage = Stage {
            parent: &parent,
            dir,
            name,
            files: Vec::new(),
            published: false,
        };

        for (path, body) in files {
            if let Some((folder, file)) = path.split_once('/') {
                let folder_dir = directory(&stage.dir, folder)?;
                stage.files.push((Some(folder), file));
                new_file(&folder_dir, file, body)?;
            } else {
                stage.files.push((None, path));
                new_file(&stage.dir, path, body)?;
            }
        }

        // Check that the prepared descriptors are still reachable in the root.
        let destination_parent = parents
            .iter()
            .fold(root.to_path_buf(), |path, part| path.join(part));
        let current = open_directory(&destination_parent)?;
        ensure!(
            same(&current, &parent)
                && same(&open_directory(&destination_parent.join(name))?, &stage.dir),
            "inhibitor output directories changed during save"
        );

        let renamed = if single_file {
            renameat_with(
                &stage.dir,
                destination,
                &parent,
                destination,
                RenameFlags::NOREPLACE,
            )
        } else {
            renameat_with(&parent, name, &parent, destination, RenameFlags::NOREPLACE)
        };
        renamed.with_context(|| {
            format!("cannot publish new inhibitor destination {destination} (no overwrite)")
        })?;
        stage.published = !single_file;
        Ok(())
    }

    fn new_file(dir: &File, name: &str, body: &str) -> Result<()> {
        let mut file: File = openat(
            dir,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?
        .into();
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        Ok(())
    }

    fn same(a: &File, b: &File) -> bool {
        matches!((fstat(a), fstat(b)), (Ok(a), Ok(b)) if a.st_dev == b.st_dev && a.st_ino == b.st_ino)
    }

    struct Stage<'a> {
        parent: &'a File,
        dir: File,
        name: &'a str,
        files: Vec<(Option<&'a str>, &'a str)>,
        published: bool,
    }

    impl Drop for Stage<'_> {
        fn drop(&mut self) {
            if self.published {
                return;
            }
            for (folder, file) in &self.files {
                if let Some(folder) = folder {
                    if let Ok(dir) = openat(&self.dir, *folder, OPEN_DIR, Mode::empty()) {
                        let _ = unlinkat(&dir, *file, AtFlags::empty());
                        let _ = unlinkat(&self.dir, *folder, AtFlags::REMOVEDIR);
                    }
                } else {
                    let _ = unlinkat(&self.dir, *file, AtFlags::empty());
                }
            }
            if let Ok(dir) = openat(self.parent, self.name, OPEN_DIR, Mode::empty()) {
                if same(&dir.into(), &self.dir) {
                    let _ = unlinkat(self.parent, self.name, AtFlags::REMOVEDIR);
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
pub(super) fn write(
    _root: &Path,
    _parents: &[&str],
    _destination: &str,
    _files: &BTreeMap<String, String>,
    _single_file: bool,
) -> Result<()> {
    anyhow::bail!("exclusive inhibitor publication is unavailable on this platform")
}
