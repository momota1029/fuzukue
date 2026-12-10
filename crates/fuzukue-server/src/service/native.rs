//! Own the opted-in Windows service and both Toryo workers.

use super::{run_service, NativeService};
use crate::settings::Settings;
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::update::operator::{State, REQUEST_FILE, RESULT_FILE};
use std::{fs, path::Path, time::Duration};
use toryo_core::update_channel::handoff::{NativeRuntime, NativeWorkers};

pub fn enroll(args: Vec<std::ffi::OsString>) -> Result<()> {
    use toryo_core::update_channel::handoff::{
        enrollment_fingerprint, initialize_native, migrate_native,
    };

    let word = |index: usize| {
        args[index]
            .to_str()
            .context("enrollment argument must be Unicode")
    };
    match (args.first().and_then(|arg| arg.to_str()), args.len()) {
        (Some("native-fingerprint"), 3) => {
            let channel = word(2)?;
            let fingerprint = enrollment_fingerprint(Path::new(&args[1]), channel)?;
            println!("{channel} Ed25519 SHA-256 {fingerprint}");
            Ok(())
        }
        (Some("native-init"), 8) => initialize_native(
            Path::new(&args[1]), Path::new(&args[2]), Path::new(&args[3]),
            word(4)?, word(5)?, word(6)?, word(7)?,
        ),
        (Some("native-migrate"), 4) => migrate_native(Path::new(&args[1]), word(2)?, word(3)?),
        _ => anyhow::bail!(
            "Usage: fuzukue-server native-fingerprint PUBLIC_KEY CHANNEL\n\
             fuzukue-server native-init ROOT FEED PUBLIC_KEY CHANNEL FINGERPRINT WSL_DISTRO WSL_ROOT\n\
             fuzukue-server native-migrate ROOT WSL_DISTRO WSL_ROOT"
        ),
    }
}

pub fn request_stop(root: &Path, operation: &str) -> Result<()> {
    use toryo_core::update_channel::handoff::native_orchestration_enabled;

    ensure!(
        native_orchestration_enabled(root)?,
        "native orchestration has not been enabled"
    );
    ensure!(
        root.join("native-server-ready.json").is_file(),
        "native server is not ready"
    );
    let (marker, value): (_, &[u8]) = match operation {
        "native-revert" => (REQUEST_FILE, b"revert"),
        "native-drain" | "native-force-stop" => (operation, b""),
        _ => anyhow::bail!("unknown native operation"),
    };
    if value.is_empty() {
        fs::File::create_new(root.join(marker))?.sync_all()?;
    } else {
        use std::io::Write as _;
        let mut staged = tempfile::NamedTempFile::new_in(root)?;
        staged.write_all(value)?;
        staged.as_file().sync_all()?;
        staged.persist_noclobber(root.join(marker))?;
    }
    Ok(())
}

pub fn run(root: &Path) -> Result<()> {
    let runtime = NativeRuntime::open(root)?;
    runtime.verify_server()?;
    runtime.clear_ready()?;
    runtime.prune_committed()?;
    let home = runtime.server_home();
    let _instance = fuzukue_server_protocol::resident::server_lease(&home)?;
    let routes = runtime.routes_file();
    let mut settings = Settings::load_with_routes(&home, routes.as_deref())?;
    ensure!(
        settings.listen_address.is_loopback(),
        "native service needs a loopback primary listener"
    );
    let (windows_host, wsl_host) = settings.native_worker_hosts()?;
    let mut workers = NativeWorkers::start(&runtime, &windows_host, &wsl_host)?;
    settings.set_native_worker_routes(&runtime, &workers)?;
    verify_routes(&settings)?;
    workers.check_running()?;

    let workers = std::sync::Mutex::new(workers);
    let native = NativeService {
        root,
        publish_ready: &|address| runtime.publish_ready(address),
        check_workers: &|| {
            workers
                .lock()
                .map_err(|_| anyhow::anyhow!("Toryo runtime lock failed"))?
                .check_running()
        },
    };
    let service = run_service(home, settings, Some(&native));
    runtime.clear_ready()?;
    let mut workers = workers
        .into_inner()
        .map_err(|_| anyhow::anyhow!("Toryo runtime lock failed"))?;
    let force = root.join("native-force-stop");
    if force.is_file() {
        write_result(root, State::Interrupted)?;
        fs::remove_file(force)?;
        return Ok(());
    }
    service?;
    workers.drain(Duration::from_secs(60))?;
    drop(workers);
    let drain = root.join("native-drain");
    if drain.is_file() {
        fs::remove_file(drain)?;
    }
    let request = root.join(REQUEST_FILE);
    if request.is_file() {
        let result = (|| {
            let selected = fs::read_to_string(&request)?;
            let result = root.join(RESULT_FILE);
            if result.is_file() {
                fs::remove_file(result)?;
            }
            let _updater = match selected.trim() {
                "revert" => {
                    runtime.previous(toryo_core::update_channel::handoff::Operation::Revert)?
                }
                "" => runtime.update(runtime.offered_sequence()?)?,
                sequence => runtime.update(sequence.parse().context("invalid signed sequence")?)?,
            };
            Ok(())
        })();
        fs::remove_file(request)?;
        if let Err(error) = result {
            write_result(root, State::Failed)?;
            return Err(error);
        }
    }
    Ok(())
}

fn verify_routes(settings: &Settings) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        for route in settings.workspaces() {
            tokio::time::timeout(Duration::from_secs(8), async {
                if route.project_workspace.is_empty() {
                    route.agent(serde_json::json!({"op": "environment_info"}), "environment_ready").await?;
                } else {
                    route.agent(serde_json::json!({
                        "op": "list_files", "workspace": route.project_workspace, "relative_path": "",
                    }), "file_entries").await?;
                }
                Ok::<_, anyhow::Error>(())
            }).await.with_context(|| format!("Toryo route {} readiness timed out", route.name()))?
                .with_context(|| format!("validate Toryo route {}", route.name()))?;
        }
        Ok(())
    })
}

fn write_result(root: &Path, state: State) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut file, &state)?;
    file.as_file().sync_all()?;
    file.persist(root.join(RESULT_FILE))?;
    Ok(())
}
