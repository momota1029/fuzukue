use std::{
    fs::{self, File},
    io::ErrorKind,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use fuzukue_server_protocol::enrollment::{
    self, read_frame, storage, tailscale, write_frame, Approval, Delivery, Offer, Peer, Receipt,
    Settings, CLIENT_EXE, CREDENTIAL, DELIVERY_TIMEOUT, REMOTE_SETTINGS,
};
use fuzukue_server_protocol::{
    enrollment::Verified,
    signed_update::{self, Role},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite},
    net::TcpListener,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

use crate::enrollment_transfer as transfer;

const OFFER_HASH: &str = "offer.sha256";
const PACKAGE_HASH: &str = "package.sha256";

struct Receiver {
    root: PathBuf,
    address: SocketAddr,
    node: String,
    sender: Peer,
    running_exe_hash: Option<String>,
}

impl Receiver {
    fn current(&self) -> Result<Option<(PathBuf, Settings)>> {
        let mut current: Option<(PathBuf, Settings)> = None;
        for item in fs::read_dir(&self.root)? {
            let item = item?;
            let name = item.file_name();
            let generation = name
                .to_str()
                .and_then(|name| name.strip_prefix("delivery-"))
                .and_then(|suffix| suffix.parse::<u64>().ok());
            if let Some(generation) = generation {
                ensure!(
                    item.file_type()?.is_dir(),
                    "Unexpected enrollment installation path"
                );
                let settings = Settings::load(&item.path())?;
                ensure!(
                    settings.generation == generation
                        && settings.client_node == self.node
                        && settings.server_node == self.sender.node,
                    "Installed enrollment does not match this receiver",
                );
                if current
                    .as_ref()
                    .is_none_or(|(_, existing)| generation > existing.generation)
                {
                    current = Some((item.path(), settings));
                }
            }
        }
        Ok(current)
    }

    async fn receive(
        &self,
        stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
        sender: SocketAddr,
        approval: &mut Option<(Approval, Instant)>,
        protect: impl FnOnce(&[u8], &[u8]) -> Result<Vec<u8>>,
    ) -> Result<()> {
        let result = match read_frame(stream).await? {
            Delivery::Authorize(candidate) => {
                if candidate.sender_node != self.sender.node
                    || candidate.recipient_node != self.node
                {
                    Ok(Receipt::Rejected)
                } else if approval.as_ref().is_some_and(|(old, expires)| {
                    *expires > Instant::now()
                        && old.delivery == candidate.delivery
                        && old != &candidate
                }) {
                    Ok(Receipt::Conflict)
                } else {
                    *approval = Some((candidate, Instant::now() + DELIVERY_TIMEOUT));
                    Ok(Receipt::Authorized)
                }
            }
            Delivery::Package(offer) => match approval.take() {
                Some((approval, expires)) if expires > Instant::now() => {
                    self.receive_offer(stream, sender, &offer, &approval, protect)
                        .await
                }
                _ => Ok(Receipt::Rejected),
            },
        };
        match result {
            Ok(receipt) => write_frame(stream, &receipt).await,
            Err(error) => {
                let _ = write_frame(stream, &Receipt::Rejected).await;
                Err(error)
            }
        }
    }

    async fn receive_offer(
        &self,
        stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
        sender: SocketAddr,
        offer: &Offer,
        approval: &Approval,
        protect: impl FnOnce(&[u8], &[u8]) -> Result<Vec<u8>>,
    ) -> Result<Receipt> {
        ensure!(
            offer.settings.client_node == self.node
                && offer.settings.server_node == self.sender.node
                && offer.settings.endpoint.ip() == sender.ip(),
            "Delivery does not match the authenticated nodes",
        );
        ensure!(
            offer.settings.receiver.is_none_or(|receiver| receiver == self.address),
            "Package was addressed to a different receiver endpoint"
        );
        let verified = offer.verify()?;
        if let Some(expected) = &self.running_exe_hash {
            ensure!(
                verified.artifact().sha256.eq_ignore_ascii_case(expected),
                "Signed client release differs from this running executable"
            );
        }
        let digest = offer.digest()?;
        ensure!(
            approval.delivery == offer.settings.delivery
                && approval.offer_hash == digest
                && approval.sender_node == offer.settings.server_node
                && approval.recipient_node == offer.settings.client_node,
            "Package was not authorized"
        );
        if let Some((dir, installed)) = self.current()? {
            if self.running_exe_hash.is_some() || offer.settings.generation <= installed.generation
            {
                if installed == offer.settings
                    && storage::read_small(&dir.join(OFFER_HASH), 32)? == digest
                    && storage::read_small(&dir.join(PACKAGE_HASH), 32)? == approval.package_hash
                {
                    storage::read_small(&dir.join(CREDENTIAL), 8192)?;
                    return Ok(enrollment::stored(&offer.settings));
                }
                return Ok(Receipt::Conflict);
            }
        }

        ensure!(
            self.running_exe_hash.is_none() || offer.settings.receiver.is_some(),
            "Package does not identify the selected receiver endpoint"
        );

        let stage = tempfile::tempdir_in(&self.root)?;
        let destination = self
            .root
            .join(format!("delivery-{}", offer.settings.generation));
        write_frame(stream, &Receipt::Ready).await?;
        let mut exe = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(stage.path().join(CLIENT_EXE))
            .await?;
        let mut package = transfer::package_digest(offer)?;
        transfer::copy_executable(stream, &mut exe, verified.artifact(), &mut package).await?;
        exe.sync_all().await?;
        drop(exe);

        let mut seed = Zeroizing::new([0; 32]);
        stream.read_exact(&mut seed[..]).await?;
        ensure!(
            stream.read(&mut [0]).await? == 0,
            "Unexpected bytes after the enrollment key"
        );
        ensure!(
            transfer::finish_package(package, &seed[..]) == approval.package_hash,
            "Package SHA-256 mismatch"
        );
        let public = enrollment::public(&enrollment::pair(&seed[..])?);
        ensure!(
            public == offer.settings.client_public,
            "Received key does not match the enrollment"
        );
        let protected = protect(&seed[..], &offer.settings.delivery)?;
        drop(seed);
        transfer::write_file(&stage.path().join(CREDENTIAL), &protected)?;
        transfer::write_file(
            &stage.path().join(REMOTE_SETTINGS),
            &serde_json::to_vec(&offer.settings)?,
        )?;
        transfer::write_file(&stage.path().join(OFFER_HASH), &digest)?;
        transfer::write_file(&stage.path().join(PACKAGE_HASH), &approval.package_hash)?;
        seed_client_update(stage.path(), offer, &verified)?;
        ensure!(!destination.exists(), "Conflicting enrollment installation");
        fs::rename(stage.path(), &destination)?;
        Ok(enrollment::stored(&offer.settings))
    }

    fn start_current(&self, started: &mut Option<u64>) -> Result<()> {
        storage::require_interactive_session()?;
        let Some((dir, settings)) = self.current()? else {
            return Ok(());
        };
        if *started == Some(settings.generation) {
            return Ok(());
        }
        let encrypted = storage::read_small(&dir.join(CREDENTIAL), 8192)?;
        let seed = storage::unprotect(&encrypted, &settings.delivery)
            .context("The protected device key cannot be opened. Reprovision the client.")?;
        ensure!(
            enrollment::public(&enrollment::pair(&seed)?) == settings.client_public,
            "The protected device key does not match the installation"
        );
        drop(seed);
        Command::new(dir.join(CLIENT_EXE))
            .current_dir(&dir)
            .env("FUZUKUE_CLIENT_STATE_DIR", self.root.join("profile"))
            .env("FUZUKUE_REMOTE_ENROLLED", "1")
            .env_remove("FUZUKUE_UPDATE_INSTALL")
            .spawn()
            .context("Start the enrolled fuzukue-client")?;
        *started = Some(settings.generation);
        Ok(())
    }

    async fn handle(
        &self,
        mut socket: tokio::net::TcpStream,
        address: SocketAddr,
        approval: &mut Option<(Approval, Instant)>,
    ) -> Result<()> {
        ensure!(
            socket.local_addr()? == self.address,
            "Wrong delivery listener"
        );
        tailscale::check_local(self.address, &self.node).await?;
        ensure!(
            tailscale::authenticate(address).await? == self.sender,
            "Delivery sender identity mismatch"
        );
        self.receive(&mut socket, address, approval, storage::protect)
            .await
    }

    async fn serve(self, interactive: bool) -> Result<()> {
        storage::private_root(&self.root)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("receiver.lock"))?;
        let mut started = None;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if interactive => {
                    if let Err(error) = self.start_current(&mut started) {
                        eprintln!("Client startup requires attention: {error:#}");
                    }
                    sleep(Duration::from_secs(2)).await;
                }
                Err(error) => return Err(error).context("Lock receiver installation"),
            }
        }

        let mut attempt = 0_u32;
        let listener = loop {
            if tailscale::check_local(self.address, &self.node)
                .await
                .is_ok()
            {
                match TcpListener::bind(self.address).await {
                    Ok(listener) => break listener,
                    Err(error) if error.kind() == ErrorKind::AddrNotAvailable => {}
                    Err(error) => {
                        return Err(error).context("Bind the Tailscale delivery listener")
                    }
                }
            }
            if interactive {
                if let Err(error) = self.start_current(&mut started) {
                    eprintln!("Client startup requires attention: {error:#}");
                }
            }
            sleep(enrollment::retry_delay(attempt)).await;
            attempt = attempt.saturating_add(1);
        };
        let mut approval = None;
        loop {
            if interactive {
                if let Err(error) = self.start_current(&mut started) {
                    eprintln!("Client startup requires attention: {error:#}");
                }
            }
            let (socket, address) = tokio::select! {
                accepted = listener.accept() => accepted?,
                _ = sleep(Duration::from_secs(2)), if interactive => continue,
            };
            match timeout(
                DELIVERY_TIMEOUT,
                self.handle(socket, address, &mut approval),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("Enrollment rejected: {error:#}"),
                Err(_) => eprintln!("Enrollment transfer timed out"),
            }
        }
    }
}

