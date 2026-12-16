//! Reuse fully drained connections. A checked-out socket has
//! exactly one owner. Cancellation and all transport failures drop it.
use std::{
    net::SocketAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::Result;
use fuzukue_server_protocol::{Request, Response};

use super::{remote_enrollment, Connection};

const IDLE_BUDGET: usize = 4;
const MAX_IDLE: Duration = Duration::from_secs(45);
static IDLE: Mutex<Vec<Idle>> = Mutex::new(Vec::new());

struct Idle {
    address: SocketAddr,
    enrolled: bool,
    since: Instant,
    models: bool,
    socket: Connection,
}

fn take(address: SocketAddr) -> Option<Connection> {
    take_for(address, false)
}

pub(crate) fn take_models(address: SocketAddr) -> Option<Connection> {
    take_for(address, true)
}

fn take_for(address: SocketAddr, models: bool) -> Option<Connection> {
    let mut pool = IDLE.lock().unwrap();
    pool.retain(|entry| entry.since.elapsed() < MAX_IDLE);
    let enrolled = remote_enrollment::configured().is_some();
    let matches = |entry: &Idle| entry.address == address && entry.enrolled == enrolled;
    let index = pool
        .iter()
        .rposition(|entry| matches(entry) && entry.models == models)
        .or_else(|| models.then(|| pool.iter().rposition(matches)).flatten())?;
    Some(pool.remove(index).socket)
}

pub(crate) fn put_models(address: SocketAddr, socket: Connection) {
    put_for(address, socket, true);
}

fn put(address: SocketAddr, socket: Connection) {
    put_for(address, socket, false);
}

fn put_for(address: SocketAddr, socket: Connection, models: bool) {
    if socket.peer.is_none() || !socket.stream.buffer().is_empty() {
        return;
    }
    let mut pool = IDLE.lock().unwrap();
    // The click opening the settings also triggers RecordEditorTabUse.
    // Leave at most one socket for the panel within the same idle budget.
    if models {
        for entry in pool
            .iter_mut()
            .filter(|e| e.address == address && e.enrolled == socket.enrolled)
        {
            entry.models = false;
        }
    }
    if pool.len() >= IDLE_BUDGET {
        pool.remove(0);
    }
    pool.push(Idle {
        address,
        enrolled: socket.enrolled,
        since: Instant::now(),
        models,
        socket,
    });
}

// Only repeat operations known to be safe after a lost reply. Keep drafts,
// writes, long-lived subscriptions and multi-frame transfers off this path.
fn repeatable(request: &Request) -> bool {
    matches!(
        request,
        Request::ListThreads
            | Request::ListEditorTabs
            | Request::ListSidebarItems
            | Request::ListReferenceFolders
            | Request::ListGitHistory { .. }
            | Request::ListGitHubInbox { .. }
            | Request::GetRateLimits
            | Request::GetMemo { .. }
            | Request::GetDocument { .. }
            | Request::GetDocumentEditProposal { .. }
            | Request::ReadDocument { .. }
            | Request::ListDocuments
            | Request::ListRecentDocuments
            | Request::ListDocumentRoots
            | Request::ListEnvironments
            | Request::ListFiles { .. }
            | Request::ListEnvironmentFiles { .. }
            | Request::ListLegacyTabDocuments { .. }
            | Request::ListAttachments { .. }
            | Request::GetThreadPage { .. }
            | Request::GetResult { .. }
            | Request::ManagedUpdateStatus
            | Request::RecordEditorTabUse { .. }
    )
}

pub(crate) async fn command(address: SocketAddr, request: &Request) -> Result<Response> {
    if matches!(request, Request::ListCitationLiterature { .. }) {
        // Store verification can take seconds. Allow the bridge's 45 s reply
        // deadline plus transport time, keeping connection and send limits.
        let mut socket = Connection::open(address, request).await?;
        return super::bounded_for(Duration::from_secs(50), socket.receive()).await?;
    }
    if !repeatable(request) {
        return Connection::open(address, request)
            .await?
            .bounded_receive()
            .await;
    }
    if let Some(mut socket) = take(address) {
        if let Ok(reply) = socket.exchange(request).await {
            put(address, socket);
            return Ok(reply);
        }
    }
    let mut socket = Connection::connect(address).await?;
    let reply = socket.exchange(request).await?;
    put(address, socket);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::negotiation::Hello;
    use smol::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    #[test]
    fn reuse_is_scoped_to_one_address_and_retries_only_safe_reads() {
        assert!(!repeatable(&Request::CreateThread {
            title: "no retry".into()
        }));
        assert!(!repeatable(&Request::WatchConversationAlerts));
        assert!(!repeatable(&Request::FinishAttachment));
        assert!(repeatable(&Request::ListGitHubInbox {
            thread_id: "local inbox".into(),
        }));
        smol::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = async {
                for count in [2, 1] {
                    let mut peer = BufReader::new(listener.accept().await.unwrap().0);
                    let mut line = String::new();
                    peer.read_line(&mut line).await.unwrap();
                    let Request::Hello { offer } = serde_json::from_str(&line).unwrap() else {
                        panic!()
                    };
                    let ack = Hello::local(&[]).negotiate(&offer).unwrap();
                    let frame = serde_json::to_string(&Response::HelloAck { ack }).unwrap();
                    peer.get_mut()
                        .write_all(format!("{frame}\n").as_bytes())
                        .await
                        .unwrap();
                    for _ in 0..count {
                        line.clear();
                        peer.read_line(&mut line).await.unwrap();
                        assert!(matches!(
                            serde_json::from_str(&line).unwrap(),
                            Request::ListThreads
                        ));
                        peer.get_mut()
                            .write_all(b"{\"type\":\"threads\",\"threads\":[]}\n")
                            .await
                            .unwrap();
                    }
                }
            };
            let client = async {
                for _ in 0..3 {
                    assert!(matches!(
                        command(address, &Request::ListThreads).await.unwrap(),
                        Response::Threads { .. }
                    ));
                    assert!(take("127.0.0.1:0".parse().unwrap()).is_none());
                }
                put_models(address, take(address).unwrap());
                assert!(take(address).is_none());
                drop(take_models(address).unwrap());
            };
            super::super::bounded(smol::future::zip(server, client))
                .await
                .unwrap();
        });
    }
}
