//! Public root names plus slash-separated components on every client, including
//! Windows. These names never go through the client's filesystem resolver.
use super::{paths, Choice, Folder, Outcome, Purpose, Servers};
use anyhow::{bail, ensure, Context as _, Result};
use fuzukue_v3::{Entry, Reply, Request};

fn component(s: &str) -> bool {
    !s.trim().is_empty()
        && !matches!(s, "." | "..")
        && !s.contains(['/', '\\', ':'])
        && !s.chars().any(char::is_control)
}

pub(super) fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}/{name}")
    }
}

fn resolve(roots: &[String], address: &str, name: Option<&str>) -> Result<String> {
    let address = address.strip_suffix('/').unwrap_or(address);
    let path = match name {
        Some(name) => join(address, name),
        None if address.is_empty() => return Ok(String::new()),
        None => address.to_owned(),
    };
    ensure!(path.split('/').all(component), tr!("v3-server-path"));
    let root = path.split('/').next().unwrap_or_default();
    ensure!(roots.iter().any(|r| r == root), tr!("v3-choose-folder"));
    Ok(path)
}

fn allowed(purpose: Purpose, name: &str, all: bool) -> bool {
    // The server's manuscript keys always end in lowercase .yu.
    match purpose.filter() {
        Some("yu") => name.ends_with(".yu"),
        filter => paths::matches(name, filter, all),
    }
}

