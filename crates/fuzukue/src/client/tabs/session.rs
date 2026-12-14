//! A window owns one ordered tab-control connection. Subscriptions and file
//! transfers never borrow it. Only return the socket after consuming all replies.
use std::{net::SocketAddr, time::Duration};

use anyhow::Result;
use fuzukue_server_protocol::{
    negotiation, EditorTab, EditorTabTarget, Request, Response, ThreadPage,
};

use crate::{history_pages, wire::Connection};

pub(crate) struct Session {
    address: SocketAddr,
    idle: Option<Connection>,
}

fn can_page(socket: &Connection) -> bool {
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    if crate::shot::profile_legacy_history() {
        return false;
    }
    socket.supports(negotiation::THREAD_HISTORY_PAGES) == Some(true)
        && socket.supports(negotiation::DOCUMENT_EVENTS) == Some(true)
        && socket.supports(negotiation::DURABLE_REPLAY) == Some(true)
}

impl Session {
    pub(super) fn new(address: SocketAddr) -> Self {
        Self {
            address,
            idle: None,
        }
    }

    pub(super) fn for_address(self, address: SocketAddr) -> Self {
        if self.address == address {
            self
        } else {
            Self::new(address)
        }
    }

    async fn take(&mut self) -> Result<Connection> {
        match self.idle.take() {
            Some(socket) => Ok(socket),
            None => Connection::connect(self.address).await,
        }
    }

    pub(crate) fn can_create_file(&self, address: SocketAddr) -> bool {
        self.address == address && self.idle.as_ref().is_some_and(|socket| {
            socket.supports(negotiation::CREATE_FILE_PROTOCOL) == Some(true)
        })
    }

    pub(crate) fn can_read_page(&self, address: SocketAddr) -> bool {
        self.address == address && self.idle.as_ref().is_some_and(can_page)
    }

    pub(crate) async fn read_page(
        &mut self,
        id: &str,
        pending: Option<String>,
    ) -> Result<ThreadPage> {
        let mut socket = self.take().await?;
        let page = history_pages::read_page(&mut socket, id, None, pending).await?;
        self.idle = Some(socket);
        Ok(page)
    }

    // Used only for reads, monotone timestamps and writes with stable receipt IDs.
    // An idle authenticated session can expire between two clicks. Reconnect
    // immediately on a stale socket, then use the normal retry delay.
    pub(super) async fn command(&mut self, request: &Request) -> Response {
        loop {
            let reused = self.idle.is_some();
            if let Ok(mut socket) = self.take().await {
                if let Ok(response) = socket.exchange(request).await {
                    self.idle = Some(socket);
                    return response;
                }
            }
            if !reused {
                smol::Timer::after(Duration::from_millis(600)).await;
            }
        }
    }

    // Pipeline small, independent metadata reads. Keep the window bounded
    // even when restoring hundreds of tabs. Reads are safe to repeat if
    // the server closes the socket partway through a group.
    pub(super) async fn metadata(&mut self, requests: &[Request]) -> Vec<Response> {
        let mut replies = Vec::with_capacity(requests.len());
        for group in requests.chunks(8) {
            if group.len() > 1 {
                if let Ok(batch) = self.read_group(group).await {
                    replies.extend(batch);
                    continue;
                }
            }
            for request in group {
                replies.push(self.command(request).await);
            }
        }
        replies
    }

    async fn read_group(&mut self, requests: &[Request]) -> Result<Vec<Response>> {
        let mut socket = self.take().await?;
        for request in requests {
            debug_assert!(matches!(
                request,
                Request::GetDocument { .. } | Request::GetMemo { .. }
            ));
        }
        socket.send_batch(requests).await?;
        let mut replies = Vec::with_capacity(requests.len());
        for _ in requests {
            replies.push(socket.bounded_receive().await?);
        }
        self.idle = Some(socket);
        Ok(replies)
    }

    pub(super) async fn activate(
        &mut self,
        tab: &EditorTab,
        pending: Option<String>,
    ) -> Result<(Response, Option<ThreadPage>)> {
        let reused = self.idle.is_some();
        let result = self.try_activate(tab, pending.clone()).await;
        if reused && result.is_err() {
            return self.try_activate(tab, pending).await;
        }
        result
    }

