#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    use anyhow::{bail, Context};
    use std::io::{self, BufRead, Read};
    use toryo_core::{
        client::Endpoint,
        local::{AgentCall, Request},
    };

    const USAGE: &str = "usage: toryo <socket> <owner-key-file|-> <owner|agent>\n\
        Read one JSON request from stdin. With '-', read the owner key from its first line.";

    let mut args = std::env::args_os().skip(1);
    let (Some(socket), Some(key_path), Some(kind), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        bail!("{USAGE}");
    };
    if kind != "owner" && kind != "agent" {
        bail!("{USAGE}");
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

    let endpoint = Endpoint::Unix(socket.into());
    let response = if kind == "agent" {
        let call: AgentCall = serde_json::from_str(&input)?;
        endpoint.agent_call(key.trim(), call).await?
    } else {
        let command: Request = serde_json::from_str(&input)?;
        endpoint.owner_call(key.trim(), command).await?
    };
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}

#[cfg(not(unix))]
fn main() {
    eprintln!("toryo requires a Unix socket");
    std::process::exit(1);
}
