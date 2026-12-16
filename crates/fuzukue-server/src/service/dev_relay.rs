use super::*;
use crate::dev_handoff::{read_bootstrap, Instance, Kind};
use anyhow::ensure;
use fuzukue_server_protocol::enrollment::IO_TIMEOUT;
use tokio::time::timeout;

pub(super) fn enabled() -> bool {
    std::env::var_os("FUZUKUE_DEV_RELAY").is_some()
}

pub(super) async fn start(server: Arc<Server>, requests: Arc<RwLock<bool>>) -> Result<()> {
    let instance = Arc::new(read_bootstrap::<Instance>()?);
    instance.device.validate()?;
    let (acceptor, pin) = Instance::acceptor()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    // Only the public pin and port go to the per-run log.
    eprintln!(
        "Dev handoff {} {}",
        listener.local_addr()?.port(),
        serde_json::to_string(&pin)?
    );
    serve(server, requests, instance, acceptor, || async {
        let (socket, peer) = listener.accept().await?;
        ensure!(peer.ip().is_loopback(), "Expected loopback Dev handoff");
        socket.set_nodelay(true)?;
        Ok(socket)
    })
    .await
}

async fn serve<
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: std::future::Future<Output = Result<S>> + Send,
>(
    server: Arc<Server>,
    requests: Arc<RwLock<bool>>,
    instance: Arc<Instance>,
    acceptor: tokio_rustls::TlsAcceptor,
    mut accept: impl FnMut() -> F,
) -> Result<()> {
    type Stream<S> = tokio_rustls::server::TlsStream<S>;
    let mut sessions = JoinSet::<Result<Option<Stream<S>>>>::new();
    let mut lease: Option<Stream<S>> = None;
    loop {
        tokio::select! {
            _ = async { lease.as_mut().unwrap().read_u8().await }, if lease.is_some() => {
                // Drop every stream and in-flight handshake from this lease before
                // admitting a replacement on the same per-run, pinned listener.
                lease = None;
                sessions.shutdown().await;
            }
            Some(result) = sessions.join_next() => {
                if let Ok(Ok(Some(mut stream))) = result {
                    if lease.is_none() && matches!(
                        timeout(IO_TIMEOUT, instance.confirm(&mut stream, Kind::Lease)).await,
                        Ok(Ok(()))
                    ) {
                        lease = Some(stream);
                    }
                }
            }
            accepted = accept() => {
                let socket = accepted?;
                if sessions.len() >= 64 {
                    continue;
                }
                let (server, requests, instance, acceptor) =
                    (server.clone(), requests.clone(), instance.clone(), acceptor.clone());
                let leased = lease.is_some();
                sessions.spawn(async move {
                    let (kind, mut stream) = timeout(IO_TIMEOUT, instance.accept(&acceptor, socket)).await??;
                    match kind {
                        Kind::Lease if !leased => Ok(Some(stream)),
                        Kind::Client if leased => {
                            timeout(IO_TIMEOUT, instance.confirm(&mut stream, kind)).await??;
                            serve_client(&server, &requests, &instance, stream).await?;
                            Ok(None)
                        }
                        _ => anyhow::bail!("Missing or duplicate Dev relay lease"),
                    }
                });
            }
        }
    }
}

