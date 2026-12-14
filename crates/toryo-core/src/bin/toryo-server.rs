#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--build-id") {
        println!("{}", fuzukue_server_protocol::update::BUILD_ID);
        return Ok(());
    }
    #[cfg(unix)]
    if args.peek().is_some_and(|arg| arg == "--bridge") {
        args.next();
        let socket = args.next().ok_or("usage: toryo-server --bridge <socket>")?;
        if args.next().is_some() {
            return Err("usage: toryo-server --bridge <socket>".into());
        }
        return Ok(bridge(&socket)?);
    }
    let _update_lease = fuzukue_server_protocol::update::runtime_lease()?;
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
    let (Some(management), Some(actor)) = (management, actor) else {
        let mut usage = String::from("usage: toryo-server <management-directory> <actor-id> [--agent-owner --owner-key-file <path>] [--models-file <path>]");
        if cfg!(windows) {
            usage.push_str(" [--windows-test-runner elevated|unelevated|appcontainer]");
        }
        return Err(usage.into());
    };
    let mut owner_flag = false;
    let mut owner_file = None;
    let mut models_file = None;
    let mut windows_test_runner = None;
    while let Some(flag) = args.next() {
        if flag == "--agent-owner" && !owner_flag {
            owner_flag = true;
        } else if flag == "--owner-key-file" && owner_file.is_none() {
            owner_file = Some(PathBuf::from(args.next().ok_or("missing owner key file")?));
        } else if flag == "--models-file" && models_file.is_none() {
            models_file = Some(PathBuf::from(args.next().ok_or("missing models file")?));
        } else if cfg!(windows) && flag == "--windows-test-runner" && windows_test_runner.is_none() {
            use toryo_core::WindowsTestRunner;
            let value = args.next().and_then(|value| value.into_string().ok());
            windows_test_runner = Some(match value.as_deref() {
                Some("elevated") => WindowsTestRunner::Elevated,
                Some("unelevated") => WindowsTestRunner::Unelevated,
                Some("appcontainer") => WindowsTestRunner::AppContainer,
                _ => return Err("--windows-test-runner requires elevated, unelevated, or appcontainer".into()),
            });
        } else {
            return Err("unknown or repeated toryo-server option".into());
        }
    }
    if owner_flag && owner_file.is_none() {
        return Err("--agent-owner requires --owner-key-file".into());
    }
    if !owner_flag && owner_file.is_some() {
        return Err("--owner-key-file requires --agent-owner".into());
    }
    #[cfg(target_os = "linux")]
    if owner_file.is_some() {
        // Keep the in-memory credential out of reach of same-user workers.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0 as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong) } == -1 {
            return Err(io::Error::last_os_error().into());
        }
    }
    if actor.is_empty() {
        return Err("actor ID must be nonempty".into());
    }
    let models = if let Some(path) = models_file {
        let source = std::fs::read_to_string(path)?;
        let models: toryo_core::AgentModels = toml::from_str(&source)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid models file"))?;
        models.validate()?;
        Some(models)
    } else {
        None
    };
    #[cfg(windows)]
    let core = ToryoCore::open_with_windows_test_runner(
        &management,
        windows_test_runner.unwrap_or_default(),
    );
    #[cfg(not(windows))]
    let core = ToryoCore::open(&management);
    let core = core.map_err(|error| {
        io::Error::other(format!(
            "cannot open management directory {}: {error}",
            management.display()
        ))
    })?;
    if let Some(models) = models {
        core.configure_agent_models(models)?;
    }
    let mut server = LocalServer::bind(core.clone(), ActorId(actor))?;
    #[cfg(unix)]
    if let Some(path) = owner_file {
        use std::os::unix::fs::OpenOptionsExt;
        let key = server.enable_agent_access()?;
        let mut file = std::fs::OpenOptions::new()
            .write(true).create_new(true).mode(0o600).open(path)?;
        writeln!(file, "{key}")?;
        file.sync_all()?;
    }
    #[cfg(windows)]
    if let Some(path) = owner_file {
        server.write_owner_key_file(&path)?;
    }
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    #[cfg(windows)]
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    #[cfg(unix)]
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    #[cfg(windows)]
    let endpoint_file = server.publish_endpoint(&management)?;
    let idle_file = std::env::var_os("FUZUKUE_IDLE_SHUTDOWN_FILE").map(PathBuf::from);
    let result = async {
        {
            let mut output = io::stdout().lock();
            writeln!(output, "{}", server.socket_path().display())?;
            output.flush()?;
        }
        tokio::select! {
            result = server.serve() => result,
            result = async {
                if let Some(path) = idle_file {
                    let dev = std::env::var_os("FUZUKUE_DEV_IDLE").map(PathBuf::from);
                    let hint = std::env::var_os("FUZUKUE_V2_IDLE").map(PathBuf::from);
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        if let Some(probe) = dev.as_ref().filter(|file| file.is_file()) {
                            core.report_dev_idle(probe);
                        }
                        if let Some(hint) = &hint {
                            fuzukue_server_protocol::update::report_idle(hint, || core.idle_for_update().unwrap_or(false));
                        }
                        if path.is_file() && core.shutdown_if_idle().map_err(io::Error::other)? {
                            break;
                        }
                    }
                } else {
                    std::future::pending::<()>().await;
                }
                Ok(())
            } => result,
            _ = interrupt.recv() => Ok(()),
            _ = async {
                #[cfg(unix)]
                terminate.recv().await;
                #[cfg(windows)]
                std::future::pending::<()>().await;
            } => Ok(()),
        }
    }.await;
    // Hold the management lock until endpoint discovery has been cleaned up.
    let shutdown = tokio::task::spawn_blocking({
        let core = core.clone();
        move || core.shutdown()
    }).await;
    #[cfg(windows)]
    let _ = std::fs::remove_file(endpoint_file);
    shutdown??;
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
