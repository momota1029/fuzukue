use std::{net::SocketAddr, time::Duration};

use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use tokio::{process::Command, time::timeout};

use super::{endpoint, validate_node, Peer};

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Whois {
    node: Node,
    user_profile: User,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Node {
    #[serde(rename = "StableID")]
    stable_id: String,
    addresses: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct User {
    login_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "Self")]
    own: OwnNode,
}

#[derive(Deserialize)]
struct OwnNode {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "TailscaleIPs")]
    ips: Vec<std::net::IpAddr>,
}

fn command() -> Result<Command> {
    #[cfg(windows)]
    {
        use std::{os::windows::process::CommandExt, path::PathBuf};
        let exe = PathBuf::from(
            std::env::var_os("ProgramFiles").context("Program Files is unavailable")?,
        )
        .join("Tailscale")
        .join("tailscale.exe");
        ensure!(exe.is_file(), "The Tailscale CLI is unavailable");
        let mut cli = std::process::Command::new(exe);
        cli.creation_flags(0x08000000); // CREATE_NO_WINDOW
        Ok(Command::from(cli))
    }
    #[cfg(not(windows))]
    Ok(Command::new("tailscale"))
}

async fn query(args: &[&str]) -> Result<Vec<u8>> {
    let output = timeout(
        Duration::from_secs(3),
        command()?.args(args).kill_on_drop(true).output(),
    )
    .await
    .context("Tailscale identity query timed out")?
    .context("Tailscale identity query could not run")?;
    ensure!(
        output.status.success(),
        "Tailscale could not resolve node identity"
    );
    Ok(output.stdout)
}

pub async fn authenticate(address: SocketAddr) -> Result<Peer> {
    endpoint(address)?;
    parse_peer(
        address,
        &query(&["whois", "--json", &address.to_string()]).await?,
    )
}

fn parse_peer(address: SocketAddr, bytes: &[u8]) -> Result<Peer> {
    let result: Whois = serde_json::from_slice(bytes).context("Incomplete Tailscale identity")?;
    ensure!(
        result
            .node
            .addresses
            .iter()
            .any(|candidate| candidate == &format!("{}/32", address.ip())),
        "Tailscale did not resolve a device owning the socket IP"
    );
    let peer = Peer {
        node: result.node.stable_id,
        login: result.user_profile.login_name,
    };
    peer.validate()?;
    Ok(peer)
}

pub async fn check_local(address: SocketAddr, node: &str) -> Result<()> {
    endpoint(address)?;
    validate_node(node)?;
    let status: Status = serde_json::from_slice(&query(&["status", "--json"]).await?)
        .context("Incomplete local Tailscale identity")?;
    ensure!(
        status.backend_state == "Running"
            && status.own.id == node
            && status.own.ips.contains(&address.ip()),
        "Socket address does not belong to the configured local Tailscale node"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whois_requires_stable_id_login_and_direct_address() {
        let address = "100.64.0.42:49964".parse().unwrap();
        let json = serde_json::json!({
            "Node": {"ID": 33, "StableID": "test-ZnO", "Addresses": ["100.64.0.42/32"]},
            "UserProfile": {"LoginName": "zno@example.test"}
        });
        let parse =
            |value: &serde_json::Value| parse_peer(address, &serde_json::to_vec(value).unwrap());
        assert_eq!(parse(&json).unwrap().node, "test-ZnO");
        for (field, value) in [
            ("/Node/StableID", serde_json::json!("")),
            ("/Node/Addresses", serde_json::json!(["100.64.0.0/24"])),
            ("/UserProfile/LoginName", serde_json::json!("")),
        ] {
            let mut malformed = json.clone();
            *malformed.pointer_mut(field).unwrap() = value;
            assert!(parse(&malformed).is_err(), "{field}");
        }
    }
}
