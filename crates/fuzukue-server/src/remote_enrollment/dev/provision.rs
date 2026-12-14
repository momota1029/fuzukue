//! Offline exchange of public enrollment material. A verified management
//! channel must convey both fingerprints. Neither machine exports a seed.
use super::*;
use fuzukue_server_protocol::{
    enrollment::{
        dev::{digest as executable_hash, CLIENT, HELPER},
        CREDENTIAL, REMOTE_SETTINGS,
    },
    signed_update::{hash, revision},
    update::BUILD_ID,
};
use ring::signature::{UnparsedPublicKey, ED25519};

const INVITE: &str = "dev-invitation.json";
const DEVICE: &str = "dev-device.json";
const DOMAIN: &[u8] = b"fuzukue Dev client enrollment v1\0";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    device: Identity,
    build: String,
    sha256: String,
    public: Key,
    signature: String,
}

impl Invitation {
    fn message(&self) -> Result<Vec<u8>> {
        let mut data = DOMAIN.to_vec();
        data.extend(serde_json::to_vec(&(
            &self.device,
            &self.build,
            &self.sha256,
            self.public,
        ))?);
        Ok(data)
    }

    fn verify(&self, exe: &Path, build: &str) -> Result<()> {
        revision(build)?;
        self.device.validate()?;
        ensure!(
            self.device.settings.client_public == [0; 32]
                && self.build == build
                && self.sha256 == executable_hash(exe)?,
            "Wrong Dev client build"
        );
        UnparsedPublicKey::new(&ED25519, self.public)
            .verify(&self.message()?, &STANDARD.decode(&self.signature)?)
            .map_err(|_| anyhow::anyhow!("Invalid Dev invitation signature"))
    }
}

fn verified_file(path: &Path, expected: &str) -> Result<Vec<u8>> {
    let bytes = storage::read_small(path, 8192)?;
    ensure!(
        hash(&bytes).eq_ignore_ascii_case(expected),
        "Dev enrollment fingerprint mismatch"
    );
    Ok(bytes)
}

fn host_key(root: &Path, node: &str) -> Result<Ed25519KeyPair> {
    let private = storage::unprotect(
        &storage::read_small(&root.join(TLS_KEY), 8192)?,
        node.as_bytes(),
    )?;
    Ed25519KeyPair::from_pkcs8(&private).map_err(|_| anyhow::anyhow!("Invalid Dev host key"))
}

