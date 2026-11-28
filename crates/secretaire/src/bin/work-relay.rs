//! A single-route, explicitly driven worker for work protocol v1.
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, ensure, Context, Result};
use chrono::Utc;
use secretaire::work_protocol::{Capture, GitRepo, Oid, Payload, Route, Session, Stream};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    route: Route,
    state: PathBuf,
    git_dir: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_RECURSIVE_SUBMODULES", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", "protocol.ext.allow=never", "-c", "fetch.recurseSubmodules=false"]);
    for key in ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_NAMESPACE"] {
        cmd.env_remove(key);
    }
    let output = cmd.args(args).stdin(Stdio::null()).output().context("start git")?;
    ensure!(output.status.success(), "git {} failed ({})", args[0], output.status);
    ensure!(output.stdout.len() <= 8192, "git output exceeds limit");
    Ok(String::from_utf8(output.stdout)?)
}

fn capture(config: &Config, stream: Stream) -> Result<Capture> {
    let branch = config.route.branch(stream);
    let destination = config.route.destination();
    let remote = git(&config.git_dir, &["ls-remote", "--refs", "--", destination, &branch])?;
    if remote.is_empty() {
        return Ok(Capture::Missing);
    }
    let lines: Vec<_> = remote.lines().collect();
    ensure!(lines.len() == 1, "ambiguous remote ref");
    let (oid, name) = lines[0].split_once('\t').context("invalid remote ref")?;
    ensure!(name == branch, "unexpected remote ref");
    Oid::parse(oid)?;
    let snapshot = format!("refs/fuzukue/relay-capture/{stream}");
    let refspec = format!("+{branch}:{snapshot}");
    git(&config.git_dir, &["fetch", "--no-tags", "--no-write-fetch-head", "--refmap=", "--",
        destination, &refspec])?;
    let actual = git(&config.git_dir, &["rev-parse", "--verify", &snapshot])?;
    Ok(Capture::Present(Oid::parse(actual.trim())?))
}

fn observe(config: &Config, session: &mut Session, repo: &GitRepo, stream: Stream) -> Result<()> {
    let result = session.observe(repo, stream, &capture(config, stream)?, Utc::now())?;
    if let Some(issue) = result.quarantine {
        bail!("stream quarantined: {}", issue.reason);
    }
    ensure!(!result.deferred, "stream observation deferred; retry sync");
    Ok(())
}

