use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Locate the default fuzukue-server home without changing the filesystem.
pub fn default_home(user_home: &Path) -> io::Result<PathBuf> {
    let home = user_home.join(".fuzukue-server");
    match fs::symlink_metadata(&home) {
        Ok(_) => return Ok(home),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let legacy = user_home.join(".tebunko");
    match fs::metadata(&legacy) {
        Ok(metadata) if metadata.is_dir() => Ok(legacy),
        Ok(_) => Ok(home),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(home),
        Err(error) => Err(error),
    }
}

/// Environment variable containing the OS user's home directory.
pub const USER_HOME_VAR: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// Default port for the local fuzukue-server listener.
pub const DEFAULT_PORT: u16 = 7878;
