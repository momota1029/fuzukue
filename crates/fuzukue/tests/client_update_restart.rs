#![cfg(all(unix, feature = "fuzukue-client"))]

use std::{
    fs,
    io::Write as _,
    os::unix::fs::PermissionsExt as _,
    process::{Command, Stdio},
};

#[test]
fn client_update_restarts_through_the_client_entry_point() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let original = env!("CARGO_BIN_EXE_fuzukue-client");
    let executable = fixture.path().join("fuzukue-client");
    fs::copy(original, &executable)?;
    let key = fixture.path().join("public-key");
    // RFC 8032 test vector 1 public key.
    fs::write(
        &key,
        [
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ],
    )?;
    let initialized = Command::new(&executable)
        .env_remove("FUZUKUE_UPDATE_INSTALL")
        .args(["--initialize-client-update", "dogfood", "1"])
        .arg(key)
        .output()?;
    assert!(
        initialized.status.success(),
        "{}",
        String::from_utf8_lossy(&initialized.stderr)
    );

    let install = fixture.path().join("update-install");
    let state_file = install.join("state.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&state_file)?)?;
    let original_revision = state["current"]["client"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let revision = "0123456789abcdef0123456789abcdef01234567";
    let stale_revision = "fedcba9876543210fedcba9876543210fedcba98";
    assert_ne!(original_revision, revision);
    fs::create_dir_all(install.join("versions").join(stale_revision))?;
    state["sequence"] = 2.into();
    state["channel_revision"] = revision.into();
    state["previous"] = state["current"].clone();
    state["current"]["client"]["revision"] = revision.into();

    let stage = fixture.path().join("staged-client");
    let marker = fixture.path().join("restarted");
    fs::write(
        &stage,
        format!(
            r#"#!/bin/sh
set -eu
printf '%s' "$1" > "$2"
printf '%s' '{revision}' > "$FUZUKUE_CLIENT_UPDATE_READY"
for step in $(seq 1 100); do
    [ -e "$FUZUKUE_CLIENT_UPDATE_READY" ] || exit 0
    sleep 0.05
done
exit 1
"#
        ),
    )?;
    fs::set_permissions(&stage, fs::Permissions::from_mode(0o700))?;

    let address = "127.0.0.1:12345";
    let mut helper = Command::new(original)
        .env_remove("FUZUKUE_UPDATE_INSTALL")
        .arg("--finish-client-update")
        .arg(&executable)
        .arg(stage)
        .arg(serde_json::to_string(&state)?)
        .arg(address)
        .arg(&marker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    helper.stdin.take().unwrap().write_all(b"1")?;
    let result = helper.wait_with_output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"ready\n");
    assert_eq!(fs::read_to_string(marker)?, address);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(state_file)?)?,
        state
    );

    let versions = install.join("versions");
    assert_eq!(fs::read_dir(&versions)?.count(), 1);
    let backup = versions
        .join(original_revision)
        .join("client/fuzukue-client");
    assert_eq!(fs::metadata(&backup)?.len(), fs::metadata(original)?.len());
    Ok(())
}
