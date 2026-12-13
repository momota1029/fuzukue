//! Reuse fully drained single-reply connections. A checked-out socket has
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
    socket: Connection,
}

fn take(address: SocketAddr) -> Option<Connection> {
    let mut pool = IDLE.lock().unwrap();
    pool.retain(|entry| entry.since.elapsed() < MAX_IDLE);
    let enrolled = remote_enrollment::configured().is_some();
    let index = pool
        .iter()
        .rposition(|entry| entry.address == address && entry.enrolled == enrolled)?;
    Some(pool.remove(index).socket)
}

fn put(address: SocketAddr, socket: Connection) {
    if socket.peer.is_none() || !socket.stream.buffer().is_empty() {
        return;
    }
    let mut pool = IDLE.lock().unwrap();
    if pool.len() >= IDLE_BUDGET {
        pool.remove(0);
    }
    pool.push(Idle {
        address,
        enrolled: socket.enrolled,
        since: Instant::now(),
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
                drop(take(address));
            };
            super::super::bounded(smol::future::zip(server, client))
                .await
                .unwrap();
        });
    }
}