async fn prepare(root: PathBuf, folder: &Path, host: Host, peer: Peer) -> Result<()> {
    peer.validate()?;
    ensure!(host.node != peer.node, "Expected a different client node");
    if !root.join(SERVER_FILE).try_exists()? {
        initialize(root.clone(), host.clone()).await?;
    }
    let _lock = lock(&root)?;
    let auth = RemoteAuth::load(root.clone(), host.endpoint).await?;
    ensure!(host.node == auth.node, "Wrong Dev host");
    let (count, generation): (i64, i64) = auth.registry.open()?.query_row(
        "SELECT COUNT(*) FILTER (WHERE revoked=0), COALESCE(MAX(generation),0)+1 FROM devices",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    ensure!(count == 0, "Revoke the previous Dev device first");
    let key = host_key(&root, &host.node)?;
    let mut invite = Invitation {
        device: Identity {
            settings: Settings {
                delivery: enrollment::random()?,
                generation: generation.try_into()?,
                endpoint: host.endpoint,
                server_node: host.node,
                client_node: peer.node.clone(),
                tls_pin: auth.pin,
                client_public: [0; 32],
                receiver: None,
            },
            peer,
        },
        build: BUILD_ID.into(),
        sha256: executable_hash(&folder.join(CLIENT))?,
        public: enrollment::public(&key),
        signature: String::new(),
    };
    invite.signature = STANDARD.encode(key.sign(&invite.message()?));
    invite.verify(&folder.join(CLIENT), BUILD_ID)?;
    let bytes = serde_json::to_vec(&invite)?;
    write_file(&folder.join(INVITE), &bytes)?;
    println!(
        "Client SHA256 {}\nInvitation SHA256 {}",
        invite.sha256,
        hash(&bytes)
    );
    Ok(())
}

fn register_device(registry: &Registry, invite: &Invitation, device: &Identity) -> Result<()> {
    device.validate()?;
    let settings = &device.settings;
    let mut expected = invite.device.clone();
    expected.settings.client_public = settings.client_public;
    ensure!(
        &expected == device
            && settings.client_public != [0; 32]
            && settings.client_public != invite.public,
        "Unexpected Dev device"
    );
    let db = registry.open()?;
    // No delivery endpoint exists. A port-zero sentinel cannot be dialled.
    let inserted = db.execute(
        "INSERT INTO devices(id,generation,node,login,settings,receiver,created,acknowledged)
         SELECT ?1,?2,?3,?4,?5,'127.0.0.1:0',unixepoch(),1
         WHERE NOT EXISTS (SELECT 1 FROM devices WHERE revoked=0)
         AND ?2 = (SELECT COALESCE(MAX(generation),0)+1 FROM devices)",
        params![
            &settings.delivery[..],
            i64::try_from(settings.generation)?,
            device.peer.node,
            device.peer.login,
            serde_json::to_string(settings)?
        ],
    )?;
    ensure!(
        inserted == 1,
        "Stale invitation or another active Dev device"
    );
    Ok(())
}

pub(super) async fn manage(root: PathBuf, args: &[OsString]) -> Result<()> {
    let tool = std::env::current_exe()?;
    let folder = tool.parent().context("Missing Dev export")?.join("client");
    let text = |arg: &OsString| {
        arg.clone()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid argument"))
    };
    match args {
        [verb, node, endpoint, peer, login] if verb == "prepare" => {
            prepare(root, &folder, Host {node: text(node)?, endpoint: text(endpoint)?.parse()?},
                Peer {node: text(peer)?, login: text(login)?}).await
        }
        [verb, path, fingerprint] if verb == "register" => {
            let _lock = lock(&root)?;
            let invite: Invitation = serde_json::from_slice(&storage::read_small(&folder.join(INVITE), 8192)?)?;
            invite.verify(&folder.join(CLIENT), BUILD_ID)?;
            let bytes = verified_file(Path::new(path), &text(fingerprint)?)?;
            let device: Identity = serde_json::from_slice(&bytes)?;
            let auth = RemoteAuth::load(root.clone(), device.settings.endpoint).await?;
            ensure!(invite.public == enrollment::public(&host_key(&root, &auth.node)?)
                && device.settings.tls_pin == auth.pin && device.settings.server_node == auth.node,
                "Invitation belongs to another host");
            register_device(&auth.registry, &invite, &device)?;
            println!("Registered Dev key {}", id_string(device.settings.delivery));
            Ok(())
        }
        [verb, id] if verb == "revoke" => {
            let _lock = lock(&root)?;
            ensure!(Registry(root).update(parse_id(&text(id)?)?,
                "UPDATE devices SET revoked=1 WHERE id=?1")?, "Unknown Dev key");
            Ok(())
        }
        _ => bail!("Use prepare HNO3_NODE ENDPOINT ZNO_NODE ZNO_LOGIN, register DEVICE_FILE SHA256 or revoke KEY_ID"),
    }
}

fn enroll(root: &Path, fingerprint: &str, local: Ipv4Addr) -> Result<()> {
    storage::require_interactive_session()?;
    let invite: Invitation =
        serde_json::from_slice(&verified_file(&root.join(INVITE), fingerprint)?)?;
    invite.verify(&root.join(CLIENT), BUILD_ID)?;
    let mut device = invite.device;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(tailscale::check_local(
            (local, device.settings.endpoint.port()).into(),
            &device.peer.node,
        ))?;
    let stage = tempfile::tempdir_in(root)?;
    let seed = Zeroizing::new(enrollment::random::<32>()?);
    device.settings.client_public = enrollment::public(&enrollment::pair(&seed[..])?);
    let protected = storage::protect(&seed[..], &device.settings.delivery)?;
    write_file(&stage.path().join(CREDENTIAL), &protected)?;
    write_file(
        &stage.path().join(REMOTE_SETTINGS),
        &serde_json::to_vec(&device.settings)?,
    )?;
    let public = serde_json::to_vec(&device)?;
    write_file(&stage.path().join(DEVICE), &public)?;
    let destination = root.join("identity");
    ensure!(!destination.try_exists()?, "Dev client already enrolled");
    fs::rename(stage.path(), destination)?;
    println!("Device SHA256 {}", hash(&public));
    Ok(())
}

// A renamed export must never become a client of an unrelated installation
// through inherited profile or control variables.
fn local_profile(local: &Path, exe: &Path, control: &Path) -> Result<PathBuf> {
    let desktop = local.join("fuzukue-dev");
    let physical = desktop.canonicalize()?;
    let folder = control.canonicalize()?;
    ensure!(
        folder.parent() == Some(physical.as_path())
            && folder
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("control-"))
            && exe.canonicalize()?.parent() == Some(folder.as_path()),
        "Expected a supervised Windows Dev client"
    );
    Ok(desktop.join("profile"))
}