    async fn try_activate(
        &mut self,
        tab: &EditorTab,
        pending_request: Option<String>,
    ) -> Result<(Response, Option<ThreadPage>)> {
        let mut socket = self.take().await?;
        let record = Request::RecordEditorTabUse { tab: tab.clone() };
        // Server dispatch is ordered. Pipeline the bounded suffix behind the
        // generation check, but never publish it if the opening has expired.
        let thread = match &tab.target {
            EditorTabTarget::Conversation { thread_id } if can_page(&socket) => {
                let page = Request::GetThreadPage {
                    thread_id: thread_id.clone(),
                    before: None,
                    pending_request,
                };
                socket.send_batch(&[record, page]).await?;
                Some(thread_id)
            }
            _ => {
                socket.send(&record).await?;
                None
            }
        };
        let response = socket.bounded_receive().await?;
        let page = if let Some(id) = thread {
            if !matches!(response, Response::EditorTabUseRecorded) {
                // Drain the stale page without displaying it. Reopening can
                // use this connection only if both replies were consumed.
                if socket.bounded_receive().await.is_ok() {
                    self.idle = Some(socket);
                }
                return Ok((response, None));
            }
            Some(history_pages::validate_page(
                socket.bounded_receive().await?,
                id,
                None,
            )?)
        } else {
            None
        };
        self.idle = Some(socket);
        Ok((response, page))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::{negotiation::Hello, Thread};
    use smol::{
        future::{race, zip},
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::{TcpListener, TcpStream},
    };

    async fn request(peer: &mut BufReader<TcpStream>) -> Request {
        let mut line = String::new();
        peer.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn send(peer: &mut BufReader<TcpStream>, response: Response) {
        let mut line = serde_json::to_vec(&response).unwrap();
        line.push(b'\n');
        peer.get_mut().write_all(&line).await.unwrap();
    }

    #[test]
    fn activation_pipelines_pages_drains_stale_replies_and_reconnects() {
        smol::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = async {
                for generations in [&[1, 2][..], &[3][..]] {
                    let mut peer = BufReader::new(listener.accept().await.unwrap().0);
                    let Request::Hello { offer } = request(&mut peer).await else {
                        panic!()
                    };
                    let ack = Hello::local(&[
                        negotiation::DOCUMENT_EVENTS,
                        negotiation::DURABLE_REPLAY,
                        negotiation::THREAD_HISTORY_PAGES,
                    ])
                    .negotiate(&offer)
                    .unwrap();
                    send(&mut peer, Response::HelloAck { ack }).await;
                    for &generation in generations {
                        // Withhold both replies until both requests arrive.
                        let Request::RecordEditorTabUse { tab } = request(&mut peer).await else {
                            panic!()
                        };
                        assert_eq!(tab.generation, generation);
                        let Request::GetThreadPage {
                            thread_id,
                            pending_request,
                            ..
                        } = request(&mut peer).await
                        else {
                            panic!()
                        };
                        assert_eq!(pending_request.as_deref(), Some("unsent"));
                        let response = if generation == 1 {
                            Response::Error {
                                code: "tab_closed".into(),
                                message: "expired".into(),
                            }
                        } else {
                            Response::EditorTabUseRecorded
                        };
                        send(&mut peer, response).await;
                        send(
                            &mut peer,
                            Response::ThreadPage {
                                page: ThreadPage {
                                    thread: Thread {
                                        id: thread_id,
                                        title: generation.to_string(),
                                        active: false,
                                        pending: None,
                                        permission_mode: Default::default(),
                                        events: vec![],
                                    },
                                    older: None,
                                    worker_context: vec![],
                                    unopened_documents: vec![],
                                    confirmed_post: None,
                                },
                            },
                        )
                        .await;
                    }
                    // Close the first connection while the client considers it idle.
                }
            };
            let client = async {
                let mut session = Session::new(address);
                for generation in 1..=3 {
                    let tab = EditorTab {
                        target: EditorTabTarget::Conversation {
                            thread_id: "chat".into(),
                        },
                        generation,
                    };
                    let (receipt, page) =
                        session.activate(&tab, Some("unsent".into())).await.unwrap();
                    if generation == 1 {
                        assert!(matches!(receipt, Response::Error { .. }) && page.is_none());
                    } else {
                        assert!(matches!(receipt, Response::EditorTabUseRecorded));
                        assert_eq!(page.unwrap().thread.title, generation.to_string());
                    }
                }
            };
            race(zip(server, client), async {
                smol::Timer::after(Duration::from_secs(4)).await;
                panic!("Tab requests were serialized or used an unexpected connection")
            })
            .await;
        });
    }
}
