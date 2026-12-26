use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};
use tokio::sync::mpsc;

#[cfg(unix)]
#[tokio::test]
async fn claude_with_no_tools_reads_stdin_and_reports_usage() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("claude");
    fs::write(
        &path,
        r#"#!/bin/sh
set -eu
test -z "${OPENROUTER_API_KEY-}${OPENAI_API_KEY-}"
test "$(cat)" = 'private message'
restricted= tools= model= effort=
while test $# -gt 0; do
    case "$1" in
        --restricted) restricted=1 ;;
        --tools) shift; test -z "$1"; tools=1 ;;
        --model) shift; model=$1 ;;
        --effort) shift; effort=$1 ;;
        *private*) exit 8 ;;
    esac
    shift
done
test "$restricted/$tools/$model/$effort" = '1/1/sonnet/high'
echo '{"is_error":false,"result":"ok","usage":{"input_tokens":2,"cache_creation_input_tokens":3,"cache_read_input_tokens":4,"output_tokens":5}}'
"#,
    )?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    let (tx, mut rx) = mpsc::channel(1);
    let backend = Backend::Claude(path);
    assert_eq!(
        backend
            .request("sonnet", "high", "private message", &tx)
            .await?,
        "ok"
    );
    assert_eq!(
        rx.try_recv()?,
        Event::Usage {
            input: 9,
            output: 5
        }
    );
    Ok(())
}

#[tokio::test]
async fn openrouter_sends_one_post_and_rejects_redirects_without_exposing_the_key() -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(3)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/chat/completions", listener.local_addr()?);
    let server = thread::spawn(move || -> Result<()> {
        for (status, data) in [
            (
                "200 OK",
                r#"{"choices":[{"finish_reason":"stop","message":{"content":"ok","reasoning":"hidden"}}],"usage":{"prompt_tokens":11,"completion_tokens":3}}"#,
            ),
            ("302 Found", "test-secret"),
        ] {
            let (mut socket, _) = listener.accept()?;
            let mut reader = BufReader::new(&socket);
            let mut headers = Vec::new();
            for line in reader.by_ref().lines() {
                let line = line?;
                if line.is_empty() {
                    break;
                }
                headers.push(line.to_ascii_lowercase());
            }
            assert!(headers[0].starts_with("post /chat/completions "));
            assert!(headers
                .iter()
                .any(|s| s == "authorization: bearer test-secret"));
            let n = headers
                .iter()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .parse()?;
            let mut bytes = vec![0; n];
            reader.read_exact(&mut bytes)?;
            let body: Value = serde_json::from_slice(&bytes)?;
            assert_eq!(body["messages"][0]["content"], "hello");
            assert_eq!(body["model"], "provider/name:free");
            assert_eq!(body["reasoning"]["effort"], "low");
            assert!(body.get("tools").is_none() && !body.to_string().contains("test-secret"));
            write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\nLocation: /next\r\nContent-Length: {}\r\n\r\n{data}", data.len())?;
        }
        Ok(())
    });
    let body = openrouter_body("provider/name:free", "low", "hello").to_string();
    let call = || post(&agent, &url, "test-secret", &body);
    let raw = call()?;
    assert_eq!(call().unwrap_err().to_string(), "OpenRouter HTTP 302");
    server.join().unwrap()?;
    let backend = Backend::OpenRouter(Default::default());
    let (tx, mut rx) = mpsc::channel(2);
    assert_eq!(backend.response(&raw, &tx).await?, "ok");
    assert_eq!(
        rx.try_recv()?,
        Event::Usage {
            input: 11,
            output: 3
        }
    );
    let truncated = br#"{"choices":[{"finish_reason":"length","message":{"content":"partial"}}],"usage":{"completion_tokens":10}}"#;
    assert!(backend.response(truncated, &tx).await.is_err());
    assert_eq!(
        rx.try_recv()?,
        Event::Usage {
            input: 0,
            output: 10
        }
    );
    Ok(())
}

#[test]
fn edits_require_reads_and_exact_excerpts() -> Result<()> {
    let worker = tempfile::tempdir()?;
    let path = worker.path().join("test.txt");
    fs::write(&path, "aa\r\nbb\r\n")?;
    let mut editor = editor::Editor::new(worker.path())?;
    let (tx, _) = mpsc::channel(4);
    let change =
        r#"{"reply":"done","edits":[{"path":"test.txt","before":"aa\nbb","after":"cc\ndd"}]}"#;
    assert!(editor.advance(change, &tx).is_err());
    assert!(!editor.prompt("task")?.contains("aa"));
    assert!(editor.advance(r#"{"read":["test.txt"]}"#, &tx)?.is_none());
    assert!(editor.prompt("task")?.contains("aa"));
    assert!(editor
        .advance(
            r#"{"reply":"oops","edits":[{"path":"test.txt","before":"b","after":"d"}]}"#,
            &tx
        )
        .is_err());
    assert_eq!(editor.advance(change, &tx)?.as_deref(), Some("done"));
    assert_eq!(fs::read_to_string(path)?, "cc\r\ndd\r\n");
    editor.advance(
        r#"{"reply":"new","edits":[{"path":"src/new.txt","before":"","after":"new"}]}"#,
        &tx,
    )?;
    assert_eq!(
        fs::read_to_string(worker.path().join("src/new.txt"))?,
        "new"
    );
    Ok(())
}

#[test]
fn does_not_follow_links_or_allow_private_paths() -> Result<()> {
    let worker = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let secret = outside.path().join("secret");
    fs::write(&secret, "original")?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), worker.path().join("link"))?;
        std::os::unix::fs::symlink(&secret, worker.path().join("leaf"))?;
    }
    let mut editor = editor::Editor::new(worker.path())?;
    let (tx, _) = mpsc::channel(4);
    for name in [
        "../escape",
        ".git/config",
        "a/.env",
        "/root",
        "a\\b",
        "c:/test",
        "a/./b",
        #[cfg(unix)]
        "link/secret",
        #[cfg(unix)]
        "leaf",
    ] {
        assert!(editor
            .advance(&json!({"read":[name]}).to_string(), &tx)
            .is_err());
        let write = json!({"reply":"x","edits":[{"path":name,"before":"","after":"x"}]});
        assert!(editor.advance(&write.to_string(), &tx).is_err());
    }
    assert_eq!(fs::read_to_string(secret)?, "original");
    Ok(())
}

