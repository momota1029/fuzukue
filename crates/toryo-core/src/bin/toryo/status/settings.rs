use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{server_home::DEFAULT_PORT, DevelopmentEnvironment};
use serde::Deserialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    port: Option<u16>,
    #[serde(flatten)]
    routes: Routes,
}

#[derive(Default, Deserialize)]
struct Routes {
    default_workspace: Option<String>,
    #[serde(default)]
    toryo: Toryo,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Toryo {
    Legacy(Route),
    Multiple(Vec<Route>),
}

impl Default for Toryo {
    fn default() -> Self {
        Self::Multiple(Vec::new())
    }
}

impl Toryo {
    fn as_slice(&self) -> &[Route] {
        match self {
            Self::Legacy(route) => std::slice::from_ref(route),
            Self::Multiple(routes) => routes,
        }
    }
}

#[derive(Deserialize)]
struct Route {
    host: String,
    name: Option<String>,
    owner_key_file: PathBuf,
}

/// Read the same endpoint files as the server, without loading models or opening the registry for writing.
pub(super) fn resolve(
    home: &Path,
    endpoints: Option<&Path>,
    port: Option<u16>,
    key_override: Option<PathBuf>,
) -> Result<(u16, PathBuf)> {
    let config_path = home.join("config.toml");
    let config: Config = match fs::read_to_string(&config_path) {
        Ok(text) => toml::from_str(&text)
            .with_context(|| format!("Read status settings from {}", config_path.display()))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Config::default(),
        Err(error) => return Err(error).with_context(|| format!("Read {}", config_path.display())),
    };
    let port = port.or(config.port).unwrap_or(DEFAULT_PORT);
    if let Some(path) = key_override {
        return Ok((port, path));
    }

    let mut routes = config.routes;
    let route_home = if let Some(path) = endpoints {
        let external: Routes = toml::from_str(
            &fs::read_to_string(path)
                .with_context(|| format!("Read Toryo endpoints from {}", path.display()))?,
        )?;
        routes.toryo = external.toryo;
        routes.default_workspace = external.default_workspace.or(routes.default_workspace);
        path.parent().unwrap_or(home)
    } else {
        home
    };

    let static_routes = routes.toryo.as_slice();
    let selected = routes
        .default_workspace
        .as_deref()
        .or_else(|| match static_routes {
            [route] => Some(route.name.as_deref().unwrap_or(&route.host)),
            _ => None,
        });
    let mut candidates: Vec<_> = static_routes
        .iter()
        .map(|route| {
            (
                route.name.as_deref().unwrap_or(&route.host).to_owned(),
                if route.owner_key_file == Path::new("-") {
                    route.owner_key_file.clone()
                } else {
                    route_home.join(&route.owner_key_file)
                },
                route.host.clone(),
            )
        })
        .collect();

    for root in [route_home, home] {
        let registry = root.join("development-environments.json");
        let entries: Vec<DevelopmentEnvironment> = match fs::read(&registry) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("Read Toryo environments from {}", registry.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Read {}", registry.display()))
            }
        };
        for entry in entries {
            if !candidates.iter().any(|(_, _, host)| host == &entry.name) {
                candidates.push((
                    entry.name.clone(),
                    root.join(entry.owner_key_file),
                    entry.name,
                ));
            }
        }
        if route_home == home {
            break;
        }
    }

    let path = match selected {
        Some(name) => candidates
            .into_iter()
            .find(|(candidate, _, _)| candidate == name)
            .map(|(_, path, _)| path),
        None if candidates.len() == 1 => candidates.pop().map(|(_, path, _)| path),
        None => None,
    }
    .context(
        "Cannot discover the default Toryo owner key. Set --owner-key-file or TORYO_OWNER_KEY_FILE",
    )?;
    ensure!(
        path != Path::new("-"),
        "The default Toryo environment reads its key from stdin. Set --owner-key-file or TORYO_OWNER_KEY_FILE"
    );
    Ok((port, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_port_and_default_key_and_accepts_overrides() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let home = fixture.path();
        fs::write(
            home.join("config.toml"),
            r#"
port = 17878
default_workspace = "chosen"
[[toryo]]
host = "other"
owner_key_file = "other-key"
[[toryo]]
host = "named-host"
name = "chosen"
owner_key_file = "chosen-key"
"#,
        )?;
        assert_eq!(
            resolve(home, None, None, None)?,
            (17878, home.join("chosen-key"))
        );
        let explicit = PathBuf::from("explicit");
        assert_eq!(
            resolve(home, None, Some(24444), Some(explicit.clone()))?,
            (24444, explicit)
        );
        Ok(())
    }

    #[test]
    fn discovers_registry_default_relative_to_external_routes() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let home = fixture.path();
        let external = home.join("external");
        fs::create_dir(&external)?;
        let routes = external.join("routes.toml");
        fs::write(&routes, "toryo = []\ndefault_workspace = 'external'\n")?;
        fs::write(
            external.join("development-environments.json"),
            serde_json::to_vec(&[DevelopmentEnvironment {
                name: "external".into(),
                connection: fuzukue_server_protocol::EnvironmentConnection::ThisPc {
                    endpoint: "/fixture".into(),
                },
                owner_key_file: "external-key".into(),
                project: "/fixture/project".into(),
                model: "fixture".into(),
            }])?,
        )?;
        assert_eq!(
            resolve(home, Some(&routes), None, None)?,
            (DEFAULT_PORT, external.join("external-key"))
        );
        Ok(())
    }
}
