#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os().skip(1);
    #[cfg(unix)]
    let mut args = args.peekable();
    #[cfg(unix)]
    if args.peek().is_some_and(|arg| arg == "--bridge") {
        args.next();
        let socket = args.next().ok_or("usage: toryo-server --bridge <socket>")?;
        if args.next().is_some() {
            return Err("usage: toryo-server --bridge <socket>".into());
        }
        return Ok(bridge(&socket)?);
    }
    serve(args)
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[tokio::main(flavor = "current_thread")]
async fn serve(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{self, Write};
    use std::path::PathBuf;
    use toryo_core::{local::LocalServer, ActorId, ToryoCore};
    let management = args.next().map(PathBuf::from);
    let actor = args.next().and_then(|arg| arg.into_string().ok());
    let owner_flag = args.next();
    let owner_file = match args.next() {
        Some(flag) if flag == "--owner-key-file" => Some(PathBuf::from(args.next().ok_or("missing owner key file")?)),
        Some(_) => return Err("expected --owner-key-file".into()),
        None => None,
    };
    let (Some(management), Some(actor), None) = (management, actor, args.next()) else {
        return Err("usage: toryo-server <management-directory> <actor-id> [--agent-owner [--owner-key-file <path>]]".into());
    };
    if owner_file.is_some() && owner_flag.is_none() {
        return Err("--owner-key-file requires --agent-owner".into());
    }
    if owner_flag
        .as_deref()
        .is_some_and(|flag| flag != "--agent-owner")
    {
        return Err("expected --agent-owner".into());
    }
    if actor.is_empty() {
        return Err("actor ID must be nonempty".into());
    }
    let core = ToryoCore::open(&management).map_err(|error| {
        io::Error::other(format!(
            "cannot open management directory {}: {error}",
            management.display()
        ))
    })?;
    let mut server = LocalServer::bind(core.clone(), ActorId(actor))?;
    let owner_key = if owner_flag.is_some() {
        Some(server.enable_agent_access()?.to_owned())
    } else {
        None
    };
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    #[cfg(windows)]
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    #[cfg(unix)]
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    {
        let mut output = io::stdout().lock();
        writeln!(output, "{}", server.socket_path().display())?;
        if let Some(key) = owner_key {
            if let Some(path) = owner_file {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
                    writeln!(file, "{key}")?;
                    file.sync_all()?;
                }
                #[cfg(not(unix))]
                {
                    let _ = path;
                    return Err("private owner key files are supported only on Unix".into());
                }
            } else {
                // Preserve the legacy pipe-based client interface.
                writeln!(output, "{key}")?;
            }
        }
        output.flush()?;
    }
    let result = tokio::select! {
        result = server.serve() => result,
        _ = interrupt.recv() => Ok(()),
        _ = async {
            #[cfg(unix)]
            terminate.recv().await;
            #[cfg(windows)]
            std::future::pending::<()>().await;
        } => Ok(()),
    };
    tokio::task::spawn_blocking(move || core.shutdown()).await??;
    result?;
    Ok(())
}

#[cfg(unix)]
fn bridge(socket: &std::ffi::OsStr) -> std::io::Result<()> {
    use std::io::{self, Read, Write};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;

    fn relay(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
        let mut buffer = [0; 8192];
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                return Ok(());
            }
            output.write_all(&buffer[..count])?;
            output.flush()?;
        }
    }

    let stream = UnixStream::connect(socket)?;
    let mut request = stream.try_clone()?;
    // Unix subscriptions use request-side EOF to release a disconnected client.
    // The process exits when stdout is done, even if stdin is still open.
    std::thread::Builder::new().spawn(move || {
        let _ = relay(io::stdin().lock(), &mut request);
        let _ = request.shutdown(Shutdown::Write);
    })?;
    // The client waits for the greeting before writing, so forward bytes
    // immediately while both directions are still open.
    relay(stream, io::stdout().lock())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn main() -> std::process::ExitCode {
    eprintln!("toryo-server requires Linux, macOS, or Windows");
    std::process::ExitCode::FAILURE
}
