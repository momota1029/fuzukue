use super::{job_dir, repo, result};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;
use std::{env, fs};
use toryo_core::*;

const FIXTURE: &str = "toryo-network-probe.json";
const FIXTURE_TEST: &str = "macos_native::loopback_fixture";
const FIXTURE_ENTERED: &str = "TORYO_MACOS_LOOPBACK_FIXTURE_ENTERED";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

#[test]
fn macos_seatbelt_grants_stay_with_the_reviewed_directory() {
    let temp = tempfile::tempdir().unwrap();
    let owner = "owner".into();
    let core = ToryoCore::open(temp.path().join("management")).unwrap();
    let project = temp.path().join("project");
    let other = temp.path().join("other");
    repo(&project);
    repo(&other);

    let Err(Error::WorkspaceApprovalRequired(id)) =
        core.open_directory(&owner, &project, false, None)
    else {
        panic!("an offline Seatbelt workspace needs its own review");
    };
    let review = core.workspace_execution(&owner, &id, Mode::Writable).unwrap();
    assert_eq!(review.policy.runner, "macos-seatbelt");
    assert!(review.approval_required && !review.approved && review.policy.unavailable.is_none());
    core.approve_weak_isolation(&owner, &"approve".into(), &id, &review.policy).unwrap();
    assert_eq!(core.open_directory(&owner, &project, false, None).unwrap().id, id);
    let Err(Error::WorkspaceApprovalRequired(second)) =
        core.open_directory(&owner, &other, false, Some(&id))
    else {
        panic!("a template cannot approve a different folder");
    };
    assert_ne!(second, id);
    assert_eq!(core.get_workspace(&owner, &second).unwrap().state, WorkspaceState::Closed);
    assert!(!core.workspace_execution(&owner, &second, Mode::Writable).unwrap().approved);
}

#[test]
#[ignore = "requires native macOS CI with a reachable non-loopback TCP endpoint"]
fn macos_network_off() {
    assert_network("off", false, false);
}

#[test]
#[ignore = "requires native macOS CI with a reachable non-loopback TCP endpoint"]
fn macos_network_local_only() {
    assert_network("local-only", false, true);
}

#[test]
#[ignore = "requires native macOS CI with a reachable non-loopback TCP endpoint"]
fn macos_network_full() {
    assert_network("full", true, false);
}

