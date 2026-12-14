use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
type PathUnits = Vec<u8>;
#[cfg(windows)]
type PathUnits = Vec<u16>;

#[cfg(unix)]
fn units(path: &Path) -> PathUnits {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(windows)]
fn units(path: &Path) -> PathUnits {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().collect()
}

#[cfg(unix)]
fn from_units(units: PathUnits) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(units).into()
}

#[cfg(windows)]
fn from_units(units: PathUnits) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(&units).into()
}

pub(crate) fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    units(path).serialize(serializer)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
    PathUnits::deserialize(deserializer).map(from_units)
}

// Keep the public diagnostics readable, but never lose the exact name used by Git
// when a saved job is reopened for publication.
pub(crate) mod readable {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        match path.to_str() {
            Some(text) => serializer.serialize_str(text),
            None => super::serialize(path, serializer),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Name {
            Text(String),
            Units(PathUnits),
        }
        Ok(match Name::deserialize(deserializer)? {
            Name::Text(text) => text.into(),
            Name::Units(units) => from_units(units),
        })
    }
}

pub(crate) mod many {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(
        paths: &[PathBuf],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        paths
            .iter()
            .map(|path| units(path))
            .collect::<Vec<_>>()
            .serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<PathBuf>, D::Error> {
        Vec::<PathUnits>::deserialize(deserializer)
            .map(|paths| paths.into_iter().map(from_units).collect())
    }
}

pub(crate) fn git_path(bytes: Vec<u8>) -> Result<PathBuf, crate::Error> {
    #[cfg(unix)]
    {
        Ok(from_units(bytes))
    }
    #[cfg(windows)]
    {
        String::from_utf8(bytes)
            .map(PathBuf::from)
            .map_err(|_| crate::Error::InvalidRoot)
    }
}

pub(crate) fn relative(path: &Path) -> bool {
    path.components().all(|part| match part {
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            // Windows also uses colons for drive prefixes and alternate data streams.
            !name.eq_ignore_ascii_case(".git") && (!cfg!(windows) || !name.contains(':'))
        }
        _ => false,
    })
}