#[test]
fn search_cannot_authorize_edits_and_diff_tracks_the_original_text() -> Result<()> {
    let worker = tempfile::tempdir()?;
    let root = worker.path();
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("target"))?;
    fs::write(root.join("src/code.txt"), "a\nneedle 鳥\n")?;
    fs::write(root.join(".hidden"), "needle hidden")?;
    fs::write(root.join("target/debug"), "needle generated")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join(".hidden"), root.join("copy"))?;
    let mut editor = editor::Editor::new(root)?;
    let (tx, _rx) = mpsc::channel(16);
    editor.advance(r#"{"search":"needle"}"#, &tx)?;
    let view = editor.prompt("task")?;
    assert!(view.contains("needle 鳥") && view.contains(r#""line":2"#));
    assert!(!view.contains("needle hidden") && !view.contains("needle generated"));
    let edit = r#"{"apply":[{"path":"src/code.txt","before":"needle","after":"middle"}]}"#;
    assert!(editor.advance(edit, &tx).is_err());
    editor.advance(r#"{"read":["src/code.txt"]}"#, &tx)?;
    editor.advance(edit, &tx)?;
    editor.advance(r#"{"apply":[{"path":"src/code.txt","before":"middle","after":"latest"},{"path":"new.txt","before":"","after":"new"}]}"#,&tx)?;
    editor.advance(r#"{"diff":"src/code.txt"}"#, &tx)?;
    let view = editor.prompt("task")?;
    assert!(view.contains("-needle 鳥") && view.contains("+latest 鳥"));
    editor.advance(r#"{"status":true}"#, &tx)?;
    let view = editor.prompt("task")?;
    assert!(view.contains(r#""src/code.txt":"modified""#));
    assert!(view.contains(r#""new.txt":"new""#));
    editor.advance(
        r#"{"apply":[{"path":"src/code.txt","before":"latest","after":"needle"}]}"#,
        &tx,
    )?;
    editor.advance(r#"{"status":true}"#, &tx)?;
    assert!(!editor
        .prompt("task")?
        .contains(r#""src/code.txt":"modified""#));
    assert!(editor.advance(r#"{"status":true}"#, &tx).is_err());
    assert_eq!(
        fs::read_to_string(root.join("src/code.txt"))?,
        "a\nneedle 鳥\n"
    );
    Ok(())
}

#[tokio::test]
async fn optional_worker_actions_are_denied_by_default() -> Result<()> {
    let worker = tempfile::tempdir()?;
    let (tx, _rx) = mpsc::channel(8);
    let config = crate::Config::demo();
    let mut access = tools::Access::new(&config, worker.path(), true)?;
    assert_eq!(access.decorate("plain"), "plain");
    for body in [
        r#"{"tool":"tests"}"#,
        r#"{"tool":"host"}"#,
        r#"{"relay":"message"}"#,
        r#"{"notes":true}"#,
    ] {
        assert!(access.consume(body, &tx).await.is_err());
    }
    assert!(
        !access
            .consume(r#"{"tool":"host","args":["x"]}"#, &tx)
            .await?
    );
    assert!(
        !access
            .consume(r#"{"reply":"done","edits":[]}"#, &tx)
            .await?
    );
    Ok(())
}

#[tokio::test]
async fn report_only_real_provider_charges_in_microdollars() -> Result<()> {
    let backend = Backend::OpenRouter(Default::default());
    let (tx, mut rx) = mpsc::channel(4);
    for cost in [json!(0.000238), json!(0), Value::Null, json!(-1)] {
        let response = json!({"choices":[{"finish_reason":"stop","message":{"content":"ok"}}],"usage":{"cost":cost}});
        backend
            .response(&serde_json::to_vec(&response)?, &tx)
            .await?;
    }
    assert_eq!(rx.try_recv()?, Event::Charge(238));
    assert_eq!(rx.try_recv()?, Event::Charge(0));
    assert!(rx.try_recv().is_err());
    Ok(())
}