/// Run before any distribution command, profile lookup or update lease.
/// Returns true when the one-time enrollment command has finished.
pub fn client(args: Vec<OsString>) -> Result<bool> {
    let exe = std::env::current_exe()?;
    let remote = exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(CLIENT));
    let helper = exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(HELPER));
    let control = std::env::var_os("FUZUKUE_DEV_CONTROL");
    for (key, _) in std::env::vars_os() {
        let upper = key.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("FUZUKUE_")
            || upper.starts_with("LABO_")
            || upper.starts_with("TORYO_")
        {
            std::env::remove_var(key);
        }
    }
    if !remote && !helper {
        let [address] = args.as_slice() else {
            bail!("Use the Dev supervisor")
        };
        ensure!(
            address
                .to_string_lossy()
                .parse::<SocketAddr>()?
                .ip()
                .is_loopback(),
            "Expected local Dev"
        );
        let control = PathBuf::from(control.context("Missing Dev supervisor")?);
        let profile = local_profile(&local_app_data()?, &exe, &control)?;
        storage::private_root(&profile)?;
        std::env::set_var("FUZUKUE_DEV_CONTROL", control);
        std::env::set_var("FUZUKUE_CLIENT_STATE_DIR", profile);
        return Ok(false);
    }
    let root = private_dir("fuzukue-dev-zno")?;
    let name = if helper { HELPER } else { CLIENT };
    ensure!(
        fs::symlink_metadata(root.join(name))?.file_type().is_file()
            && exe.canonicalize()? == root.join(name).canonicalize()?,
        "Wrong Dev client location"
    );
    if let [verb, fingerprint, local] = args.as_slice() {
        ensure!(
            !helper && verb == "--enroll-dev",
            "Expected --enroll-dev SHA256 ZNO_IPV4"
        );
        enroll(
            &root,
            &fingerprint.to_string_lossy(),
            local.to_string_lossy().parse()?,
        )?;
        return Ok(true);
    }
    ensure!(
        if helper {
            matches!(args.as_slice(), [flag] if flag == "--dev-switch" || flag == "--dev-restore")
        } else {
            args.is_empty()
                || matches!(args.as_slice(), [flag] if flag == "--dev-trial" || flag == "--dev-restored")
        },
        "This client uses its enrolled Dev server only"
    );
    let profile = root.join("profile");
    storage::private_root(&profile)?;
    let identity = root.join("identity");
    ensure!(identity.is_dir(), "Enroll the Dev client before opening it");
    storage::private_root(&identity)?;
    let settings = Settings::load(&identity)?;
    ensure!(
        settings.receiver.is_none(),
        "Expected a Dev device without a receiver"
    );
    let seed = storage::unprotect(
        &storage::read_small(&identity.join(CREDENTIAL), 8192)?,
        &settings.delivery,
    )?;
    ensure!(
        enrollment::public(&enrollment::pair(&seed)?) == settings.client_public,
        "Wrong Dev key"
    );
    std::env::set_var("FUZUKUE_CLIENT_STATE_DIR", profile);
    std::env::set_var("FUZUKUE_REMOTE_ENROLLED", "1");
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn dev_relay_enrollment_requires_interactive_windows_before_key_creation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let error = enroll(root.path(), "unused", Ipv4Addr::LOCALHOST).unwrap_err();
        assert!(error.to_string().contains("interactive Windows session"));
        assert!(fs::read_dir(root.path())?.next().is_none());
        Ok(())
    }

    #[test]
    fn dev_relay_local_profile_requires_its_own_supervised_executable() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dev = root.path().join("fuzukue-dev/control-test");
        let other = root.path().join("fuzukue/control-test");
        for dir in [&dev, &other] {
            fs::create_dir_all(dir)?;
            fs::write(dir.join(CLIENT_EXE), b"fixture")?;
        }
        let exe = dev.join(CLIENT_EXE);
        assert_eq!(
            local_profile(root.path(), &exe, &dev)?,
            root.path().join("fuzukue-dev/profile")
        );
        assert!(local_profile(root.path(), &other.join(CLIENT_EXE), &dev).is_err());
        assert!(local_profile(root.path(), &other.join(CLIENT_EXE), &other).is_err());
        Ok(())
    }

    #[test]
    fn dev_relay_invitation_binds_client_build_and_one_registration() -> Result<()> {
        let home = tempfile::tempdir()?;
        let (auth, device, _) = super::super::fixture(home.path())?;
        auth.registry.open()?.execute("DELETE FROM devices", [])?;
        let exe = home.path().join(CLIENT);
        fs::write(&exe, b"Dev fixture")?;
        let build = "a".repeat(40);
        let key = enrollment::pair(&[19; 32])?;
        let mut invite = Invitation {
            device: device.clone(),
            build: build.clone(),
            sha256: executable_hash(&exe)?,
            public: enrollment::public(&key),
            signature: String::new(),
        };
        invite.device.settings.client_public = [0; 32];
        invite.signature = STANDARD.encode(key.sign(&invite.message()?));
        invite.verify(&exe, &build)?;
        assert!(invite.verify(&exe, &"b".repeat(40)).is_err());
        invite.device.peer.login.push('x');
        assert!(invite.verify(&exe, &build).is_err());
        invite.device.peer.login.pop();
        fs::write(&exe, b"other build")?;
        assert!(invite.verify(&exe, &build).is_err());
        let public = home.path().join(DEVICE);
        let bytes = serde_json::to_vec(&device)?;
        fs::write(&public, &bytes)?;
        assert_eq!(verified_file(&public, &hash(&bytes))?, bytes);
        assert!(verified_file(&public, &hash(b"other device")).is_err());
        let mut wrong = device.clone();
        wrong.settings.tls_pin[0] ^= 1;
        assert!(register_device(&auth.registry, &invite, &wrong).is_err());
        register_device(&auth.registry, &invite, &device)?;
        assert!(register_device(&auth.registry, &invite, &device).is_err());
        auth.check(device.settings.delivery)?;
        auth.registry
            .open()?
            .execute("UPDATE devices SET revoked=1", [])?;
        assert!(register_device(&auth.registry, &invite, &device).is_err());
        assert!(!home.path().join("update-install").exists());
        Ok(())
    }
}
