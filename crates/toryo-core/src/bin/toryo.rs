#[cfg(any(target_os = "macos", all(test, unix)))]
#[path = "toryo/dev_setup.rs"]
mod dev_setup;

#[cfg(any(unix, windows))]
#[path = "toryo/status.rs"]
mod status;

#[cfg(any(unix, windows))]
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    use anyhow::{bail, Context};
    use std::io::{self, BufRead, Read};
    use toryo_core::{
        client::Endpoint,
        local::{AgentCall, Request},
    };

    #[cfg(unix)]
    const ENDPOINT: &str = "<socket>";
    #[cfg(windows)]
    const ENDPOINT: &str = "<management-directory|pipe>";

    let usage = format!("usage: toryo preflight <directory> | toryo {ENDPOINT} <owner-key-file|-> <owner|agent>\n\
        Read one JSON request from stdin. With '-', read the owner key from its first line.");
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [action, root] = args.as_slice() {
        if action == "preflight" {
            let report = toryo_core::preflight_documents(root.as_ref())?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }
    }
    if args.first().is_some_and(|arg| arg == "--build-id") {
        println!("{}", fuzukue_server_protocol::update::BUILD_ID);
        return Ok(());
    }
    #[cfg(any(target_os = "macos", all(test, unix)))]
    if let [action, state, checkout, previous] = args.as_slice() {
        if action == "dev-setup" {
            return dev_setup::run(state.as_ref(), checkout.as_ref(), previous.to_str());
        }
    }
    #[cfg(any(target_os = "macos", all(test, unix)))]
    if let [action, state, workspace] = args.as_slice() {
        if action == "dev-revoke" {
            let core = toryo_core::ToryoCore::open_for_setup(std::path::Path::new(state))?;
            core.revoke_execution_approvals(&"developer".into(), &workspace.to_string_lossy().as_ref().into())?;
            core.shutdown()?;
            return Ok(());
        }
    }
    if args.first().is_some_and(|arg| arg == "cache") {
        use std::path::Path;
        use toryo_core::build_cache;
        match args.as_slice() {
            [_, action, state, workspace] if action == "worker-path" => {
                let workspace = Path::new(workspace).canonicalize()?;
                let state = Path::new(state).canonicalize()?;
                let target = build_cache::worker_root(&state, &workspace).join("target");
                #[cfg(windows)]
                let target = std::path::PathBuf::from(target.to_string_lossy().trim_start_matches(r"\\?\"));
                println!("{}", target.display());
            }
            [_, action, kind, target] if action == "maintain" && (kind == "worker" || kind == "release") => {
                build_cache::maintain(Path::new(target), kind == "release")?;
            }
            [_, action, target] if action == "clear" => build_cache::clear(Path::new(target))?,
            _ => bail!("usage: toryo cache worker-path <management-dir> <workspace> | maintain <worker|release> <target-dir> | clear <target-dir>"),
        }
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "update") {
        if args.get(1).is_some_and(|arg| arg == "serve-feed") {
            return toryo_core::update_channel::serve_feed(&args[2..]).await;
        }
        return toryo_core::update_channel::run(&args[1..]);
    }
    // The client also carries the owner credential while job processes are running.
    #[cfg(target_os = "linux")]
    if unsafe {
        libc::prctl(
            libc::PR_SET_DUMPABLE,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
        )
    } == -1
    {
        return Err(io::Error::last_os_error().into());
    }

    if args.first().is_some_and(|arg| arg == "status") {
        return status::run(&args[1..]).await;
    }
    let mut args = args.into_iter();
    let (Some(address), Some(key_path), Some(kind), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        bail!("{usage}");
    };
    if kind != "owner" && kind != "agent" {
        bail!("{usage}");
    }

    let mut stdin = io::stdin().lock();
    let key = if key_path == "-" {
        let mut key = String::new();
        stdin
            .read_line(&mut key)
            .context("cannot read owner key from stdin")?;
        key
    } else {
        std::fs::read_to_string(key_path).context("cannot read owner key file")?
    };
    let mut input = String::new();
    stdin.read_to_string(&mut input)?;
    drop(stdin);

    #[cfg(unix)]
    let endpoint = Endpoint::Unix(address.into());
    #[cfg(windows)]
    let endpoint = if address.to_string_lossy().starts_with(r"\\.\pipe\") {
        Endpoint::Windows(address.into())
    } else {
        Endpoint::windows_discover(std::path::Path::new(&address))?
    };
    // Windows PowerShell may prefix redirected stdin with a UTF-8 BOM.
    let input = input.trim_start_matches('\u{feff}');
    let key = key.trim_start_matches('\u{feff}').trim();
    let response = if kind == "agent" {
        let call: AgentCall = serde_json::from_str(input).context("invalid agent request on stdin")?;
        endpoint.agent_call(key, call).await?
    } else {
        let command: Request = serde_json::from_str(input).context("invalid owner request on stdin")?;
        endpoint.owner_call(key, command).await?
    };
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn main() {
    eprintln!("toryo requires Unix or Windows");
    std::process::exit(1);
}
