use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default = "default_port")]
    pub port: u16,
    pub models: Models,
    pub toryo: Toryo,
    #[serde(default)]
    pub recurring: Vec<Recurring>,
}

fn default_port() -> u16 {
    7878
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Models {
    pub front: String,
    pub front_effort: Option<String>,
    pub command: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toryo {
    pub host: String,
    pub management_directory: Option<PathBuf>,
    #[serde(default)]
    pub distro: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub bridge: String,
    #[serde(default)]
    pub socket: String,
    pub owner_key_file: PathBuf,
    #[serde(skip)]
    pub stdin_owner_key: Option<String>,
    // Accepted for existing homes created before the server ran its own desk.
    #[serde(rename = "desk_workspace")]
    _desk_workspace: Option<String>,
    #[serde(rename = "desk_snapshot")]
    _desk_snapshot: Option<String>,
    pub project_workspace: String,
    pub project_model: String,
    pub project_skills: Option<PathBuf>,
    #[serde(default)]
    pub writable: bool,
    pub test: Option<ProjectTest>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectTest {
    pub argv: Vec<String>,
    pub timeout: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recurring {
    pub name: String,
    pub text: String,
    pub interval_seconds: i64,
}

impl Settings {
    pub fn load(home: &Path) -> Result<Self> {
        let path = home.join("config.toml");
        let mut settings: Self = toml::from_str(
            &fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?,
        )
        .context("Invalid fuzukue-server configuration")?;
        let route = &mut settings.toryo;
        for value in [
            &route.host,
            &route.project_workspace,
            &route.project_model,
            &settings.models.front,
            &settings.models.command,
        ] {
            ensure!(
                !value.trim().is_empty(),
                "Toryo route and model fields must be nonempty"
            );
        }
        if let Some(directory) = &mut route.management_directory {
            ensure!(cfg!(windows), "Native Toryo requires Windows");
            ensure!(
                !directory.as_os_str().is_empty()
                    && [&route.distro, &route.user, &route.bridge, &route.socket]
                        .iter()
                        .all(|field| field.is_empty()),
                "Specify the native Toryo management directory without WSL fields"
            );
            *directory = home.join(&*directory);
        } else {
            ensure!(
                !route.distro.trim().is_empty()
                    && !route.user.trim().is_empty()
                    && route.bridge.starts_with('/')
                    && route.socket.starts_with('/'),
                "Specify a WSL distro, user and absolute bridge and socket paths"
            );
        }
        if let Some(test) = &route.test {
            ensure!(
                route.writable,
                "Project tests require a writable Toryo workspace"
            );
            ensure!(
                test.argv.first().is_some_and(|arg| !arg.trim().is_empty())
                    && test.argv.iter().all(|arg| !arg.contains('\0'))
                    && test.timeout > 0,
                "Project tests need a nonempty argv and a positive timeout in milliseconds"
            );
        }
        if route.owner_key_file == Path::new("-") {
            let mut line = String::new();
            io::stdin()
                .read_line(&mut line)
                .context("Read Toryo owner key from stdin")?;
            let key = line.trim_start_matches('\u{feff}').trim();
            ensure!(!key.is_empty(), "Empty Toryo owner key on stdin");
            route.stdin_owner_key = Some(key.to_owned());
        } else {
            route.owner_key_file = home.join(&route.owner_key_file);
        }
        if let Some(path) = &mut route.project_skills {
            *path = home.join(&*path);
        }
        let mut names = std::collections::HashSet::new();
        for job in &settings.recurring {
            ensure!(
                !job.name.trim().is_empty()
                    && !job.text.trim().is_empty()
                    && (1..=i64::from(u32::MAX)).contains(&job.interval_seconds)
                    && names.insert(&job.name),
                "Recurring jobs need distinct names, text, and a positive interval"
            );
        }
        Ok(settings)
    }
}

pub fn home_from_args() -> Result<PathBuf> {
    let mut args = env::args_os().skip(2);
    match (args.next(), args.next(), args.next()) {
        (None, None, None) => {
            let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            let user_home =
                PathBuf::from(env::var_os(variable).context("Cannot locate the home directory")?);
            default_home(&user_home)
        }
        (Some(flag), Some(path), None) if flag == "--home" => Ok(PathBuf::from(path)),
        _ => bail!("usage: fuzukue-server serve [--home <directory>]"),
    }
}

fn default_home(user_home: &Path) -> Result<PathBuf> {
    let home = user_home.join(".fuzukue-server");
    match fs::symlink_metadata(&home) {
        Ok(_) => return Ok(home),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("Inspect {}", home.display())),
    }

    let legacy_home = user_home.join(".tebunko");
    match fs::metadata(&legacy_home) {
        Ok(metadata) if metadata.is_dir() => Ok(legacy_home),
        Ok(_) => Ok(home),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(home),
        Err(error) => Err(error).with_context(|| format!("Inspect {}", legacy_home.display())),
    }
}

fn read_optional(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
    }
}

pub fn role_instructions(home: &Path, role: &str, default: &str) -> Result<String> {
    Ok([
        default.to_owned(),
        read_optional(&home.join("AGENTS.md"))?,
        read_optional(&home.join(role).join("AGENTS.md"))?,
    ]
    .into_iter()
    .filter(|text| !text.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n"))
}

pub fn skills(home: &Path, project: Option<&Path>) -> Result<BTreeMap<String, PathBuf>> {
    let mut found = BTreeMap::new();
    for directory in [Some(home.join("skills")), project.map(Path::to_owned)]
        .into_iter()
        .flatten()
    {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("List {}", directory.display()))
            }
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() && entry.path().join("SKILL.md").is_file() {
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Non-Unicode skill name"))?;
                found.insert(name, entry.path());
            }
        }
    }
    Ok(found)
}

#[derive(Serialize)]
pub struct Skill {
    name: String,
    target_os: String,
    files: BTreeMap<String, SkillFile>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum SkillFile {
    Text(String),
    Base64(String),
}

impl Skill {
    pub fn read(name: &str, directory: &Path) -> Result<Self> {
        let mut files = BTreeMap::new();
        let mut total = 0;
        snapshot_files(directory, "", &mut files, &mut total)?;
        let Some(SkillFile::Text(main)) = files.get("SKILL.md") else {
            bail!("Skill {name} has no UTF-8 SKILL.md");
        };
        let target_os = main
            .strip_prefix("---")
            .and_then(|body| {
                body.lines()
                    .take_while(|line| line.trim() != "---")
                    .find_map(|line| line.strip_prefix("target_os:"))
            })
            .map(|value| value.trim().trim_matches(['\'', '"']))
            .filter(|value| !value.is_empty())
            .unwrap_or("any")
            .to_owned();
        Ok(Self {
            name: name.to_owned(),
            target_os,
            files,
        })
    }
}

fn snapshot_files(
    directory: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, SkillFile>,
    total: &mut usize,
) -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    const MAX_SKILL_BYTES: usize = 512 * 1024;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Non-Unicode skill file name"))?;
        let path = format!("{prefix}{name}");
        let kind = entry.file_type()?;
        if kind.is_dir() {
            snapshot_files(&entry.path(), &format!("{path}/"), files, total)?;
        } else if kind.is_file() {
            let left = MAX_SKILL_BYTES - *total;
            use io::{Read, Take};
            let input = fs::File::open(entry.path())?;
            let mut limited: Take<fs::File> = input.take((left + 1) as u64);
            let mut bytes = Vec::new();
            limited.read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= left,
                "Skill snapshot exceeds {MAX_SKILL_BYTES} bytes"
            );
            *total += bytes.len();
            let content = match String::from_utf8(bytes) {
                Ok(text) => SkillFile::Text(text),
                Err(error) => SkillFile::Base64(STANDARD.encode(error.into_bytes())),
            };
            files.insert(path, content);
        } else {
            bail!("Unsupported skill entry {path}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_home_reuses_existing_legacy_directory_in_place() -> Result<()> {
        let user = tempfile::tempdir()?;
        let legacy = user.path().join(".tebunko");
        let renamed = user.path().join(".fuzukue-server");
        fs::create_dir(&legacy)?;
        fs::write(legacy.join("config.toml"), "port = 7878\n")?;

        assert_eq!(default_home(user.path())?, legacy);
        assert_eq!(
            fs::read_to_string(legacy.join("config.toml"))?,
            "port = 7878\n"
        );
        assert!(!renamed.exists());
        Ok(())
    }

    #[test]
    fn default_home_prefers_renamed_directory() -> Result<()> {
        let user = tempfile::tempdir()?;
        let renamed = user.path().join(".fuzukue-server");

        assert_eq!(default_home(user.path())?, renamed);
        assert!(!renamed.exists());

        fs::create_dir(&renamed)?;
        fs::create_dir(user.path().join(".tebunko"))?;
        assert_eq!(default_home(user.path())?, renamed);
        Ok(())
    }
}
