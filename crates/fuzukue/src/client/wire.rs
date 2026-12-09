use std::{net::SocketAddr, time::Duration};

use anyhow::{bail, Context, Result};
use fuzukue_server_protocol::{
    negotiation::{self, Hello, HelloAck},
    Request, Response,
};
use smol::{
    future::race,
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpStream,
    Timer,
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) struct Connection {
    stream: BufReader<TcpStream>,
    peer: Option<HelloAck>,
}

impl Connection {
    pub(crate) async fn open(address: SocketAddr, request: &Request) -> Result<Self> {
        let mut connection = Self::connect(address).await?;
        connection.send(request).await?;
        Ok(connection)
    }

    pub(crate) async fn connect(address: SocketAddr) -> Result<Self> {
        let stream = bounded(TcpStream::connect(address))
            .await?
            .with_context(|| format!("Connecting to {address}"))?;
        let mut connection = Self {
            stream: BufReader::new(stream),
            peer: None,
        };
        let offer = Hello::local(&[
            negotiation::DOCUMENT_EVENTS,
            negotiation::DURABLE_REPLAY,
            negotiation::CONVERSATION_MODEL_CHOICES,
            negotiation::CONVERSATION_MODEL_SETTINGS,
            negotiation::ROLE_MODEL_SETTINGS,
            negotiation::REGENERATE_REPLY,
            negotiation::CONVERSATION_ALERTS,
            negotiation::CHAT_TITLE_UPDATES,
            negotiation::THREAD_HISTORY_PAGES,
            negotiation::CLIENT_PUSH_UPDATE,
            negotiation::MANAGED_UPDATE,
        ]);
        match connection
            .exchange(&Request::Hello {
                offer: offer.clone(),
            })
            .await?
        {
            Response::HelloAck { ack } if offer.accepts(&ack) => connection.peer = Some(ack),
            // Version 1 responds to unknown operations and keeps the connection open.
            Response::Error { code, .. } if code == "invalid_request" => {}
            Response::Error { code, message } => bail!("{code}: {message}"),
            _ => bail!("Invalid fuzukue-server handshake"),
        }
        Ok(connection)
    }

    pub(crate) fn supports(&self, capability: &str) -> Option<bool> {
        self.peer.as_ref().map(|ack| ack.supports(capability))
    }

    pub(crate) async fn exchange(&mut self, request: &Request) -> Result<Response> {
        self.send(request).await?;
        bounded(self.receive()).await?
    }

    pub(crate) async fn bounded_receive(&mut self) -> Result<Response> {
        bounded(self.receive()).await?
    }

    pub(crate) async fn send(&mut self, request: &Request) -> Result<()> {
        let legacy = self
            .peer
            .as_ref()
            .filter(|ack| !ack.supports(negotiation::DOCUMENT_EVENTS))
            .and_then(|_| match request {
                Request::GetThreadWithDocumentEvents { thread_id } => Some(Request::GetThread {
                    thread_id: thread_id.clone(),
                }),
                Request::SubscribeEditorTabWithDocumentEvents {
                    tab,
                    thread_id,
                    after,
                } => Some(Request::SubscribeEditorTab {
                    tab: tab.clone(),
                    thread_id: thread_id.clone(),
                    after: *after,
                }),
                _ => None,
            });
        let mut line = serde_json::to_vec(legacy.as_ref().unwrap_or(request))?;
        line.push(b'\n');
        bounded(self.stream.get_mut().write_all(&line)).await??;
        Ok(())
    }

    pub(crate) async fn receive(&mut self) -> Result<Response> {
        let mut line = String::new();
        if self.stream.read_line(&mut line).await? == 0 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use smol::net::TcpListener;

    #[test]
    fn previous_server_accepts_the_real_client_after_hello_probe() {
        smol::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let old_server = async {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                let probe: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(probe["op"], "hello");
                socket.get_mut().write_all(
                    b"{\"type\":\"error\",\"code\":\"invalid_request\",\"message\":\"Invalid protocol request\"}\n",
                ).await.unwrap();
                line.clear();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(line, "{\"op\":\"list_threads\"}\n");
                socket
                    .get_mut()
                    .write_all(b"{\"type\":\"threads\",\"threads\":[]}\n")
                    .await
                    .unwrap();
            };
            let new_client = async {
                let mut connection = Connection::open(address, &Request::ListThreads)
                    .await
                    .unwrap();
                assert!(connection.supports(negotiation::DURABLE_REPLAY).is_none());
                assert!(matches!(
                    connection.bounded_receive().await.unwrap(),
                    Response::Threads { threads } if threads.is_empty()
                ));
            };
            bounded(smol::future::zip(old_server, new_client))
                .await
                .unwrap();
        });
    }
}
