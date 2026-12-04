//! Approval exceptions for inspecting file attachments from a conversation.
use std::io::BufReader;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::hub::Hub;

pub(crate) async fn claude_input(hub: &Hub, session: &str, cwd: &Path, tool: &str, input: &Value) -> Option<Value> {
    let requested = match tool {
        "Read" => input["file_path"].as_str().filter(|path| !path.is_empty())
            .map(|path| vec![cwd.join(path)]),
        // Claude's Bash can retain its working directory from a previous call.
        "Bash" => input["command"].as_str().and_then(|command| inspection_paths(command, None, false)),
        _ => None,
    }?;
    let paths = attached_images(hub, session, requested).await?;
    let mut input = input.clone();
    if tool == "Read" {
        // The backend opens the same absolute path even if its cwd changes.
        input["file_path"] = Value::String(paths.first()?.to_str()?.into());
    }
    Some(input)
}

pub(crate) async fn codex(hub: &Hub, session: &str, params: &Value) -> bool {
    if !params["networkApprovalContext"].is_null() || !params["additionalPermissions"].is_null() {
        return false;
    }
    let cwd = params["cwd"].as_str().map(Path::new).filter(|path| path.is_absolute());
    let Some(paths) = params["command"].as_str().and_then(|command| inspection_paths(command, cwd, true))
        else { return false };
    attached_images(hub, session, paths).await.is_some()
}

async fn attached_images(hub: &Hub, session: &str, requested: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
    let (project, state, registered) = hub.thread_inbox_context(session)?;
    if registered.is_empty() {
        return None;
    }
    tokio::task::spawn_blocking(move || {
        let (project, state) = (project.canonicalize().ok()?, state.canonicalize().ok()?);
        // Starting at canonical roots, the inbox lookup checks every component
        // and rejects stored symlinks. Only resolve links on the requested side.
        let attachments: Vec<_> = registered.iter()
            .filter_map(|key| crate::inbox::attachment(&project, &state, key).ok())
            .collect();
        requested.into_iter().map(|path| {
            path.canonicalize().ok().filter(|path| attachments.contains(path) && is_image(path))
        }).collect()
    }).await.ok().flatten()
}

fn is_image(path: &Path) -> bool {
    use crate::mcp::workspace_read::open_regular_source;
    // A decoder checks the image headers without allocating the pixel buffer.
    open_regular_source(path).ok().and_then(|file|
        image::ImageReader::new(BufReader::new(file)).with_guessed_format().ok()?.into_dimensions().ok()
    ).is_some_and(|(width, height)| width != 0 && height != 0)
}

fn inspection_paths(command: &str, cwd: Option<&Path>, codex: bool) -> Option<Vec<PathBuf>> {
    let words = literal_words(command)?;
    // Codex serializes the shell argv with shlex_join. Check the script itself
    // as a second command line, with no extra arguments or nested wrappers.
    let words = match words.as_slice() {
        [shell, mode, script] if codex
            && matches!(shell.as_str(), "bash" | "zsh" | "sh"
                | "/bin/bash" | "/bin/zsh" | "/bin/sh" | "/usr/bin/bash" | "/usr/bin/zsh" | "/usr/bin/sh")
            && matches!(mode.as_str(), "-c" | "-lc") => literal_words(script)?,
        _ => words,
    };

    let (program, args) = words.split_first()?;
    let (kind, flags): (&str, &[&str]) = match program.as_str() {
        "file" | "/usr/bin/file" | "/bin/file" =>
            ("file", &["-b", "--brief", "-h", "--no-dereference", "-L", "--dereference",
                "-i", "--mime", "--mime-type", "--mime-encoding"]),
        "identify" | "/usr/bin/identify" | "/bin/identify" =>
            ("identify", &["-ping", "+ping", "-quiet", "-verbose"]),
        "stat" | "/usr/bin/stat" | "/bin/stat" =>
            ("stat", &["-L", "--dereference", "-t", "--terse"]),
        _ => return None,
    };
    let args = &args[args.iter().take_while(|arg| flags.contains(&arg.as_str())).count()..];
    let operands = match args {
        [separator, operands @ ..] if separator == "--" => operands,
        _ => args,
    };
    if operands.is_empty() {
        return None;
    }
    operands.iter().map(|arg| {
        // ImageMagick recognizes filename patterns and coder prefixes itself.
        if arg.is_empty() || arg.starts_with('-')
            || kind == "identify" && (arg.starts_with(['@', '+']) || arg.contains([':', '%', '[', ']', '*', '?', '{', '}', '\\']))
        {
            return None;
        }
        let path = Path::new(arg);
        if path.is_absolute() { Some(path.to_owned()) } else { Some(cwd?.join(path)) }
    }).collect()
}

