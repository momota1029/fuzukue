use anyhow::{bail, ensure, Context, Result};
use fuzukue_server_protocol::{
    server_home::{default_home, USER_HOME_VAR},
    Request, Response, RunningWorkQuery,
};
#[path = "status/settings.rs"]
mod settings;
use ring::hmac;
use std::{ffi::OsString, net::Ipv4Addr, path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

const USAGE: &str = "Usage: toryo status [--job JOB_ID] [--language LANGUAGE] [--port PORT] [--owner-key-file PATH]\n\
    Discovers the port and default Toryo owner key from fuzukue-server settings.\n\
    TORYO_OWNER_KEY_FILE can override the key path.";
const MAX_REPLY: u64 = 8 * 1024 * 1024;

pub async fn run(args: &[OsString]) -> Result<()> {
    if args == ["--help"] || args == ["-h"] {
        println!("{USAGE}");
        return Ok(());
    }
    let mut query = RunningWorkQuery::default();
    let mut port = None;
    let mut key_file = std::env::var_os("TORYO_OWNER_KEY_FILE").map(PathBuf::from);
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| USAGE)?;
        let text = || value.to_str().context("Status options require UTF-8");
        match flag.to_str() {
            Some("--job") => query.job_id = Some(text()?.to_owned()),
            Some("--language") => query.language = Some(text()?.to_owned()),
            Some("--port") => port = Some(text()?.parse().context("Invalid fuzukue-server port")?),
            Some("--owner-key-file") => key_file = Some(PathBuf::from(value)),
            _ => bail!("{USAGE}"),
        }
    }
    let (port, key_file) = match (port, key_file) {
        (Some(port), Some(key)) => (port, key),
        (port, key) => {
            let user_home = PathBuf::from(
                std::env::var_os(USER_HOME_VAR).context("Cannot locate the home directory")?,
            );
            let home = default_home(&user_home)?;
            let routes = std::env::var_os("FUZUKUE_ENVIRONMENT_ROUTES").map(PathBuf::from);
            settings::resolve(&home, routes.as_deref(), port, key)?
        }
    };
    let key = tokio::fs::read_to_string(key_file)
        .await
        .context("Cannot read the Toryo owner key file")?;
    let key = key.trim_start_matches('\u{feff}').trim();
    ensure!(!key.is_empty(), "The Toryo owner key file is empty");
    let mut stream = BufReader::new(
        TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .context("Cannot connect to the local fuzukue-server")?,
    );
    let nonce = match timeout(
        Duration::from_secs(10),
        exchange(&mut stream, Request::RunningWorkChallenge),
    )
    .await??
    {
        Response::RunningWorkChallenge { nonce } => nonce,
        Response::Error { message, .. } => bail!("{message}"),
        _ => bail!("fuzukue-server did not issue a status challenge"),
    };
    let proof = hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes()),
        &query.proof_message(&nonce),
    );
    let language_override = query.language.clone();
    let specific = query.job_id.is_some();
    let response = exchange(
        &mut stream,
        Request::RunningWorkStatus {
            query,
            proof: proof.as_ref().to_vec(),
        },
    )
    .await?;
    let report = match response {
        Response::RunningWorkStatus { report } => report,
        Response::Error { message, .. } => bail!("{message}"),
        _ => bail!("Unexpected running-work status response"),
    };
    if report.jobs.is_empty() && report.unavailable.is_empty() {
        let language = if report.language.is_empty() {
            language_override.as_deref().unwrap_or("en")
        } else {
            &report.language
        };
        println!(
            "{}",
            match (
                fuzukue_server_protocol::is_japanese_running_work(language),
                specific
            ) {
                (true, true) => "指定された実行中のジョブは見つかりません。",
                (true, false) => "実行中のジョブはありません。",
                (false, true) => "No matching running job.",
                (false, false) => "No running jobs.",
            }
        );
    }
    for job in &report.jobs {
        println!("{} [{}]\n{}", job.job_id, job.host, job.summary);
    }
    for failure in &report.unavailable {
        let location = failure.job_id.as_deref().unwrap_or(&failure.host);
        eprintln!("{location} — {}", failure.reason);
    }
    if report.jobs.is_empty() && !report.unavailable.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

async fn exchange(stream: &mut BufReader<TcpStream>, request: Request) -> Result<Response> {
    let mut frame = serde_json::to_vec(&request)?;
    frame.push(b'\n');
    stream.get_mut().write_all(&frame).await?;
    frame.clear();
    stream.take(MAX_REPLY).read_until(b'\n', &mut frame).await?;
    ensure!(
        frame.ends_with(b"\n"),
        "fuzukue-server closed without a complete status response"
    );
    Ok(serde_json::from_slice(&frame)?)
}