pub(super) fn submit(
    servers: &Servers,
    roots: &[String],
    purpose: Purpose,
    all: bool,
    address: &str,
    name: Option<&str>,
) -> Result<Outcome> {
    let server = servers.current;
    let mut remote = servers.endpoint(server)?.connection();
    let mut path = resolve(
        roots,
        address,
        name.filter(|s| !purpose.selects_directory() || !s.is_empty()),
    )?;
    if purpose.selects_directory() && name.is_some() {
        ensure!(!path.is_empty(), tr!("v3-choose-folder"));
        ensure!(
            matches!(
                remote.call(Request::Browse { path: path.clone() })?,
                Reply::Entries { .. }
            ),
            tr!("v3-folder-error")
        );
        return Ok(Outcome::File(Choice::Server {
            server,
            path,
            base: None,
        }));
    }
    if path.is_empty() {
        let Reply::Roots { roots } = remote.call(Request::Roots)? else {
            bail!(tr!("v3-folders-error"))
        };
        let entries = roots
            .into_iter()
            .filter(|name| component(name))
            .map(|name| Entry { name, folder: true })
            .collect();
        return Ok(Outcome::Listing(Folder::Server(path), entries));
    }
    if name.is_some() {
        if let Some((parent, leaf)) = path.rsplit_once('/') {
            // The name may also be a typed subfolder. Check its parent rather
            // than treating a failed file operation as a navigation request.
            let Reply::Entries { entries } = remote.call(Request::Browse {
                path: parent.to_owned(),
            })?
            else {
                bail!(tr!("v3-folder-error"))
            };
            let target = entries.iter().find(|e| e.name == leaf);
            if matches!(purpose, Purpose::FolderCopy) {
                ensure!(target.is_none(), tr!("v3-copy-exists"));
                return Ok(Outcome::File(Choice::Server {
                    server,
                    path,
                    base: None,
                }));
            }
            if !target.is_some_and(|e| e.folder) {
                if let Some(ext) = purpose.extension() {
                    ensure!(!leaf.ends_with(['.', ' ']), tr!("v3-check-extension"));
                    if std::path::Path::new(leaf).extension().is_none() {
                        path.push('.');
                        path.push_str(ext);
                    }
                } else {
                    target.context(tr!("v3-not-found"))?;
                }
                ensure!(
                    purpose.filter() != Some("yu") || path.ends_with(".yu"),
                    tr!("v3-manuscript-extension")
                );
                purpose.check_name(&path)?;
                let base = if purpose.extension().is_some() {
                    let Reply::Destination { current } =
                        remote.call(Request::CheckDestination { path: path.clone() })?
                    else {
                        bail!(tr!("v3-destination-error"))
                    };
                    if matches!(purpose, Purpose::NameDraft(origin) if origin == server) {
                        ensure!(current.is_none(), tr!("v3-draft-exists"));
                    }
                    current
                } else {
                    None
                };
                return Ok(Outcome::File(Choice::Server { server, path, base }));
            }
        }
    }
    let Reply::Entries { mut entries } = remote.call(Request::Browse { path: path.clone() })?
    else {
        bail!(tr!("v3-folder-error"))
    };
    entries.retain(|e| {
        component(&e.name)
            && (e.folder
                || (!matches!(
                    purpose,
                    Purpose::Library
                        | Purpose::Project
                        | Purpose::Development
                        | Purpose::FolderCopy
                ) && allowed(purpose, &e.name, all)))
    });
    entries.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    Ok(Outcome::Listing(Folder::Server(path), entries))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use fuzukue_v3::wire::{self, Endpoint};
    use std::net::TcpListener;

    #[test]
    fn addresses_stay_inside_public_roots_on_both_platforms() -> Result<()> {
        let roots = vec!["原稿".into(), "研究".into()];
        let top = Folder::Server(String::new());
        assert_eq!(top.parent(), None);
        let root = top.child("研究");
        assert_eq!(root.parent().as_ref(), Some(&top));
        assert_eq!(root.child("2026").address(), "研究/2026");
        assert_eq!(root.child("2026").parent().as_ref(), Some(&root));
        assert_eq!(
            resolve(&roots, "研究/", Some("2026/図 1.tex"))?,
            "研究/2026/図 1.tex"
        );
        assert_eq!(resolve(&roots, "", Some("原稿/a.yu"))?, "原稿/a.yu");
        for path in [
            "別名/a.yu",
            "原稿/../研究/b",
            "原稿/./b",
            "/etc",
            r"原稿\a",
            "C:/a",
            "原稿//b",
            "原稿/a\nb",
        ] {
            assert!(resolve(&roots, path, None).is_err(), "{path}");
        }
        for name in ["", "..", "C:/private.yu", "/tmp/文", r"\a\b"] {
            assert!(resolve(&roots, "原稿", Some(name)).is_err(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn roots_nested_manuscript_and_confirmed_server_destination() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = Endpoint::new(listener.local_addr()?, None)?;
        let servers = Servers {
            current: 1,
            items: vec![
                ("手元".into(), Endpoint::new("127.0.0.1:0".parse()?, None)?),
                ("研究".into(), endpoint),
            ],
        };
        let roots = vec!["原稿".to_owned(), "資料".to_owned()];
        let labels = roots.clone();
        let thread = std::thread::spawn(move || -> Result<()> {
            let accept = || -> Result<wire::Pipe> { Ok(Box::new(listener.accept()?.0)) };
            let mut conn = accept()?;
            assert!(matches!(wire::read(&mut conn)?, Request::Roots));
            wire::write(&mut conn, &Reply::Roots { roots: labels })?;
            let browse = || -> Result<_> {
                let mut c = accept()?;
                let Request::Browse { path } = wire::read(&mut c)? else {
                    bail!("expected browse")
                };
                assert_eq!(path, "資料/図");
                let entries = [
                    ("a.yu", false),
                    ("a.pdf", false),
                    ("b.txt", false),
                    ("子", true),
                ]
                .into_iter()
                .map(|(name, folder)| Entry {
                    name: name.into(),
                    folder,
                })
                .collect();
                wire::write(&mut c, &Reply::Entries { entries })?;
                Ok(c)
            };
            drop(browse()?);
            drop(browse()?);
            for stale in [true, false] {
                let mut write = browse()?;
                let Request::CheckDestination { path } = wire::read(&mut write)? else {
                    bail!("expected check")
                };
                assert_eq!(path, "資料/図/a.pdf");
                wire::write(
                    &mut write,
                    &Reply::Destination {
                        current: Some("previous".to_owned()),
                    },
                )?;
                let mut c = accept()?;
                let Request::WriteFile { path, base, bytes } = wire::read(&mut c)? else {
                    bail!("expected save")
                };
                assert_eq!(path, "資料/図/a.pdf");
                assert_eq!(base.as_deref(), Some("previous"));
                assert_eq!(STANDARD.decode(bytes)?, b"%PDF-2.0");
                let response = if stale {
                    Reply::Conflict
                } else {
                    Reply::Saved {
                        revision: "next".into(),
                    }
                };
                wire::write(&mut c, &response)?;
            }
            Ok(())
        });
        let Outcome::Listing(_, entries) =
            submit(&servers, &[], Purpose::Manuscript, false, "", None)?
        else {
            panic!()
        };
        assert_eq!(
            entries.into_iter().map(|e| e.name).collect::<Vec<_>>(),
            roots
        );
        let Outcome::Listing(_, entries) = submit(
            &servers,
            &roots,
            Purpose::Manuscript,
            false,
            "資料/図",
            None,
        )?
        else {
            panic!()
        };
        assert_eq!(
            entries.into_iter().map(|e| e.name).collect::<Vec<_>>(),
            ["子", "a.yu"]
        );
        let Outcome::File(doc) = submit(
            &servers,
            &roots,
            Purpose::Manuscript,
            false,
            "資料",
            Some("図/a.yu"),
        )?
        else {
            panic!()
        };
        assert_eq!(doc.name()?, "a.yu");
        assert!(!doc.exists());
        for stale in [true, false] {
            let Outcome::File(file) = submit(
                &servers,
                &roots,
                Purpose::Save("pdf"),
                false,
                "資料/図",
                Some("a"),
            )?
            else {
                panic!()
            };
            assert!(file.exists());
            assert_eq!(file.name()?, "a.pdf");
            let mut switched = servers.clone();
            switched.current = 0;
            let result = file.save(&switched, b"%PDF-2.0");
            if stale {
                assert!(result.unwrap_err().to_string().contains("変更"))
            } else {
                result?
            }
        }
        thread.join().unwrap()
    }
}
