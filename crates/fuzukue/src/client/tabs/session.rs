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
            socket.send(request).await?;
        }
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
        socket
            .send(&Request::RecordEditorTabUse { tab: tab.clone() })
            .await?;
        // Server dispatch is ordered. Pipeline the bounded suffix behind the
        // generation check, but never publish it if the opening has expired.
        let thread = match &tab.target {
            EditorTabTarget::Conversation { thread_id }
                if socket.supports(negotiation::THREAD_HISTORY_PAGES) == Some(true)
                    && socket.supports(negotiation::DOCUMENT_EVENTS) == Some(true)
                    && socket.supports(negotiation::DURABLE_REPLAY) == Some(true) =>
            {
                socket
                    .send(&Request::GetThreadPage {
                        thread_id: thread_id.clone(),
                        before: None,
                        pending_request,
                    })
                    .await?;
                Some(thread_id)
            }
            _ => None,
        };
        let response = socket.bounded_receive().await?;
        let page = if let Some(id) = thread {
            if !matches!(response, Response::EditorTabUseRecorded) {
                // Discard the unconsumed page with the socket.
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