async fn serve_client(
    server: &Server,
    requests: &RwLock<bool>,
    instance: &Instance,
    stream: impl AsyncRead + AsyncWrite + Unpin,
) -> Result<()> {
    let (input, mut output) = tokio::io::split(stream);
    let result = server
        .client_with_shutdown(
            input,
            &mut output,
            requests,
            Access::DevRelay(&instance.device),
        )
        .await;
    timeout(client_updates::WRITE_TIMEOUT, output.shutdown()).await??;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{dev_handoff::Identity, remote_enrollment::dev};
    use fuzukue_server_protocol::enrollment::{tls, Key};
    use serde_json::json;
    use tokio::io::duplex;

    fn instance(device: &Identity, secret: Key) -> Instance {
        serde_json::from_value(json!({"device":device,"secret":secret})).unwrap()
    }

    #[tokio::test]
    async fn dev_relay_shutdown_defers_only_failed_attempts_until_next_start() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};

        let home = tempfile::tempdir()?;
        let bridge = home.path().join("bridge");
        let key = home.path().join("owner");
        fs::write(&key, "fixture")?;
        // The Toryo bridge closes without a complete response, as on HNO3.
        fs::write(
            &bridge,
            "#!/bin/sh\necho '{\"type\":\"authenticated\"}'\nread request\n",
        )?;
        fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700))?;
        let mut server = super::super::document_tests::fixture(home.path())?;
        server.settings = toml::from_str(&format!(
            "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'developer'\nbridge = {bridge:?}\nsocket = 'fixture'\nowner_key_file = {key:?}\nproject_workspace = 'fixture'\nproject_model = 'fixture'\n"
        ))?;
        let server = Arc::new(server);
        let store = &server.store;
        let thread = store.create("Restart")?.id;
        store.admit(&thread, "request", "Delegate")?;
        let spec = json!({"instruction":"work"});
        store.delegate(&thread, "fixture", &spec, 2)?;
        let job = store.active_workers()?.pop().unwrap();
        let checkpoint = json!({
            "host":"developer", "request":job.id, "input":{"workspace":"fixture"},
            "job":"agent-existing", "after":1, "output":"",
        })
        .to_string();
        store.checkpoint_worker(&job, Some(&checkpoint), &[])?;

        let mut attempts = WorkerAttempts::default();
        let (pause, _) = watch::channel(false);
        let shutdown = home.path().join("fuzukue-server.idle");
        for draining in [false, true] {
            attempts.start(&server, store.active_workers()?.pop().unwrap(), &pause);
            if draining {
                fs::write(&shutdown, "")?;
            }
            assert!(!attempts.drained(store, false)?);
            let (id, retry) = timeout(Duration::from_secs(10), attempts.tasks.join_next())
                .await?
                .unwrap()?;
            assert!(retry);
            attempts.finished(&id, retry, Some(&shutdown));
            assert_eq!(attempts.drained(store, false)?, draining);
            assert_eq!(
                store
                    .pending_work(&HashSet::new(), &attempts.claimed)?
                    .worker.is_some(),
                !draining
            );
        }
        // A fresh process resumes the original receipt. Other queued jobs
        // still prevent this one from draining.
        let fresh = WorkerAttempts::default();
        assert!(!fresh.drained(store, false)?);
        assert_eq!(
            store.active_workers()?[0].remote.as_ref(),
            Some(&checkpoint)
        );
        store.delegate(&thread, "fixture", &json!({"instruction":"more work"}), 2)?;
        assert!(!attempts.drained(store, false)?);
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_handoff_rejects_wrong_server_secret_identity_and_plaintext() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (_, device, _) = dev::fixture(root.path())?;
        let (acceptor, pin) = Instance::acceptor()?;
        let expected = instance(&device, [8; 32]);
        for variation in 0..4 {
            let (mut device, mut pin, mut secret) = (device.clone(), pin, [8; 32]);
            match variation {
                0 => pin[0] ^= 1,
                1 => secret[0] ^= 1,
                2 => device.settings.delivery[0] ^= 1,
                _ => device.peer.login.push('x'),
            }
            let candidate = instance(&device, secret);
            let (a, b) = duplex(8192);
            let (server, relay) = tokio::join!(
                expected.accept(&acceptor, a),
                candidate.connect(b, pin, Kind::Client)
            );
            assert!(server.is_err() && relay.is_err());
        }
        let (a, mut b) = duplex(1024);
        b.write_all(b"{\"op\":\"running_work_challenge\"}\n")
            .await?;
        b.shutdown().await?;
        assert!(expected.accept(&acceptor, a).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_drops_old_streams_and_accepts_a_fresh_lease_on_the_same_server() -> Result<()>
    {
        let root = tempfile::tempdir()?;
        let home = tempfile::tempdir()?;
        let server = Arc::new(super::super::document_tests::fixture(home.path())?);
        let (_, device, _) = dev::fixture(root.path())?;
        let session = Arc::new(instance(&device, [8; 32]));
        let (acceptor, pin) = Instance::acceptor()?;
        let (tx, rx) = mpsc::channel(1);
        let rx = tokio::sync::Mutex::new(rx);
        let backend = serve(
            server,
            Arc::new(RwLock::new(false)),
            session.clone(),
            acceptor,
            || async {
                rx.lock()
                    .await
                    .recv()
                    .await
                    .context("No fixture connection")
            },
        );
        let exercise = async {
            let open = async |kind| {
                let (client, socket) = duplex(8192);
                tx.send(socket).await?;
                session.connect(client, pin, kind).await
            };
            assert!(open(Kind::Client).await.is_err());
            let lease = open(Kind::Lease).await?;
            let mut first = open(Kind::Client).await?;
            let mut second = open(Kind::Client).await?;
            assert!(open(Kind::Lease).await.is_err());
            drop(lease);
            for stream in [&mut first, &mut second] {
                assert!(stream.read_u8().await.is_err());
            }
            assert!(open(Kind::Client).await.is_err());
            let _replacement = open(Kind::Lease).await?;
            let _connected = open(Kind::Client).await?;
            Ok::<_, anyhow::Error>(())
        };
        timeout(Duration::from_secs(5), async {
            tokio::select! {
                result = backend => panic!("Dev listener exited: {result:?}"),
                result = exercise => result,
            }
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_serves_same_conversations_without_owner_or_update_access() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = tempfile::tempdir()?;
        let server = super::super::document_tests::fixture(home.path())?;
        let original = server.store.create("Already open in Dev")?.id;
        let (auth, device, seed) = dev::fixture(root.path())?;
        let session = instance(&device, [8; 32]);
        let (acceptor, pin) = Instance::acceptor()?;
        let (zno, win) = duplex(16384);
        let (relay, wsl) = duplex(16384);
        let windows = async {
            let (outer, id) = auth
                .authenticate_peer(win, &device.peer, async { Ok(true) })
                .await?;
            let inner = session.connect(relay, pin, Kind::Client);
            dev::publication::route(&auth, id, outer, None, inner).await
        };
        let backend = async {
            let (kind, mut stream) = session.accept(&acceptor, wsl).await?;
            assert!(kind == Kind::Client);
            session.confirm(&mut stream, kind).await?;
            serve_client(&server, &RwLock::new(false), &session, stream).await
        };
        let client = async {
            let mut io = BufReader::new(tls::authenticate(zno, &device.settings, &seed).await?);
            let offer = Hello::local(&[
                negotiation::DURABLE_REPLAY,
                negotiation::CREATE_FILE_PROTOCOL,
                negotiation::CLIENT_PUSH_UPDATE,
                negotiation::UPDATE_STATUS,
                negotiation::MANAGED_UPDATE,
            ]);
            let mut reply = String::new();
            for request in [
                serde_json::to_value(Request::Hello { offer })?,
                json!({"op":"locate_pdf","document":"pdf","page":0,"x":0.5,"y":0.25,
                    "pdf_revision":fuzukue_server_protocol::PdfRevision::from_build(b"pdf", b"sync")}),
                json!({"op":"locate_source_in_pdf","document":"pdf","file":"main.tex","line":2,
                    "pdf_revision":fuzukue_server_protocol::PdfRevision::from_build(b"pdf", b"sync")}),
                json!({"op":"search_citations","document":"root","query":"key","limit":4}),
                json!({"op":"check_citations","document":"root"}),
                json!({"op":"list_citation_locations","document":"root","key":"a","offset":0}),
                json!({"op":"list_citation_literature","document":"root","key":"a","bib_file":"book.bib","offset":0}),
                json!({"op":"list_threads"}),
                json!({"op":"create_file", "toryo_id":"fixture", "dir":"..", "name":"outside.txt"}),
                json!({"op":"create_thread","title":"From remote"}),
                json!({"op":"update_status"}),
                json!({"op":"managed_update_status"}),
                json!({"op":"apply_managed_update","sequence":1}),
                json!({"op":"watch_client_updates","client":{"platform":{"os":"windows","arch":"x64"},
                    "sequence":1,"revision":"fixture","build_id":"fixture"}}),
                json!({"op":"fetch_client_update","sequence":1,"platform":{"os":"windows","arch":"x64"}}),
                json!({"op":"running_work_challenge","local":true}),
            ] {
                io.write_all(format!("{request}\n").as_bytes()).await?;
                io.flush().await?;
                reply.clear();
                io.read_line(&mut reply).await?;
                let result: Value = serde_json::from_str(&reply)?;
                match request["op"].as_str().unwrap() {
                    "hello" => {
                        assert_eq!(
                            result["enabled_capabilities"],
                            json!(["durable_replay", negotiation::CREATE_FILE_PROTOCOL])
                        )
                    }
                    "create_file" => assert_eq!(result["code"], "invalid_name"),
                    "list_threads" => assert_eq!(result["threads"][0]["id"], original),
                    "create_thread" => assert!(server
                        .store
                        .get(result["thread"]["id"].as_str().unwrap())?
                        .is_some()),
                    "running_work_challenge" => assert_eq!(result["code"], "unauthorized"),
                    _ => assert_eq!(
                        result["code"], "unsupported_capability",
                        "{request}: {result}"
                    ),
                }
            }
            assert_eq!(io.read(&mut [0]).await?, 0);
            Ok::<_, anyhow::Error>(())
        };
        timeout(Duration::from_secs(5), async {
            tokio::try_join!(client, windows, backend)
        })
        .await??;
        // The original local client still has the loopback challenge path.
        let (mut local, service) = duplex(4096);
        local
            .write_all(b"{\"op\":\"running_work_challenge\"}\n")
            .await?;
        local.shutdown().await?;
        let (input, output) = tokio::io::split(service);
        server.client(input, output).await?;
        let mut result = String::new();
        local.read_to_string(&mut result).await?;
        assert!(result.contains("nonce"));
        Ok(())
    }

    include!("dev_relay/citations.rs");
}
