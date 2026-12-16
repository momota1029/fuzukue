use super::*;
use enrollment::dev::{
    control::{self, Control, Hold, Phase, Progress},
    Current, PREFIX,
};
use tokio::io::{AsyncBufReadExt, BufReader};

struct Grant(PathBuf);

impl Drop for Grant {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) struct Publication {
    current: Current,
    path: PathBuf,
    // Deny write/delete sharing for the lifetime of the verified Windows image.
    _guard: fs::File,
}

impl Publication {
    pub(super) fn open(current: Current, relay: &Path, build: &str) -> Result<Self> {
        let id = relay
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix("-fuzukue-dev-relay.exe"))
            .context("Expected supervised Dev relay")?;
        ensure!(
            id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && current.commit == build,
            "Wrong Dev relay build"
        );
        let path = relay.with_file_name(format!("{id}-fuzukue-client.exe"));
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // FILE_SHARE_READ
        }
        let guard = options.open(&path)?;
        current.verify(&path)?;
        Ok(Self {
            current,
            path,
            _guard: guard,
        })
    }

    fn progress(&self) -> Result<Progress> {
        let path = self.path.with_file_name("progress.json");
        let modified = path.metadata()?.modified()?;
        let state: Progress = serde_json::from_slice(&storage::read_small(&path, 4096)?)?;
        state.validate()?;
        // The supervisor refreshes votes even if their values did not
        // change. A stalled supervisor cannot attest to an idle host.
        if state.completed.is_some()
            || matches!(
                state.phase,
                Phase::Waiting | Phase::Confirm | Phase::Switching
            )
        {
            ensure!(
                modified.elapsed()? < Duration::from_secs(3),
                "Expired Dev status"
            );
        }
        Ok(state)
    }

    async fn control(
        &self,
        auth: &RemoteAuth,
        id: Id,
        remote: &mut (impl AsyncRead + AsyncWrite + Unpin),
    ) -> Result<()> {
        let message = control::receive(remote).await?;
        auth.check(id)?;
        let mut state = self.progress()?;
        let write = |name: &str| -> Result<()> {
            let mut temp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
            temp.write_all(&serde_json::to_vec(&message)?)?;
            temp.persist(self.path.with_file_name(name))?;
            Ok(())
        };
        match message {
            Control::Poll {} | Control::PollDetails {} | Control::PollJobs {} => {}
            Control::Head { ticket } => {
                ensure!(
                    state.available() && state.ticket == ticket,
                    "Stale Dev request"
                );
                // The supervisor consumes a ticket at most once. This mailbox
                // is separate from the local developer menu's action file.
                write("head.json")?;
            }
            Control::Check {
                ticket,
                challenge,
                hold,
            } => {
                ensure!(
                    state.ticket == ticket
                        && state.challenge == challenge
                        && matches!(state.phase, Phase::Waiting | Phase::Confirm),
                    "Stale Dev check"
                );
                if state.phase == Phase::Confirm && hold == Hold::Clear {
                    // A short, live connection is the final ZnO consent. Loss
                    // of authentication, EOF and cancellation all revoke it.
                    let path = self.path.with_file_name("grant.json");
                    let mut grant = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
                    grant.write_all(&serde_json::to_vec(&message)?)?;
                    let _lease = grant
                        .into_temp_path()
                        .persist_noclobber(&path)
                        .map_err(|_| anyhow::anyhow!("Another Dev switch in progress"))?;
                    let _cleanup = Grant(path);
                    tokio::select! {
                        _ = remote.read_u8() => bail!("Dev client disconnected"),
                        _ = sleep(Duration::from_millis(1800)) => {}
                    }
                } else {
                    write("peer.json")?;
                }
            }
        }
        auth.check(id)?;
        if !matches!(message, Control::PollDetails {} | Control::PollJobs {}) {
            state.detail = None;
        }
        if !matches!(message, Control::PollJobs {}) {
            state.waiting_job = None;
        }
        write_frame(remote, &(&self.current, state)).await?;
        remote.shutdown().await?;
        Ok(())
    }

    async fn reply(
        &self,
        auth: &RemoteAuth,
        id: Id,
        remote: &mut (impl AsyncRead + AsyncWrite + Unpin),
    ) -> Result<()> {
        let mut prefix = [0; PREFIX.len()];
        remote.read_exact(&mut prefix).await?;
        if prefix == *control::PREFIX {
            return timeout(IO_TIMEOUT, self.control(auth, id, remote)).await?;
        }
        ensure!(prefix == PREFIX, "Unknown Dev transport");
        let fetch: Option<Current> = read_frame(remote).await?;
        ensure!(
            fetch
                .as_ref()
                .is_none_or(|expected| expected == &self.current),
            "Stale Dev build"
        );
        auth.check(id)?;
        write_frame(remote, &self.current).await?;
        if fetch.is_some() {
            let mut file = tokio::fs::File::open(&self.path).await?;
            let count = tokio::io::copy(&mut file, remote).await?;
            ensure!(
                count == self.current.size,
                "Dev client transfer interrupted"
            );
        }
        remote.shutdown().await?;
        Ok(())
    }
}