fn assert_network(label: &str, allow_network: bool, allow_local_connections: bool) {
    let local_reachable = allow_network || allow_local_connections;
    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let root = temp.path().join("repo");
    repo(&root);

    let host_ipv4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let host_ipv6 = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let host = [
        host_ipv4.local_addr().unwrap(),
        host_ipv6.local_addr().unwrap(),
    ];
    for (address, listener) in host.into_iter().zip([&host_ipv4, &host_ipv6]) {
        connect(address).expect("host loopback must be reachable outside the sandbox");
        listener.accept().unwrap();
    }
    let ordinary: SocketAddr = env::var("TORYO_TEST_OUTBOUND_ADDRESS")
        .expect("set a reachable non-loopback TCP endpoint")
        .parse()
        .unwrap();
    assert!(!ordinary.ip().is_loopback() && !ordinary.ip().is_unspecified());
    connect(ordinary).expect("ordinary destination must be reachable outside the sandbox");

    fs::write(
        root.join(FIXTURE),
        serde_json::to_vec(&(host, ordinary)).unwrap(),
    )
    .unwrap();

    let owner = "owner".into();
    let settings = RunSettings {
        allow_network,
        allow_local_connections,
        ..RunSettings::default()
    };
    let mode = Mode::Writable;
    let core = ToryoCore::open(&management).unwrap();
    let ws = core
        .register_workspace(&owner, &"register".into(), &root, settings.clone())
        .unwrap()
        .accepted
        .id;
    let execution = core.workspace_execution(&owner, &ws, mode).unwrap();
    assert_eq!(execution.policy.runner, "macos-seatbelt");
    assert_eq!(execution.policy.unavailable, None);
    assert_eq!(
        execution.policy.allow_local_connections,
        allow_local_connections
    );
    assert_eq!(execution.policy.allow_network, allow_network);
    assert_eq!(
        execution.policy.capabilities.network_isolation,
        !local_reachable
    );
    assert!(execution.approval_required && !execution.approved);
    let disclosure = &execution
        .policy
        .controls
        .iter()
        .find(|report| report.control == "IP loopback")
        .unwrap()
        .reason;
    if local_reachable {
        assert!(disclosure.contains("Mac host's loopback interface"));
        assert!(disclosure.contains("proxy could relay traffic outward"));
    } else {
        assert!(disclosure.contains("test servers started by the job"));
    }
    assert_eq!(
        core.open_workspace(&owner, &"open-unapproved".into(), &ws),
        Err(Error::WorkspaceApprovalRequired(ws.clone()))
    );
    let mut other_policy = execution.policy.clone();
    other_policy.allow_local_connections = !allow_local_connections;
    assert_eq!(
        core.approve_weak_isolation(&owner, &"stale".into(), &ws, &other_policy),
        Err(Error::SandboxUnavailable)
    );
    core.approve_weak_isolation(&owner, &"approve".into(), &ws, &execution.policy)
        .unwrap();
    drop(core);

    let core = ToryoCore::open(&management).unwrap();
    assert_eq!(core.get_workspace(&owner, &ws).unwrap().settings, settings);
    let restored = core.workspace_execution(&owner, &ws, mode).unwrap();
    assert_eq!(restored.policy, execution.policy);
    assert!(restored.approved);
    core.open_workspace(&owner, &"open".into(), &ws).unwrap();
    let input = core.observe_workspace(&owner, &ws).unwrap();
    let executable = env::current_exe().unwrap();
    let job = core
        .submit_command(
            &owner,
            &"probe".into(),
            &ws,
            &input.id,
            Command {
                argv: vec![
                    executable.to_str().unwrap().into(),
                    FIXTURE_TEST.into(),
                    "--exact".into(),
                    "--ignored".into(),
                    "--nocapture".into(),
                ],
                cwd: Default::default(),
                mode,
                placement: Placement::Auto,
                timeout: 8000,
            },
        )
        .unwrap()
        .accepted
        .id;
    let completed = result(&core, &owner, &job);
    let dir = job_dir(&management, &job);
    let stdout = fs::read_to_string(dir.join("stdout")).unwrap_or_default();
    let stderr = fs::read_to_string(dir.join("stderr")).unwrap_or_default();
    println!(
        "macOS network profile {label}: {:?}\n{stdout}{stderr}",
        completed.end
    );
    assert!(
        stdout.lines().any(|line| line == FIXTURE_ENTERED),
        "{label}: loopback fixture did not start"
    );
    assert_eq!(completed.end, JobEnd::Exit(0));
    for (destination, reachable) in [
        ("job-local IPv4 loopback", local_reachable),
        ("job-local IPv6 loopback", local_reachable),
        ("host IPv4 loopback", local_reachable),
        ("host IPv6 loopback", local_reachable),
        ("ordinary network destination", allow_network),
    ] {
        let status = if reachable { "connected" } else { "denied" };
        assert!(
            stdout.contains(&format!("{destination}: {status}")),
            "{label}: expected {destination} to be {status}"
        );
    }
}

#[test]
#[ignore = "invoked inside the tested sandbox"]
fn loopback_fixture() {
    println!("{FIXTURE_ENTERED}");
    let (host, ordinary): ([SocketAddr; 2], SocketAddr) =
        serde_json::from_slice(&fs::read(FIXTURE).unwrap()).unwrap();
    for address in host {
        let family = if address.is_ipv4() { "IPv4" } else { "IPv6" };
        observe(
            &format!("job-local {family} loopback"),
            job_local(address.ip()),
        );
        observe(&format!("host {family} loopback"), connect(address));
    }
    observe("ordinary network destination", connect(ordinary));
}

fn job_local(ip: IpAddr) -> io::Result<()> {
    let listener = TcpListener::bind((ip, 0))?;
    connect(listener.local_addr()?)
}

fn connect(address: SocketAddr) -> io::Result<()> {
    TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).map(drop)
}

fn observe(destination: &str, result: io::Result<()>) {
    match result {
        Ok(()) => println!("{destination}: connected"),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            println!("{destination}: denied ({error})");
        }
        Err(error) => println!("{destination}: failed ({error})"),
    }
}
