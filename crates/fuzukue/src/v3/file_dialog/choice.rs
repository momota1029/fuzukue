use super::{paths, Servers};
use anyhow::{ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_v3::{Reply, Request};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum Choice {
    Local(paths::Choice),
    Server {
        server: usize,
        path: String,
        base: Option<String>,
    },
}
impl Choice {
    pub fn name(&self) -> Result<String> {
        match self {
            Choice::Local(file) => file.path.file_name().and_then(|name| name.to_str()),
            Choice::Server { path, .. } => path.rsplit('/').next(),
        }
        .map(str::to_owned)
        .context(tr!("v3-name-unreadable"))
    }

    pub(super) fn exists(&self) -> bool {
        match self {
            Choice::Local(file) => file.exists(),
            Choice::Server { base, .. } => base.is_some(),
        }
    }

    pub(super) fn label(&self, servers: &Servers) -> String {
        match self {
            Choice::Local(file) => tr!("v3-device-path", path = file.path.display()),
            Choice::Server { server, path, .. } => format!("{}　{path}", servers.name(*server)),
        }
    }

    /// Blocking. Only a confirmed server destination ever leaves this device.
    pub fn save(self, servers: &Servers, bytes: &[u8]) -> Result<()> {
        match self {
            Choice::Local(file) => {
                let mut tmp = tempfile::NamedTempFile::new_in(
                    file.path.parent().context(tr!("v3-destination-unknown"))?,
                )?;
                tmp.write_all(bytes)?;
                tmp.flush()?;
                file.persist(tmp)?;
            }
            Choice::Server { server, path, base } => {
                let endpoint = servers.endpoint(server)?;
                let limit = if path.to_ascii_lowercase().ends_with(".yu") {
                    1
                } else if path.to_ascii_lowercase().ends_with(".pdf") {
                    fuzukue_v3::PDF_BYTES >> 20
                } else if path.to_ascii_lowercase().ends_with(".zip") {
                    fuzukue_v3::TEX_ZIP_BYTES >> 20
                } else {
                    fuzukue_v3::INLINE_FILE_BYTES >> 20
                };
                ensure!(
                    bytes.len() <= limit * 1024 * 1024,
                    tr!("v3-server-limit", limit = limit)
                );
                let request = if bytes.len() > fuzukue_v3::INLINE_FILE_BYTES
                    && path.to_ascii_lowercase().ends_with(".zip")
                {
                    Request::WriteTexZip {
                        path,
                        base,
                        bytes: fuzukue_v3::wire::TexZip::new(bytes.to_vec())?,
                    }
                } else if bytes.len() > fuzukue_v3::INLINE_FILE_BYTES {
                    Request::WritePdf {
                        path,
                        base,
                        bytes: fuzukue_v3::wire::Pdf::new(bytes.to_vec())?,
                    }
                } else {
                    Request::WriteFile {
                        path,
                        base,
                        bytes: STANDARD.encode(bytes),
                    }
                };
                let result = endpoint.connection().call(request)?;
                match result {
                    Reply::Saved { .. } => {}
                    Reply::Conflict => {
                        anyhow::bail!(tr!("v3-destination-changed"))
                    }
                    _ => anyhow::bail!(tr!("v3-server-save-error")),
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Library,
    Project,
    Development,
    FolderCopy,
    Material,
    AppSource,
    Image,
    Manuscript,
    Save(&'static str),
    NameDraft(usize),
}
impl Purpose {
    pub(super) fn selects_directory(self) -> bool {
        matches!(self, Self::Project | Self::Library | Self::Development)
    }
    pub(super) fn device_allowed(self) -> bool {
        !matches!(
            self,
            Self::Library
                | Self::Project
                | Self::Development
                | Self::FolderCopy
                | Self::Manuscript
                | Self::Save("yu")
                | Self::NameDraft(_)
        )
    }
    pub(super) fn extension(self) -> Option<&'static str> {
        match self {
            Self::Save(ext) => Some(ext),
            Self::NameDraft(_) => Some("yu"),
            _ => None,
        }
    }
    pub(super) fn filter(self) -> Option<&'static str> {
        match self {
            Self::Manuscript | Self::AppSource => Some("yu"),
            Self::Image => Some("png/jpg/jpeg"),
            purpose => purpose.extension(),
        }
    }
    pub(super) fn check_name(self, name: &str) -> Result<()> {
        if let Some(ext) = self.filter() {
            ensure!(
                paths::matches(name, Some(ext), false),
                tr!("v3-extension", ext = ext)
            );
        }
        Ok(())
    }
}

/// Use a separate type for server paths. A Windows drive letter is meaningful
/// only on the device and must never be leaked by a location switch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Folder {
    Local(PathBuf),
    Server(String),
}
impl Folder {
    pub(super) fn address(&self) -> String {
        match self {
            Self::Local(p) => p.to_string_lossy().into_owned(),
            Self::Server(s) => s.clone(),
        }
    }
    pub(super) fn child(&self, file: &str) -> Self {
        match self {
            Self::Local(p) => Self::Local(p.join(file)),
            Self::Server(s) => Self::Server(super::server::join(s, file)),
        }
    }
    pub(super) fn parent(&self) -> Option<Self> {
        match self {
            Self::Local(p) => p.parent().map(Path::to_owned).map(Self::Local),
            Self::Server(s) if s.is_empty() => None,
            Self::Server(s) => Some(Self::Server(
                s.rsplit_once('/')
                    .map_or("", |(parent, _)| parent)
                    .to_owned(),
            )),
        }
    }
}