// Called only after TLS, WhoIs and proof of enrollment. A leading NUL cannot
// start an application JSON request. Preserve all ordinary bytes for WSL.
pub(crate) async fn route<R, S, F>(
    auth: &RemoteAuth,
    id: Id,
    remote: R,
    publication: Option<&Publication>,
    backend: F,
) -> Result<()>
where
    R: AsyncRead + AsyncWrite + Unpin,
    S: AsyncRead + AsyncWrite + Unpin,
    F: std::future::Future<Output = Result<S>>,
{
    let mut remote = BufReader::new(remote);
    let first = timeout(IO_TIMEOUT, remote.fill_buf())
        .await??
        .first()
        .copied();
    auth.check(id)?;
    ensure!(auth.dev_device.is_some(), "Dev enrollment required");
    if first == Some(PREFIX[0]) {
        let image = publication.context("No promoted Dev client")?;
        timeout(DELIVERY_TIMEOUT, image.reply(auth, id, &mut remote)).await?
    } else {
        let stream = timeout(IO_TIMEOUT, backend).await??;
        bridge(auth, id, remote, stream).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enrollment::dev::{digest, request};
    use tokio::io::{duplex, DuplexStream};

    fn image(root: &Path) -> Result<(Current, PathBuf)> {
        let id = "a".repeat(32);
        let path = root.join(format!("{id}-fuzukue-client.exe"));
        fs::write(&path, b"promoted client")?;
        let current = Current {
            commit: "1".repeat(40),
            sha256: digest(&path)?,
            size: path.metadata()?.len(),
            promotion: 4,
            rollback: false,
        };
        Ok((current, root.join(format!("{id}-fuzukue-dev-relay.exe"))))
    }

    #[test]
    fn dev_relay_rejects_wrong_image_size_commit_and_location() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut current, relay) = image(root.path())?;
        let build = current.commit.clone();
        assert!(Publication::open(current.clone(), &relay, "different").is_err());
        assert!(Publication::open(current.clone(), Path::new("other.exe"), &build).is_err());
        current.size += 1;
        assert!(Publication::open(current.clone(), &relay, &build).is_err());
        current.size -= 1;
        current.sha256 = "a".repeat(64);
        assert!(Publication::open(current, &relay, &build).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_only_transfers_current_on_pinned_authenticated_stream() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (auth, device, key) = fixture(root.path())?;
        let (current, relay) = image(root.path())?;
        let publication = Publication::open(current.clone(), &relay, &current.commit)?;
        for case in [
            "check", "fetch", "stale", "missing", "extra", "pin", "revoked",
        ] {
            let (left, right) = duplex(8192);
            let server = async {
                let (remote, id) = auth
                    .authenticate_peer(left, &device.peer, async { Ok(true) })
                    .await?;
                if case == "revoked" {
                    auth.registry
                        .update(id, "UPDATE devices SET revoked=1 WHERE id=?1")?;
                }
                route(
                    &auth,
                    id,
                    remote,
                    (case != "missing").then_some(&publication),
                    std::future::pending::<Result<DuplexStream>>(),
                )
                .await
            };
            let client = async {
                let mut settings = device.settings.clone();
                if case == "pin" {
                    settings.tls_pin[0] ^= 1;
                }
                let mut remote = tls::authenticate(right, &settings, &key).await?;
                let mut expected = current.clone();
                if case == "stale" {
                    expected.promotion -= 1;
                }
                if case == "extra" {
                    remote.write_all(PREFIX).await?;
                    let mut value = serde_json::to_value(&current)?;
                    value["path"] = "../server.exe".into();
                    write_frame(&mut remote, &value).await?;
                    return read_frame::<Current>(&mut remote).await.map(|_| ());
                }
                let result = request(&mut remote, (case != "check").then_some(&expected)).await?;
                assert_eq!(result, current);
                let mut bytes = Vec::new();
                remote.read_to_end(&mut bytes).await?;
                if case == "fetch" {
                    assert_eq!(bytes, b"promoted client");
                } else {
                    assert!(bytes.is_empty());
                }
                Ok::<_, anyhow::Error>(())
            };
            let (s, c) = timeout(Duration::from_secs(4), async {
                tokio::join!(server, client)
            })
            .await?;
            if matches!(case, "check" | "fetch") {
                s?;
                c?;
            } else {
                assert!(s.is_err() && c.is_err(), "{case}");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_head_requires_enrollment_and_exact_single_purpose_frames() -> Result<()> {
        use serde_json::json;
        let root = tempfile::tempdir()?;
        let (auth, device, key) = fixture(root.path())?;
        let (current, relay) = image(root.path())?;
        let pub_ = Publication::open(current.clone(), &relay, &current.commit)?;
        let status = Progress {
            ticket: [7; 16],
            challenge: [8; 16],
            completed: None,
            phase: Phase::Idle,
            detail: None,
            peer: Hold::Offline,
            host: Hold::Offline,
            work: true,
            waiting_job: None,
            commit: None,
            compiled: 0,
            errors: 0,
            log: vec![],
        };
        fs::write(
            root.path().join("progress.json"),
            serde_json::to_vec(&status)?,
        )?;
        fs::write(
            root.path().join("status.json"),
            "private checkout + diagnostic",
        )?;
        let head = root.path().join("head.json");
        for (message, allowed, write) in [
            (json!({"op":"poll"}), true, false),
            (json!({"op":"head","ticket":status.ticket}), true, true),
            (json!({"op":"head","ticket":status.challenge}), false, false),
            (
                json!({"op":"head","ticket":status.ticket,"ref":"main"}),
                false,
                false,
            ),
            (json!({"op":"sync","ticket":status.ticket}), false, false),
            (json!({"op":"poll","path":"owner"}), false, false),
            (json!({"op":"previous"}), false, false),
            (
                json!({"op":"check","ticket":status.ticket,"challenge":status.challenge,"hold":"clear"}),
                false,
                false,
            ),
        ] {
            let (left, right) = duplex(8192);
            let server = async {
                let (remote, id) = auth
                    .authenticate_peer(left, &device.peer, async { Ok(true) })
                    .await?;
                route(
                    &auth,
                    id,
                    remote,
                    Some(&pub_),
                    std::future::pending::<Result<DuplexStream>>(),
                )
                .await
            };
            let client = async {
                let mut remote = tls::authenticate(right, &device.settings, &key).await?;
                remote.write_all(control::PREFIX).await?;
                write_frame(&mut remote, &message).await?;
                let reply: (Current, Progress) = read_frame(&mut remote).await?;
                assert_eq!(reply, (current.clone(), status.clone()));
                Ok::<_, anyhow::Error>(())
            };
            let (s, c) = timeout(Duration::from_secs(3), async {
                tokio::join!(server, client)
            })
            .await?;
            assert_eq!((s.is_ok(), c.is_ok()), (allowed, allowed), "{message}");
            assert_eq!(head.exists(), write);
            assert!(!root.path().join("action").exists());
            if write {
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&fs::read(&head)?)?,
                    message
                );
                fs::remove_file(&head)?;
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_reports_only_known_reasons_to_supporting_clients() -> Result<()> {
        use control::Detail;
        let root = tempfile::tempdir()?;
        let (auth, device, _) = fixture(root.path())?;
        let (current, relay) = image(root.path())?;
        let publication = Publication::open(current.clone(), &relay, &current.commit)?;
        let path = root.path().join("progress.json");
        let mut state = serde_json::json!({
            "phase":"failed", "ticket":([1; 16]), "challenge":([2; 16]),
            "host":"offline", "peer":"offline", "work":true,
            "log":["failed"], "compiled":0, "errors":0
        });
        fs::write(&path, serde_json::to_vec(&state)?)?;
        assert_eq!(publication.progress()?.detail, None);
        state["detail"] = "arbitrary build output".into();
        fs::write(&path, serde_json::to_vec(&state)?)?;
        assert!(publication.progress().is_err());
        state["detail"] =
            "Dev relay restart limit reached. Check Tailscale and reopen Dev on HNO3.".into();
        state["waiting_job"] = "private job instructions".into();
        fs::write(&path, serde_json::to_vec(&state)?)?;
        assert!(publication.progress().is_err());
        let job = "job-0123456789abcdef0123456789abcdef";
        state["waiting_job"] = job.into();
        fs::write(&path, serde_json::to_vec(&state)?)?;
        for (request, expected, waiting_job) in [
            (Control::Poll {}, None, None),
            (Control::PollDetails {}, Some(Detail::RelayStopped), None),
            (Control::PollJobs {}, Some(Detail::RelayStopped), Some(job)),
        ] {
            let (mut client, mut server) = duplex(4096);
            let (_, (_, reply)) = tokio::try_join!(
                publication.reply(&auth, device.settings.delivery, &mut server),
                control::exchange(&mut client, &request)
            )?;
            assert_eq!(reply.detail, expected);
            assert_eq!(reply.waiting_job.as_deref(), waiting_job);
            if waiting_job.is_none() {
                assert!(serde_json::to_value(&reply)?.get("waiting_job").is_none());
            }
            if expected.is_none() {
                assert!(serde_json::to_value(reply)?.get("detail").is_none());
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_final_vote_expires_on_disconnect() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (auth, device, _) = fixture(root.path())?;
        let (current, relay) = image(root.path())?;
        let pub_ = Publication::open(current.clone(), &relay, &current.commit)?;
        let status = Progress {
            ticket: [7; 16],
            challenge: [8; 16],
            completed: None,
            phase: Phase::Confirm,
            detail: None,
            peer: Hold::Offline,
            host: Hold::Clear,
            work: false,
            waiting_job: None,
            commit: None,
            compiled: 0,
            errors: 0,
            log: vec![],
        };
        fs::write(
            root.path().join("progress.json"),
            serde_json::to_vec(&status)?,
        )?;
        let grant = root.path().join("grant.json");
        let (mut client, mut server) = duplex(4096);
        let vote = Control::Check {
            ticket: status.ticket,
            challenge: status.challenge,
            hold: Hold::Clear,
        };
        let run = pub_.control(&auth, device.settings.delivery, &mut server);
        let disconnect = async {
            write_frame(&mut client, &vote).await?;
            while !grant.exists() {
                tokio::task::yield_now().await;
            }
            drop(client);
            Ok::<_, anyhow::Error>(())
        };
        let (result, sent) = timeout(Duration::from_secs(2), async {
            tokio::join!(run, disconnect)
        })
        .await?;
        sent?;
        assert!(result.is_err());
        assert!(!grant.exists());
        let path = root.path().join("progress.json");
        let file = fs::OpenOptions::new().write(true).open(&path)?;
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1))?;
        assert!(pub_.progress().is_err());
        let receipt = Progress {
            phase: Phase::Idle,
            completed: Some(status.ticket),
            ..status
        };
        fs::write(&path, serde_json::to_vec(&receipt)?)?;
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1))?;
        assert!(pub_.progress().is_err());
        Ok(())
    }
}