fn seed_client_update(root: &Path, offer: &Offer, release: &Verified) -> Result<()> {
    let install = root.join("update-install");
    fs::create_dir(&install)?;
    transfer::write_file(&install.join("trusted-public-key"), &offer.update_public)?;
    // This is the client-only update state initialized from the signed release.
    let state = serde_json::json!({
        "schema": signed_update::SCHEMA,
        "channel": release.head.name,
        "sequence": release.head.sequence,
        "channel_revision": release.head.revision,
        "channel_digest": release.head.manifest_sha256,
        "current": {
            (Role::Client.name()): {
                "revision": release.release.revision,
                "digest": release.artifact().sha256,
                "protocol": release.release.protocol,
            },
        },
        "previous": null,
    });
    transfer::write_file(&install.join("state.json"), &serde_json::to_vec(&state)?)
}

/// Accept one device identity in the selected desktop window. The listener stays
/// bound to this instance so that a lost Stored receipt can be retried.
pub fn receive_client_key(
    profile: &Path,
    command: &str,
    on_ready: impl FnOnce(PathBuf) -> Result<()>,
) -> Result<()> {
    storage::require_interactive_session()?;
    let fields: Vec<_> = command.split_whitespace().collect();
    let ["receive-key", endpoint, node, sender, login] = fields.as_slice() else {
        bail!("Usage: receive-key RECEIVER_IP:PORT RECEIVER_NODE SENDER_NODE SENDER_LOGIN");
    };
    let address = enrollment::endpoint(endpoint.parse()?)?;
    enrollment::validate_node(node)?;
    let sender = Peer {
        node: (*sender).into(),
        login: (*login).into(),
    };
    sender.validate()?;
    ensure!(
        *node != sender.node,
        "Sender and receiver must be different nodes"
    );
    let running_hash = executable_hash(&std::env::current_exe()?)?;
    let parent = profile.join("enrollment");
    fs::create_dir_all(&parent)?;
    let selector = serde_json::to_vec(&(address, node, &sender.node, &sender.login))?;
    let receiver = Receiver {
        root: parent.join(signed_update::hash(&selector)),
        address,
        node: (*node).into(),
        sender,
        running_exe_hash: Some(running_hash),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(receiver.receive_for_window(on_ready))
}

fn executable_hash(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

impl Receiver {
    async fn receive_for_window(&self, ready: impl FnOnce(PathBuf) -> Result<()>) -> Result<()> {
        storage::private_root(&self.root)?;
        let lock = File::options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(self.root.join("receiver.lock"))?;
        lock.try_lock()
            .context("This enrollment is in use by another window")?;
        tailscale::check_local(self.address, &self.node).await?;
        let listener = TcpListener::bind(self.address)
            .await
            .context("Receive port is already in use or unavailable")?;
        let mut ready = Some(ready);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
        let mut approval = None;
        loop {
            if ready.is_some() {
                if let Some((dir, settings)) = self.current()? {
                    ensure!(
                        settings.server_node == self.sender.node
                            && settings.client_node == self.node
                            && settings.receiver.is_none_or(|receiver| receiver == self.address),
                        "Persisted registration does not match the selected receiver"
                    );
                    ensure!(
                        Some(executable_hash(&dir.join(CLIENT_EXE))?) == self.running_exe_hash,
                        "Saved enrollment release differs from this running executable"
                    );
                    let callback = ready
                        .take()
                        .context("Enrollment window is no longer waiting")?;
                    callback(dir)?;
                }
            }
            let (socket, address) = if ready.is_some() {
                tokio::time::timeout_at(deadline, listener.accept())
                    .await
                    .context("Device enrollment timed out")??
            } else {
                listener.accept().await?
            };
            if let Ok(Err(error)) = timeout(
                DELIVERY_TIMEOUT,
                self.handle(socket, address, &mut approval),
            )
            .await
            {
                eprintln!("Enrollment rejected: {error:#}");
            }
        }
    }
}

pub async fn run(args: Vec<std::ffi::OsString>) -> Result<()> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "The unattended receiver requires Windows x64"
    );
    let [mode, root, address, node, sender_node, sender_login] = args.as_slice() else {
        bail!("Usage: fuzukue-receiver (--interactive|--receive-only) ROOT RECEIVER_ENDPOINT ZNO_NODE HNO3_NODE HNO3_LOGIN");
    };
    let interactive = match mode.to_str() {
        Some("--interactive") => true,
        Some("--receive-only") => false,
        _ => bail!("Choose --interactive or --receive-only"),
    };
    if interactive {
        storage::require_interactive_session()?;
    }
    let text = |value: &std::ffi::OsString| {
        value
            .to_str()
            .map(str::to_owned)
            .context("Invalid receiver argument")
    };
    let root = Path::new(root).to_path_buf();
    ensure!(root.is_absolute(), "Use an absolute receiver root");
    let address = enrollment::endpoint(text(address)?.parse()?)?;
    let node = text(node)?;
    enrollment::validate_node(&node)?;
    let sender = Peer {
        node: text(sender_node)?,
        login: text(sender_login)?,
    };
    sender.validate()?;
    ensure!(
        node != sender.node,
        "Receiver and sender must be different nodes"
    );
    Receiver {
        root,
        address,
        node,
        sender,
        running_exe_hash: None,
    }
    .serve(interactive)
    .await
}

