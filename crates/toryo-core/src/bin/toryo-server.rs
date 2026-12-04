#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{self, Write};
    use std::path::PathBuf;
    use tokio::signal::unix::{signal, SignalKind};
    use toryo_core::{local::LocalServer, ActorId, ToryoCore};

    let mut args = std::env::args_os().skip(1);
    let management = args.next().map(PathBuf::from);
    let actor = args.next().and_then(|arg| arg.into_string().ok());
    let (Some(management), Some(actor), None) = (management, actor, args.next()) else {
        return Err("usage: toryo-server <management-directory> <actor-id>".into());
    };
    if actor.is_empty() {
        return Err("actor ID must be nonempty".into());
    }
    let server = LocalServer::bind(ToryoCore::open(management)?, ActorId(actor))?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    {
        let mut output = io::stdout().lock();
        writeln!(output, "{}", server.socket_path().display())?;
        output.flush()?;
    }
    tokio::select! {
        result = server.serve() => result?,
        _ = interrupt.recv() => {},
        _ = terminate.recv() => {},
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() -> std::process::ExitCode {
    eprintln!("toryo-server requires Linux or macOS");
    std::process::ExitCode::FAILURE
}
