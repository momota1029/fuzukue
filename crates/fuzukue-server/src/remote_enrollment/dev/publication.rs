use super::*;
use enrollment::dev::{Current, PREFIX};
use tokio::io::{AsyncBufReadExt, BufReader};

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

    async fn reply(
        &self,
        auth: &RemoteAuth,
        id: Id,
        remote: &mut (impl AsyncRead + AsyncWrite + Unpin),
    ) -> Result<()> {
        let mut prefix = [0; PREFIX.len()];
        remote.read_exact(&mut prefix).await?;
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
}
