use anyhow::{bail, Context, Result};
use fuzukue_server_protocol::update::operator::{Request, State, MAX_FRAME};
use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

pub(super) fn run(flag: &str, args: impl IntoIterator<Item = OsString>) -> Result<()> {
    let [address]: [OsString; 1] = args
        .into_iter()
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| anyhow::anyhow!("Usage: fuzukue-client {flag} OPERATOR_ADDRESS"))?;
    let address: SocketAddr = address
        .to_string_lossy()
        .parse()
        .context("Expected an operator address such as 100.64.0.1:49965")?;
    let request = if flag == "--apply-update" {
        Request::ApplyUpdate
    } else {
        Request::UpdateStatus
    };
    let state = call(address, request)?;
    match state {
        State::Idle => println!("No remote update has been requested."),
        State::WaitingForIdle => println!("Update queued. Waiting for the server to reach a safe restart point. Check again with --update-status {address}."),
        State::Completed => println!("The update check completed and the server is running. The installation may already have been current."),
        State::Busy => bail!("Update deferred: managed processes still hold the update lease. Close the remaining managed processes and request the update again."),
        State::Failed => bail!("The update failed. Check the supervisor's remote-update.log for details."),
        State::Interrupted => bail!("The update was interrupted. Check the supervisor's remote-update.log and the installation status before retrying."),
    }
    Ok(())
}

fn call(address: SocketAddr, request: Request) -> Result<State> {
    let deadline = Duration::from_secs(4);
    let mut stream = TcpStream::connect_timeout(&address, deadline).with_context(|| {
        format!(
            "Could not reach the Dogfood operator at {address}. It may be disabled or restarting."
        )
    })?;
    stream.set_read_timeout(Some(deadline))?;
    stream.set_write_timeout(Some(deadline))?;
    let mut frame = serde_json::to_vec(&request)?;
    frame.push(b'\n');
    stream.write_all(&frame)?;
    let mut reply = Vec::new();
    BufReader::new(stream)
        .take(MAX_FRAME)
        .read_until(b'\n', &mut reply)?;
    anyhow::ensure!(reply.ends_with(b"\n"), "The Dogfood operator did not confirm the request. Check --update-status {address} after reconnecting.");
    Ok(serde_json::from_slice(&reply)?)
}