fn literal_words(command: &str) -> Option<Vec<String>> {
    // shlex separates words. This check rules out shell syntax that shlex
    // would otherwise return as ordinary text, including unquoted expansions.
    let mut quote = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if c.is_control() && c != '\t' {
            return None;
        }
        match (quote, c) {
            (Some(open), close) if open == close => quote = None,
            (Some('\''), _) => {}
            (Some('"'), '$' | '`') => return None,
            (_, '\\') => {
                if chars.next()?.is_control() {
                    return None;
                }
            }
            (Some('"'), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, ' ' | '\t' | '/' | '.' | '_' | '-' | '+') => {}
            (None, c) if c.is_alphanumeric() => {}
            _ => return None,
        }
    }
    shlex::split(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn inspection_requires_one_literal_read_only_command() {
        let cwd = Path::new("/inbox");
        let image = "'/inbox/a b.png'";
        for command in [
            format!("file -b --mime-type -- {image}"),
            format!("identify -ping {image}"),
            format!("stat -L -- {image} /inbox/second.png"),
            "file -- 'a b.png'".into(),
            "file '/inbox/pipe|name.png'".into(),
        ] {
            assert!(inspection_paths(&command, Some(cwd), true).is_some(), "{command}");
            for shell in ["/bin/bash", "/usr/bin/zsh", "/bin/sh"] {
                for mode in ["-c", "-lc"] {
                    let wrapped = shlex::try_join([shell, mode, &command]).unwrap();
                    assert_eq!(inspection_paths(&wrapped, Some(cwd), true),
                        inspection_paths(&command, Some(cwd), true), "{wrapped}");
                }
            }
        }
        for command in [
            format!("file {image} | stat /inbox/a.png"),
            format!("file {image} && stat /inbox/a.png"),
            format!("file {image} || stat /inbox/a.png"),
            format!("file {image}; stat /inbox/a.png"),
            format!("file {image}\nstat /inbox/a.png"),
            format!("file {image} >/inbox/output"),
            format!("file {image} </inbox/input"),
            format!("file {image} &"),
            format!("file {image} $(echo /inbox/a.png)"),
            format!("file {image} \"$(echo /inbox/a.png)\""),
            format!("file {image} <(echo /inbox/a.png)"),
            format!("file {image} `pwd`"),
            format!("file {image} # comment"),
            format!("file {image} /inbox/*.png"),
            format!("MAGIC=/inbox/a.png file {image}"),
            format!("file -C {image}"),
            format!("file -f {image}"),
            format!("file {image} -C"),
            format!("identify -write {image} {image}"),
            format!("identify {image} +write"),
            "identify '/inbox/a.png[1]'".into(),
            "stat --printf '%n' /inbox/a.png".into(),
            "file --".into(),
            format!("./bash -lc 'file {image}'"),
            "/bin/bash -lc 'file /inbox/a.png' extra".into(),
            "/bin/bash -lc '/bin/sh -c \"file /inbox/a.png\"'".into(),
        ] {
            assert!(inspection_paths(&command, Some(cwd), true).is_none(), "{command}");
            let wrapped = shlex::try_join(["/bin/bash", "-lc", &command]).unwrap();
            assert!(inspection_paths(&wrapped, Some(cwd), true).is_none(), "{wrapped}");
        }
        assert!(inspection_paths("file -- image.png", None, false).is_none());
    }

    #[tokio::test]
    async fn only_regular_images_registered_to_the_owning_thread_qualify() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let hub = Hub::with_timeline(state.path());
        hub.init_approval_queue("fixture".into(), state.path())?;
        hub.load_threads(project.path(), state.path());
        let owner = hub.edit_threads(|threads| threads.create(None))?;
        let other = hub.edit_threads(|threads| threads.create(None))?;
        let relative = "inbox/2026-12-01";
        let inbox = state.path().join(relative);
        fs::create_dir_all(&inbox)?;
        let image = inbox.join("image.dat");
        let outside = project.path().join("outside.png");
        image::DynamicImage::new_rgba8(1, 1).save_with_format(&image, image::ImageFormat::Png)?;
        fs::copy(&image, &outside)?;
        fs::copy(&image, inbox.join("unattached.png"))?;
        let legacy = project.path().join(relative).join("legacy.png");
        fs::create_dir_all(legacy.parent().unwrap())?;
        fs::copy(&image, &legacy)?;
        fs::write(inbox.join("text.png"), "synthetic text")?;
        fs::write(inbox.join("signature.png"), b"\x89PNG\r\n\x1a\n")?;
        fs::create_dir(inbox.join("directory.png"))?;
        let alias = project.path().join("alias.png");
        std::os::unix::fs::symlink(&image, &alias)?;
        std::os::unix::fs::symlink(&outside, inbox.join("escape.png"))?;
        std::os::unix::fs::symlink(&image, inbox.join("stored-alias.png"))?;
        let post = |session: &str, files: &[&str]| hub.publish(fuzukue_proto::ServerEvent::UserPrompt {
            session: session.into(), item: format!("user:attachment:{session}"),
            text: String::new(), paths: files.iter().map(|name| format!("{relative}/{name}")).collect(),
            to_worker: false,
        });
        post(&owner, &["image.dat", "legacy.png", "text.png", "signature.png", "directory.png", "escape.png"]);
        post(&other, &["stored-alias.png"]);

        let read = |session: String, path: PathBuf| {
            let hub = &hub;
            let project = project.path();
            async move { claude_input(hub, &session, project, "Read", &json!({"file_path": path})).await }
        };
        assert!(read(owner.clone(), image.clone()).await.is_some());
        let through_alias = read(owner.clone(), alias).await.unwrap();
        assert_eq!(through_alias["file_path"], json!(image.canonicalize()?));
        assert!(read(other.clone(), image.clone()).await.is_none());
        assert!(read(other, inbox.join("stored-alias.png")).await.is_none());
        for path in [outside, inbox.join("unattached.png"), inbox.join("text.png"),
            inbox.join("signature.png"), inbox.join("directory.png"), inbox.join("escape.png"),
            inbox.join("../../..").join(project.path().file_name().unwrap()).join("outside.png"),
        ] {
            assert!(read(owner.clone(), path).await.is_none());
        }

        let request = |command: String| json!({"command": command, "cwd": inbox});
        assert!(codex(&hub, &owner, &request("file -- image.dat".into())).await);
        let both = format!("stat -- image.dat {}", shlex::try_quote(legacy.to_str().unwrap())?);
        assert!(codex(&hub, &owner, &request(both)).await);
        for command in ["file image.dat unattached.png", "file image.dat text.png", "stat image.dat missing.png"] {
            assert!(!codex(&hub, &owner, &request(command.into())).await, "{command}");
        }
        let mut request = request("file image.dat".into());
        for field in ["networkApprovalContext", "additionalPermissions"] {
            request[field] = json!({});
            assert!(!codex(&hub, &owner, &request).await, "{field}");
            request[field] = Value::Null;
        }
        Ok(())
    }
}
