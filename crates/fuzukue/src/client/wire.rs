use std::{net::SocketAddr, time::Duration};

use anyhow::{bail, Context, Result};
use smol::{
    future::race,
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpStream,
    Timer,
};
use fuzukue_server_protocol::{Request, Response};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) struct Connection(BufReader<TcpStream>);

impl Connection {
    pub(crate) async fn open(address: SocketAddr, request: &Request) -> Result<Self> {
        let stream = bounded(TcpStream::connect(address))
            .await?
            .with_context(|| format!("Connecting to {address}"))?;
        let mut connection = Self(BufReader::new(stream));
        connection.send(request).await?;
        Ok(connection)
    }

    pub(crate) async fn exchange(&mut self, request: &Request) -> Result<Response> {
        self.send(request).await?;
        bounded(self.receive()).await?
    }

    pub(crate) async fn bounded_receive(&mut self) -> Result<Response> {
        bounded(self.receive()).await?
    }

    pub(crate) async fn send(&mut self, request: &Request) -> Result<()> {
        let mut line = serde_json::to_vec(request)?;
        line.push(b'\n');
        bounded(self.0.get_mut().write_all(&line)).await??;
        Ok(())
    }

    pub(crate) async fn receive(&mut self) -> Result<Response> {
        let mut line = String::new();
        if self.0.read_line(&mut line).await? == 0 {
            bail!("fuzukue-server closed the connection");
        }
        serde_json::from_str(&line).context("Reading a fuzukue-server response")
    }
}

pub(crate) async fn command(address: SocketAddr, request: &Request) -> Result<Response> {
    let mut connection = Connection::open(address, request).await?;
    connection.bounded_receive().await
}

async fn bounded<T>(future: impl std::future::Future<Output = T>) -> Result<T> {
    race(async { Ok(future.await) }, async {
        Timer::after(COMMAND_TIMEOUT).await;
        bail!("fuzukue-server did not respond in time")
    })
    .await
}
