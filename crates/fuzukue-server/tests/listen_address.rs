use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn configured_loopback_accepts_requests() {
    let home = tempfile::tempdir().unwrap();
    let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    fs::write(home.path().join("config.toml"), format!(r#"
port = {port}
listen_address = "127.0.0.1"
[models]
front = "fixture-front"
[toryo]
host = "unavailable-test-route"
distro = "absent"
user = "nobody"
bridge = "/no-toryo-server"
socket = "/no-toryo-socket"
owner_key_file = "no-toryo-key"
project_workspace = "no-toryo-workspace"
project_model = "fixture-worker"
"#)).unwrap();
    let mut server = Server(Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .args(["serve", "--home"]).arg(home.path())
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => break stream,
            Err(error) => {
                assert!(server.0.try_wait().unwrap().is_none(), "server exited before binding");
                assert!(Instant::now() < deadline, "server did not bind: {error}");
                thread::sleep(Duration::from_millis(50));
            }
        }
    };
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.write_all(b"{\"op\":\"list_threads\"}\n").unwrap();
    let mut response = String::new();
    BufReader::new(stream).read_line(&mut response).unwrap();
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_ne!(response["type"], "error", "{response}");
}