fn sync(config: &Config, session: &mut Session) -> Result<()> {
    let repo = GitRepo::new(&config.git_dir);
    observe(config, session, &repo, Stream::Worker)?;
    observe(config, session, &repo, Stream::Desk)?;
    session.queue_ack(Utc::now())?;
    while let Some(plan) = session.prepare_publish(&repo)? {
        // The trusted local configuration authorizes this single route.
        session.publish(&repo, &plan, |candidate| {
            ensure!(candidate.route() == &config.route, "unconfigured route");
            Ok(())
        })?;
        observe(config, session, &repo, Stream::Worker)?;
    }
    Ok(())
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let config_path = args.next().context("usage: work-relay CONFIG sync|inbox|delivered ID|send OPERATION_ID")?;
    let command = args.next().context("missing command")?;
    let config: Config = serde_json::from_slice(&std::fs::read(config_path)?).context("read trusted relay config")?;
    config.route.validate()?;
    let mut session = Session::open(&config.state, config.route.clone(), Stream::Worker)?;
    match command.as_str() {
        "sync" => {
            ensure!(args.next().is_none(), "unexpected argument");
            sync(&config, &mut session)?;
        }
        "inbox" => {
            ensure!(args.next().is_none(), "unexpected argument");
            for receipt in session.unread() {
                println!("{}", serde_json::to_string(receipt)?);
            }
        }
        "delivered" => {
            let id = args.next().context("missing event ID")?;
            ensure!(args.next().is_none(), "unexpected argument");
            session.mark_delivered(&id)?;
        }
        "send" => {
            let id = args.next().context("missing operation ID")?;
            ensure!(args.next().is_none(), "unexpected argument");
            let mut input = String::new();
            io::stdin().take(65537).read_to_string(&mut input)?;
            ensure!(input.len() <= 65536, "payload exceeds size limit");
            let payload: Payload = serde_json::from_str(&input).context("invalid payload")?;
            ensure!(matches!(payload, Payload::Report(_) | Payload::Heartbeat(_) | Payload::DecisionRequest(_)),
                "worker may send only report, heartbeat or decision_request");
            let event = session.queue(&id, Utc::now(), payload)?;
            println!("{}", serde_json::to_string(&event)?);
        }
        _ => bail!("unknown command"),
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secretaire::work_protocol::{Assignment, DecisionOption, DecisionReply, DecisionRequest, Heartbeat, Report};

    fn init(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        assert!(Command::new("git").args(["init", "--bare", "-q"])
            .current_dir(path).status().unwrap().success());
    }

    #[test]
    fn relay_round_trip_restart_retry_and_route_binding() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let remote = temp.path().join("remote.git");
        let worker_git = temp.path().join("worker.git");
        let desk_git = temp.path().join("desk.git");
        init(&remote);
        init(&worker_git);
        init(&desk_git);
        let route = Route::new("test", remote.to_str().unwrap(), "scope", "run", true)?;
        let cfg = Config { route: route.clone(), state: temp.path().join("worker.json"), git_dir: worker_git };
        let desk_cfg = Config { route: route.clone(), state: temp.path().join("desk.json"), git_dir: desk_git };
        let desk_repo = GitRepo::new(&desk_cfg.git_dir);
        let mut desk = Session::open(&desk_cfg.state, route.clone(), Stream::Desk)?;
        observe(&desk_cfg, &mut desk, &desk_repo, Stream::Desk)?;
        let assignment = desk.queue("assignment", Utc::now(), Payload::Assignment(Assignment {
            task_id: "example".into(), repositories: vec![], scope: "external data".into(),
            acceptance: vec![], heartbeat_seconds: 60, verification_policy: "review".into(),
        }))?;
        let plan = desk.prepare_publish(&desk_repo)?.unwrap();
        desk.publish(&desk_repo, &plan, |_| Ok(()))?;
        observe(&desk_cfg, &mut desk, &desk_repo, Stream::Desk)?;

        let mut worker = Session::open(&cfg.state, route.clone(), Stream::Worker)?;
        sync(&cfg, &mut worker)?;
        assert_eq!(worker.unread().next().unwrap().event.id, assignment.id);
        drop(worker);
        let mut worker = Session::open(&cfg.state, route.clone(), Stream::Worker)?;
        sync(&cfg, &mut worker)?;
        assert_eq!(worker.unread().count(), 1);
        worker.mark_delivered(&assignment.id)?;
        worker.mark_delivered(&assignment.id)?;
        assert_eq!(worker.unread().count(), 0);
        let report = Payload::Report(Report { summary: "done".into(), artifacts: vec![],
            verified: vec![], unverified: vec![], remaining: vec![] });
        let first = worker.queue("report-1", Utc::now(), report.clone())?;
        assert_eq!(worker.queue("report-1", Utc::now(), report)?.id, first.id);
        worker.queue("heartbeat-1", Utc::now(), Payload::Heartbeat(Heartbeat {
            state: "working".into(), progress: None,
        }))?;

        let request = worker.queue("decision-1", Utc::now(), Payload::DecisionRequest(DecisionRequest {
            question: "Choose".into(),
            options: vec![DecisionOption { id: "yes".into(), label: "Yes".into() }],
            recommended: Some("yes".into()), blocking: true, context_event: Some(first.id.clone()),
        }))?;

        // A server hook makes the publication fail after durable enqueue.
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            let hook = remote.join("hooks/pre-receive");
            std::fs::write(&hook, "#!/bin/sh\nexit 1\n")?;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
            assert!(sync(&cfg, &mut worker).is_err());
            std::fs::remove_file(hook)?;
        }
        drop(worker);
        let mut worker = Session::open(&cfg.state, route.clone(), Stream::Worker)?;
        sync(&cfg, &mut worker)?;
        sync(&cfg, &mut worker)?;
        observe(&desk_cfg, &mut desk, &desk_repo, Stream::Worker)?;
        let events: Vec<_> = desk.unread().map(|r| r.event.id.clone()).collect();
        assert_eq!(events.iter().filter(|id| **id == first.id).count(), 1);
        assert_eq!(events.len(), 3);
        let reply = desk.queue("reply-1", Utc::now(), Payload::DecisionReply(DecisionReply {
            request_id: request.id, option_id: "yes".into(), note: None, corrects: None,
        }))?;
        let plan = desk.prepare_publish(&desk_repo)?.unwrap();
        desk.publish(&desk_repo, &plan, |_| Ok(()))?;
        observe(&desk_cfg, &mut desk, &desk_repo, Stream::Desk)?;
        sync(&cfg, &mut worker)?;
        assert_eq!(worker.unread().next().unwrap().event.id, reply.id);
        drop(worker);
        let wrong = Route::new("test", remote.to_str().unwrap(), "scope", "other", true)?;
        assert!(Session::open(&cfg.state, wrong, Stream::Worker).is_err());
        Ok(())
    }
}
