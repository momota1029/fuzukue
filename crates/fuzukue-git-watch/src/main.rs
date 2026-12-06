mod mcp;
mod push;
mod store;
mod watch;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_server_protocol::{Request, Response};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::{interval, timeout, MissedTickBehavior},
};

use crate::store::{Delivery, Store};

const USAGE: &str =
    "Usage: fuzukue-git-watch run --state DIR (--port PORT | --address IP:PORT) | fuzukue-git-watch mcp --state DIR";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next().context(USAGE)?;
    if action == "--help" || action == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    ensure!(args.next().is_some_and(|flag| flag == "--state"), "{USAGE}");
    let root = std::path::absolute(PathBuf::from(args.next().context(USAGE)?))?;
    if action == "mcp" && args.next().is_none() {
        return mcp::serve(root).await;
    }
    if action == "run" {
        let flag = args.next().context(USAGE)?;
        let value = args.next().context(USAGE)?.into_string().map_err(|_| anyhow::anyhow!(USAGE))?;
        let address: std::net::SocketAddr = if flag == "--port" {
            (std::net::Ipv4Addr::LOCALHOST, value.parse::<u16>().context(USAGE)?).into()
        } else if flag == "--address" {
            value.parse().context(USAGE)?
        } else {
            bail!("{USAGE}");
        };
        ensure!(address.port() != 0 && args.next().is_none(), "{USAGE}");
        return run(&root, address).await;
    }
    bail!("{USAGE}")
}

async fn run(root: &Path, address: std::net::SocketAddr) -> Result<()> {
    let poll_store = Store::open(root)?;
    let delivery_store = Store::open(root)?;
    tokio::select! {
        result = poll(poll_store) => result,
        result = deliver(delivery_store, address) => result,
        result = tokio::signal::ctrl_c() => Ok(result?),
    }
}

fn now() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?)
}

async fn poll(mut store: Store) -> Result<()> {
    let mut clock = interval(Duration::from_secs(1));
    clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        clock.tick().await;
        for poll in store.due(now()?)? {
            let state = poll.state.clone();
            let result = watch::check(&poll.config, state, now()?).await;
            store.save_poll(poll, now()?, result)?;
        }
    }
}

async fn deliver(store: Store, address: std::net::SocketAddr) -> Result<()> {
    let mut clock = interval(Duration::from_secs(2));
    clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut failures = HashSet::new();
    loop {
        clock.tick().await;
        let mut blocked = HashSet::new();
        for event in store.pending()? {
            if blocked.contains(&event.watch) || !store.sendable(&event)? {
                continue;
            }
            match timeout(Duration::from_secs(3), send(address, &event)).await {
                Ok(Ok(())) => {
                    store.delivered(&event)?;
                    failures.remove(&event.watch);
                }
                other => {
                    if failures.insert(event.watch.clone()) {
                        let reason = match other {
                            Ok(Err(error)) => error.to_string(),
                            _ => "the server timed out".into(),
                        };
                        eprintln!(
                            "fuzukue-git-watch {} delivery will retry: {reason}",
                            event.watch
                        );
                    }
                    blocked.insert(event.watch);
                }
            }
        }
    }
}

async fn send(address: std::net::SocketAddr, event: &Delivery) -> Result<()> {
    let mut stream = TcpStream::connect(address).await?;
    let mut request = serde_json::to_vec(&Request::ExternalEvent {
        thread_id: event.thread.clone(),
        idempotency_key: format!("git-watch:{}", event.key),
        text: event.text.clone(),
    })?;
    request.push(b'\n');
    stream.write_all(&request).await?;
    let mut response = String::new();
    BufReader::new(stream).read_line(&mut response).await?;
    match serde_json::from_str(&response)? {
        Response::ExternalEventAccepted { thread_id } if thread_id == event.thread => Ok(()),
        Response::Error { code, .. } => bail!("the server returned {code}"),
        _ => bail!("unexpected response from fuzukue-server"),
    }
}