#[cfg(test)]
pub(crate) mod enrollment_tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use fuzukue_server_protocol::{
        enrollment::{Id, PROOF_DOMAIN},
        signed_update::{
            hash, Artifact, Channel, Protocol, Release, SignedChannel, LINUX_X64, WINDOWS_X64,
        },
    };
    use sha2::Digest;
    use tokio::io::{duplex, AsyncWriteExt};

    fn fixture(delivery: Id, generation: u64) -> (Offer, Vec<u8>, [u8; 32], Approval) {
        signed_fixture(delivery, generation, "dogfood", 12)
    }

    pub(crate) fn signed_fixture(
        delivery: Id,
        generation: u64,
        channel: &str,
        variant: u8,
    ) -> (Offer, Vec<u8>, [u8; 32], Approval) {
        let seed = [31; 32];
        let signer = enrollment::pair(&[variant; 32]).unwrap();
        let mut executable = vec![b'M'; 64 * 1024 - 4];
        executable[2] = variant;
        executable.extend_from_slice(PROOF_DOMAIN);
        let revision = format!("{variant:02x}").repeat(20);
        let protocol = Protocol {
            current: 3,
            min: 1,
            max: 3,
        };
        let mut release = Release {
            schema: signed_update::SCHEMA,
            revision: revision.clone(),
            protocol,
            artifacts: Vec::new(),
            windows_launcher: None,
            windows_enrollment: Vec::new(),
        };
        for platform in [LINUX_X64, WINDOWS_X64] {
            for role in signed_update::ORDER {
                for file in platform.files(role) {
                    release.artifacts.push(Artifact {
                        platform,
                        role,
                        file,
                        size: executable.len() as u64,
                        sha256: hash(&executable),
                    });
                }
            }
        }
        let manifest = serde_json::to_vec(&release).unwrap();
        let channel = Channel {
            schema: signed_update::SCHEMA,
            name: channel.into(),
            sequence: 7,
            revision,
            manifest_sha256: hash(&manifest),
        };
        let payload = serde_json::to_vec(&channel).unwrap();
        let head = SignedChannel {
            payload: STANDARD.encode(&payload),
            signature: STANDARD.encode(signer.sign(&payload)),
        };
        let offer = Offer {
            settings: Settings {
                delivery,
                generation,
                endpoint: "100.65.2.1:49964".parse().unwrap(),
                server_node: "test-HNO3".into(),
                client_node: "test-ZnO".into(),
                tls_pin: [9; 32],
                client_public: enrollment::public(&enrollment::pair(&seed).unwrap()),
                receiver: Some("100.65.2.2:50210".parse().unwrap()),
            },
            channel: channel.name,
            update_public: enrollment::public(&signer),
            signed_head: STANDARD.encode(serde_json::to_vec(&head).unwrap()),
            manifest: STANDARD.encode(manifest),
        };
        let mut digest = transfer::package_digest(&offer).unwrap();
        digest.update(&executable);
        let approval = Approval {
            delivery,
            sender_node: offer.settings.server_node.clone(),
            recipient_node: offer.settings.client_node.clone(),
            offer_hash: offer.digest().unwrap(),
            package_hash: transfer::finish_package(digest, &seed),
        };
        (offer, executable, seed, approval)
    }

    fn receiver(root: &Path) -> Receiver {
        Receiver {
            running_exe_hash: None,
            root: root.to_path_buf(),
            address: "100.65.2.2:50210".parse().unwrap(),
            node: "test-ZnO".into(),
            sender: Peer {
                node: "test-HNO3".into(),
                login: "hno3@example.test".into(),
            },
        }
    }

    async fn send(
        receiver: &Receiver,
        mut approvals: Option<(Approval, Instant)>,
        message: Delivery,
        payload: Option<(&[u8], &[u8])>,
        protect: impl FnOnce(&[u8], &[u8]) -> Result<Vec<u8>>,
    ) -> (Receipt, Result<()>, Option<(Approval, Instant)>) {
        let (mut input, mut output) = duplex(1024);
        let rx = async {
            receiver
                .receive(
                    &mut input,
                    "100.65.2.1:53022".parse().unwrap(),
                    &mut approvals,
                    protect,
                )
                .await
        };
        let tx = async {
            write_frame(&mut output, &message).await.unwrap();
            let receipt = read_frame(&mut output).await.unwrap();
            if receipt == Receipt::Ready {
                let (executable, seed) = payload.expect("receiver unexpectedly requested data");
                output.write_all(executable).await.unwrap();
                let _ = output.write_all(seed).await;
                output.shutdown().await.unwrap();
                return read_frame(&mut output).await.unwrap();
            }
            receipt
        };
        let (result, receipt) = tokio::join!(rx, tx);
        (receipt, result, approvals)
    }

    #[tokio::test]
    async fn selected_receiver_rejects_same_node_wrong_endpoint_before_reading_key() {
        let root = tempfile::tempdir().unwrap();
        let (offer, exe, seed, approval) = fixture([3; 16], 1);
        let mut selected = receiver(root.path());
        selected.running_exe_hash = Some(signed_update::hash(&exe));
        let mut other = receiver(root.path());
        other.address.set_port(selected.address.port() + 1);
        other.running_exe_hash = selected.running_exe_hash.clone();

        let (receipt, result, _) = send(
            &other,
            Some((approval.clone(), Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(offer.clone())),
            None,
            |_, _| panic!("a different receiver must not store the device key"),
        )
        .await;
        assert_eq!(receipt, Receipt::Rejected);
        assert!(result.unwrap_err().to_string().contains("different receiver endpoint"));
        assert!(other.current().unwrap().is_none());

        let (receipt, result, _) = send(
            &selected,
            Some((approval, Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(offer.clone())),
            Some((&exe, &seed)),
            |_, _| Ok(vec![7; 70]),
        )
        .await;
        result.unwrap();
        assert_eq!(receipt, enrollment::stored(&offer.settings));
        assert_eq!(selected.current().unwrap().unwrap().1.receiver, Some(selected.address));
    }

    #[tokio::test]
    async fn window_receives_only_its_running_release_and_keeps_its_first_identity() {
        let root = tempfile::tempdir().unwrap();
        let mut receiver = receiver(root.path());
        let (offer, exe, seed, approval) = fixture([3; 16], 1);
        receiver.running_exe_hash = Some(signed_update::hash(b"a different executable"));
        let (receipt, _, _) = send(
            &receiver,
            Some((approval.clone(), Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(offer.clone())),
            None,
            |_, _| panic!("wrong running release must not store a credential"),
        )
        .await;
        assert_eq!(receipt, Receipt::Rejected);
        assert!(receiver.current().unwrap().is_none());
        receiver.running_exe_hash = Some(signed_update::hash(&exe));
        let (receipt, _, _) = send(
            &receiver,
            Some((approval, Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(offer.clone())),
            Some((&exe, &seed)),
            |_, _| Ok(vec![7; 70]),
        )
        .await;
        assert_eq!(receipt, enrollment::stored(&offer.settings));
        let (other, _, _, approval) = fixture([4; 16], 2);
        let (receipt, _, _) = send(
            &receiver,
            Some((approval, Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(other)),
            None,
            |_, _| panic!("a later unsolicited key must not replace this identity"),
        )
        .await;
        assert_eq!(receipt, Receipt::Conflict);
        assert_eq!(receiver.current().unwrap().unwrap().1, offer.settings);
    }

    #[tokio::test]
    async fn enrollment_requires_separate_approval_and_commits_once() {
        let root = tempfile::tempdir().unwrap();
        let receiver = receiver(root.path());
        let (offer, exe, seed, approval) = fixture([3; 16], 1);

        let (receipt, _, state) = send(
            &receiver,
            None,
            Delivery::Package(Box::new(offer.clone())),
            None,
            |_, _| panic!("unauthorized credential"),
        )
        .await;
        assert_eq!(receipt, Receipt::Rejected);
        assert!(state.is_none());
        let (receipt, _, state) = send(
            &receiver,
            None,
            Delivery::Authorize(approval.clone()),
            None,
            |_, _| panic!("authorization connection does not carry credentials"),
        )
        .await;
        assert_eq!(receipt, Receipt::Authorized);
        let (receipt, result, state) = send(
            &receiver,
            state,
            Delivery::Package(Box::new(offer.clone())),
            Some((&exe, &seed)),
            |key, id| {
                assert_eq!(key, seed);
                assert_eq!(id, [3; 16]);
                Ok(vec![7; 70])
            },
        )
        .await;
        result.unwrap();
        assert_eq!(receipt, enrollment::stored(&offer.settings));
        let (root, saved) = receiver.current().unwrap().unwrap();
        assert_eq!(saved, offer.settings);
        assert_eq!(fs::read(root.join(CREDENTIAL)).unwrap(), vec![7; 70]);
        assert_eq!(fs::read(root.join(CLIENT_EXE)).unwrap(), exe);
        assert_eq!(
            fs::read(root.join("update-install/trusted-public-key")).unwrap(),
            offer.update_public
        );
        assert!(state.is_none());

        let (receipt, result, _) = send(
            &receiver,
            Some((approval, Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(offer.clone())),
            None,
            |_, _| panic!("retry must not reinstall"),
        )
        .await;
        result.unwrap();
        assert_eq!(receipt, enrollment::stored(&offer.settings));
        let (old, _, _, approval) = fixture([5; 16], 1);
        let (receipt, _, _) = send(
            &receiver,
            Some((approval, Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(old)),
            None,
            |_, _| panic!("conflicting package must not install"),
        )
        .await;
        assert_eq!(receipt, Receipt::Conflict);
    }

    #[tokio::test]
    async fn enrollment_rejects_wrong_identity_signature_package_hash_and_unprotected_key() {
        let root = tempfile::tempdir().unwrap();
        let receiver = receiver(root.path());
        let (offer, exe, seed, approval) = fixture([3; 16], 1);
        let mut other_node = approval.clone();
        other_node.recipient_node = "test-someone-else".into();
        let (receipt, _, _) = send(
            &receiver,
            None,
            Delivery::Authorize(other_node),
            None,
            |_, _| panic!("sender may authorize only this node"),
        )
        .await;
        assert_eq!(receipt, Receipt::Rejected);
        let mut bad_sig = offer.clone();
        bad_sig.update_public = [4; 32];
        let (receipt, _, _) = send(
            &receiver,
            Some((approval.clone(), Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(bad_sig)),
            None,
            |_, _| panic!("bad signature"),
        )
        .await;
        assert_eq!(receipt, Receipt::Rejected);
        let mut wrong_hash = approval.clone();
        wrong_hash.package_hash[0] ^= 1;
        let (receipt, _, _) = send(
            &receiver,
            Some((wrong_hash, Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(offer.clone())),
            Some((&exe, &seed)),
            |_, _| panic!("bad package hash"),
        )
        .await;
        assert_eq!(receipt, Receipt::Rejected);
        let (receipt, _, _) = send(
            &receiver,
            Some((approval, Instant::now() + IO_TIMEOUT_FOR_TEST)),
            Delivery::Package(Box::new(offer)),
            Some((&exe, &seed)),
            |_, _| bail!("simulated DPAPI failure"),
        )
        .await;
        assert_eq!(receipt, Receipt::Rejected);
        assert!(receiver.current().unwrap().is_none());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn enrollment_dpapi_round_trips_for_install_user_and_binds_key_id() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("private");
        storage::private_root(&root).unwrap();
        storage::private_root(&root).unwrap();
        let seed = Zeroizing::new(enrollment::random::<32>().unwrap());
        let id = enrollment::random::<16>().unwrap();
        let ciphertext = storage::protect(&seed[..], &id).unwrap();
        assert_ne!(ciphertext, &seed[..]);
        transfer::write_file(&root.join(CREDENTIAL), &ciphertext).unwrap();
        let encrypted = storage::read_small(&root.join(CREDENTIAL), 8192).unwrap();
        assert_eq!(&storage::unprotect(&encrypted, &id).unwrap()[..], &seed[..]);
        assert!(storage::unprotect(&encrypted, &[0; 16]).is_err());
    }

    const IO_TIMEOUT_FOR_TEST: Duration = Duration::from_secs(10);
}
