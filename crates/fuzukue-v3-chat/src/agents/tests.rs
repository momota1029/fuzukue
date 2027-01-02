//! A deterministic CLI fixture exercises the full worker protocol. The
//! verifier runs the fixture's real unittest suite, never the user's project.
use super::*;
use std::{fs, os::unix::fs::PermissionsExt};
use tempfile::TempDir;

const CLI: &str = r#"#!/usr/bin/env python3
from pathlib import Path
import os, json, sys, subprocess
args = sys.argv[1:]
if args == ["exec", "--help"]:
    print("--json\n--output-last-message\n--no-subagents")
    sys.exit()
def opt(name):
    return args[args.index(name)+1]
def log(message):
    with Path(__file__).with_name("log").open("a") as out:
        print(message, file=out)
assert not {"OPENROUTER_API_KEY", "ANTHROPIC_API_KEY"} & os.environ.keys()
code = Path("answer.py")
if args[0] == "sandbox":
    assert "sandbox_workspace_write.network_access=false" in args
    assert not {"OPENAI_API_KEY", "CODEX_API_KEY", "GH_TOKEN"} & os.environ.keys()
    argv = args[args.index("--")+1:]
    assert Path(argv[0]).is_absolute() and "unittest" in argv
    assert Path.cwd().name.startswith("fuzukue-job-")
    assert not Path("temp.result").exists()
    Path("temp.result").touch()
    log("test " + code.read_text().strip())
    sys.exit(subprocess.run(argv).returncode)
assert "--json" in args and not any("mcp_servers" in a for a in args)
prompt = sys.stdin.read()
packet = json.loads(prompt.splitlines()[-1])
model = opt("--model")
assert ('service_tier="fast"' in args) == model.startswith("fast-")
if opt("--sandbox") == "read-only":
    assert not code.exists() and "features.shell_tool=false" in args
    phase = packet["stage"]["phase"]
    log(phase+" "+model)
    msg = packet["input"]["message"]
    if phase == "review":
        assert model == "inspector"
        if json.loads(msg)["request"] == "scoped":
            assert json.loads(msg)["office"]["areas"] == ["answer.py"]
        approved = "+answer = 42" in json.loads(msg)["diff"] and json.loads(msg)["request"] != "reject"
        result = dict(approved=approved,findings="" if approved else "use 42")
    elif phase == "dispatch":
        assert "[decision]" in prompt
        if json.loads(msg)["request"]["message"] == "speed":
            result = dict(reply="", tasks=[dict(task="verify speed", choice=0)])
        elif json.loads(msg)["request"]["message"] == "scoped":
            assert json.loads(msg)["request"]["office"]["bulletin"] == "docs"
            result = dict(reply="",tasks=[dict(task=t,choice=0,paths=["answer.py"]) for t in ["one","two"]])
        else:
            result = dict(reply="",tasks=[dict(task=t,choice=0) for t in ["A","B"]])
    else:
        assert phase == "respond" and (msg == "which" or json.loads(msg)["request"]["message"] == "speed")
        result = dict(reply="1")
    response = json.dumps(result)
else:
    assert opt("--sandbox") == "workspace-write" and "--add-dir" not in args
    assert "sandbox_workspace_write.network_access=false" in args
    msg = packet["message"]
    task = json.loads(msg)["assignment"] if msg.startswith("{") else msg
    log(task+" "+model)
    if task in ("A", "B"):
        payload = json.loads(msg)
        board = payload["board"]
        assert board == json.loads(Path(".git/fuzukue-board.json").read_text())
        assert {entry["task"] for entry in board} == {"A", "B"}
        assert board[payload["worker_id"]]["state"] == "running"
    if task == "one\ntwo":
        assert json.loads(msg)["office"]["areas"] == ["answer.py"]
        assert json.loads(msg)["paths"] == ["answer.py"]
    if task == "競合修復":
        assert "<<<<<<< " in code.read_text()
    if task == "レビュー指摘の修正":
        assert json.loads(msg)["issue"] == "use 42"
    if task in ("A", "B", "first", "fail", "reject", "broken"):
        answer = 1 if task == "A" else 2
    elif task in ("テスト失敗の修正", "競合修復"):
        answer = 4 if json.loads(msg)["original_request"] == "broken" else 3
    else:
        answer = 42
    code.write_text("answer = %d\n" % answer)
    if task == "fail":
        sys.exit(1)
    response = "done"
Path(opt("--output-last-message")).write_text(response)
print(json.dumps(dict(type="turn.completed",usage=dict(input_tokens=7,output_tokens=3))))
"#;

fn setup() -> Result<(TempDir, TempDir, Config)> {
    setup_with_cli(CLI)
}

fn setup_with_cli(script: &str) -> Result<(TempDir, TempDir, Config)> {
    let dir = tempfile::tempdir()?;
    let cli = dir.path().join("codex");
    fs::write(&cli, script)?;
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
    let repo = crate::isolated::tests::python_fixture()?;
    let config = Config::codex(cli)
        .with_recovery(dir.path().join("backups"))
        .with_slots(1)?
        .with_access(
            PermissionMode::Auto,
            vec![("repo".into(), repo.path().to_owned())],
        );
    Ok((dir, repo, config))
}

fn run() -> AgentRun {
    AgentRun {
        model: "processor".into(),
        workers: 1,
        verify: true,
        reviewer: "inspector".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn independent_conflict_repair_then_review_and_reverification() -> Result<()> {
    let (dir, repo, config) = setup()?;
    let (tx, mut rx) = mpsc::channel(64);
    let (output, pending) = prepare(
        config,
        text("split".into()),
        tx,
        Some(AgentRun {
            workers: 2,
            ..run()
        }),
    )
    .await?;
    let mut usage = (0, 0);
    while let Some(event) = rx.recv().await {
        if let Event::Usage { input, output } = event {
            usage.0 += input;
            usage.1 += output;
        }
    }
    assert_eq!(usage, (7 * 7, 3 * 7));
    let log = fs::read_to_string(dir.path().join("log"))?;
    assert!(log.ends_with("競合修復 processor\ntest answer = 3\nreview inspector\nレビュー指摘の修正 processor\ntest answer = 42\nreview inspector\n"),"{log}");
    assert!(output.reply.contains("検査合格") && output.reply.contains("承認"));
    let code = repo.path().join("answer.py");
    assert_eq!(fs::read_to_string(&code)?, "answer = 0\n");
    pending.unwrap().apply(repo.path())?;
    assert_eq!(fs::read_to_string(code)?, "answer = 42\n");
    assert!(!repo.path().join("temp.result").exists());
    Ok(())
}

#[tokio::test]
async fn test_failure_gets_one_repair_and_real_rerun() -> Result<()> {
    let (dir, repo, config) = setup()?;
    let (tx, _rx) = mpsc::channel(64);
    let (_, pending) = prepare(
        config,
        text("first".into()),
        tx,
        Some(AgentRun {
            reviewer: String::new(),
            ..run()
        }),
    )
    .await?;
    assert_eq!(
        fs::read_to_string(dir.path().join("log"))?,
        "first processor\ntest answer = 2\nテスト失敗の修正 processor\ntest answer = 3\n"
    );
    pending.unwrap().apply(repo.path())?;
    assert_eq!(
        fs::read_to_string(repo.path().join("answer.py"))?,
        "answer = 3\n"
    );
    Ok(())
}

#[tokio::test]
async fn recovery_on_worker_error_conflict_and_late_live_edit() -> Result<()> {
    for (task, workers) in [("fail", 1), ("split", 2), ("edit", 1)] {
        let (dir, repo, config) = setup()?;
        let (tx, _rx) = mpsc::channel(64);
        let result = prepare(
            config,
            text(task.into()),
            tx,
            Some(AgentRun {
                workers,
                verify: false,
                reviewer: String::new(),
                ..run()
            }),
        )
        .await;
        let code = repo.path().join("answer.py");
        let error = if task == "edit" {
            let (_, pending) = result?;
            fs::write(&code, "answer = 99\n")?;
            pending.unwrap().apply(repo.path()).unwrap_err()
        } else {
            result.err().context("expected preparation to fail")?
        };
        assert!(error.to_string().contains("保管"), "{error:#}");
        assert_eq!(
            fs::read_to_string(&code)?,
            if task == "edit" {
                "answer = 99\n"
            } else {
                "answer = 0\n"
            }
        );
        let saved = fs::read_dir(dir.path().join("backups"))?
            .next()
            .unwrap()?
            .path();
        assert!(saved.join("base.txt").is_file());
        assert!(fs::read_to_string(saved.join("worker-1.patch"))?.contains("answer = "));
        assert_eq!(saved.join("worker-2.patch").exists(), workers == 2);
        assert_eq!(saved.join("integrated.patch").exists(), task == "edit");
    }
    Ok(())
}

#[tokio::test]
async fn fast_is_scoped_to_the_selected_role() -> Result<()> {
    let (_dir, _repo, config) = setup()?;
    for (front, processor) in [(true, false), (false, true)] {
        let (tx, mut rx) = mpsc::channel(64);
        let run = AgentRun {
            front: if front { "fast-desk" } else { "desk" }.into(),
            front_fast: front,
            model: if processor { "fast-worker" } else { "worker" }.into(),
            fast: processor,
            workers: 2,
            ..Default::default()
        };
        let (output, _) = prepare(config.clone(), text("speed".into()), tx, Some(run)).await?;
        assert_eq!(output.reply, "1");
        let mut assigned = false;
        while let Some(event) = rx.recv().await {
            if let Event::Assign(tasks) = event {
                assert_eq!(tasks.len(), 1);
                assert_eq!(tasks[0].fast, processor);
                assigned = true;
            }
        }
        assert!(assigned);
    }
    Ok(())
}

#[tokio::test]
async fn economy_and_stateless_route_preserve_usage() -> Result<()> {
    let (dir, _repo, config) = setup()?;
    let result = route(config.clone(), Model::plain("desk".into()), "which".into()).await?;
    assert_eq!(result, ("1".into(), 7, 3));
    let (tx, _rx) = mpsc::channel(64);
    let _ = prepare(
        config,
        text("誤字を直して".into()),
        tx,
        Some(AgentRun {
            workers: 4,
            candidates: vec!["small".into(), "other".into()],
            economy: true,
            reviewer: String::new(),
            verify: false,
            ..run()
        }),
    )
    .await?;
    assert_eq!(
        fs::read_to_string(dir.path().join("log"))?,
        "respond desk\n誤字を直して small\n"
    );
    assert!(!economy::light("誤字の自動修正を実装して"));
    assert!(!economy::direct_edit("誤字を修正してもいい？"));
    Ok(())
}

#[tokio::test]
async fn shared_file_is_assigned_once_and_scope_reaches_roles() -> Result<()> {
    let (dir, repo, config) = setup()?;
    let (tx, mut rx) = mpsc::channel(64);
    let (_, pending) = prepare(
        config.with_bulletin(vec!["answer.py".into()], "docs".into()),
        text("scoped".into()),
        tx,
        Some(AgentRun {
            workers: 2,
            verify: false,
            ..run()
        }),
    )
    .await?;
    let mut assigned = vec![];
    while let Some(event) = rx.recv().await {
        if let Event::Assign(workers) = event {
            assigned = workers;
        }
    }
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].paths, ["answer.py"]);
    assert_eq!(
        fs::read_to_string(dir.path().join("log"))?,
        "dispatch processor\none\ntwo processor\nreview inspector\n"
    );
    pending.unwrap().apply(repo.path())?;
    Ok(())
}

#[tokio::test]
async fn repeated_failure_keeps_work_without_publication() -> Result<()> {
    for task in ["reject", "broken"] {
        let (dir, repo, config) = setup()?;
        let (tx, _rx) = mpsc::channel(64);
        let result = prepare(
            config,
            text(task.into()),
            tx,
            Some(AgentRun {
                verify: task == "broken",
                ..run()
            }),
        )
        .await;
        let error = result.err().context("a failing revision must not land")?;
        let log = fs::read_to_string(dir.path().join("log"))?;
        let counter = if task == "reject" {
            "review inspector"
        } else {
            "test answer ="
        };
        assert_eq!(log.matches(counter).count(), 2, "{error:#} {log}");
        assert!(format!("{error:#}").contains("保管"));
        assert_eq!(
            fs::read_to_string(repo.path().join("answer.py"))?,
            "answer = 0\n"
        );
    }
    Ok(())
}

#[tokio::test]
async fn autonomous_survey_consultation_rework_and_final_checks() -> Result<()> {
    for goal in ["team", "peer", "not-authorized", "escape"] {
        let (dir, repo, config) = setup_with_cli(include_str!("mock-team.py"))?;
        let mut config =
            config.with_bulletin(vec!["answer.py".into(), "other".into()], String::new());
        config.team_context = "prior preference".into();
        config.peers = vec![
            ("unknown".into(), "never share".into()),
            ("helper".into(), "shared result".into()),
        ];
        let (tx, mut rx) = mpsc::channel(64);
        let result = prepare(
            config,
            text(goal.into()),
            tx,
            Some(AgentRun {
                workers: 2,
                front: "planner".into(),
                candidates: vec!["helper".into()],
                autonomous: true,
                cooperate: goal == "peer",
                ..run()
            }),
        )
        .await;
        let log = fs::read_to_string(dir.path().join("log"))?;
        assert_eq!(
            fs::read_to_string(repo.path().join("answer.py"))?,
            "answer = 0\n"
        );
        if goal == "escape" || goal == "not-authorized" {
            let error = result.err().context("an unauthorized action must fail")?;
            assert!(format!("{error:#}").contains("範囲外"), "{error:#} {log}");
            assert!(!log.contains("respond"));
            continue;
        }
        let (output, pending) = result?;
        assert!(output.reply.contains("answer and note aligned"));
        let (mut usage, mut messages) = ((0, 0), String::new());
        while let Some(event) = rx.recv().await {
            match event {
                Event::Usage { input, output } => {
                    usage.0 += input;
                    usage.1 += output;
                }
                Event::Progress(fuzukue_v3::ChatUpdate::Message { text }) => {
                    messages.push_str(&text)
                }
                _ => (),
            }
        }
        assert!(
            messages.contains("Which value") && messages.contains("Use exactly 42."),
            "{messages}"
        );
        assert_eq!(usage, (11 * 7, 11 * 3), "{log}");
        assert!(log.starts_with("survey processor\nsurvey processor\ndispatch planner\n"));
        assert!(log.ends_with("consult processor\nrespond helper\nrework processor\n相談後の再作業 processor\ntest answer = 42\nreview inspector\nrespond planner\n"),"{log}");
        pending.unwrap().apply(repo.path())?;
        assert_eq!(
            fs::read_to_string(repo.path().join("answer.py"))?,
            "answer = 42\n"
        );
        assert_eq!(
            fs::read_to_string(repo.path().join("other"))?,
            "value: 42\n"
        );
    }
    Ok(())
}

#[tokio::test]
async fn solitary_goal_works_only_on_topic_without_unrequested_checks_or_retries() -> Result<()> {
    let (dir, repo, config) = setup_with_cli(include_str!("mock-team.py"))?;
    let id = "a".repeat(32);
    fs::write(repo.path().join("answer.py"), "private live edit\n")?;
    let config = config
        .with_team(id.clone(), "prior preference".into(), vec![])
        .with_bulletin(vec!["answer.py".into()], String::new());
    let (tx, _rx) = mpsc::channel(64);
    let (out, pending) = prepare(
        config,
        text("solo".into()),
        tx,
        Some(AgentRun {
            autonomous: true,
            reviewer: String::new(),
            verify: false,
            ..run()
        }),
    )
    .await?;
    assert!(out.reply.contains("solo done"));
    pending.unwrap().apply(repo.path())?;
    assert_eq!(
        fs::read_to_string(repo.path().join("answer.py"))?,
        "private live edit\n"
    );
    let copy = Workspace::new_topic(repo.path(), &id)?.checkout()?;
    assert_eq!(
        fs::read_to_string(copy.path().join("answer.py"))?,
        "answer = 2\n"
    );
    assert_eq!(fs::read_to_string(dir.path().join("log"))?,"survey processor\nsurvey processor\ndispatch processor\nimpl processor\nconsult processor\nrespond processor\n");
    Ok(())
}

#[test]
fn assistance_stays_within_the_approved_isolated_role() -> Result<()> {
    let (_dir, _repo, mut config) = setup()?;
    config = config.with_preferences("claude:primary".into(), String::new(), vec![]);
    let mut run = AgentRun {
        model: "claude:primary".into(),
        workers: 1,
        autonomous: true,
        candidates: vec!["review".into(), "spare".into()],
        reviewer: "review".into(),
        ..Default::default()
    };
    assert!(backup_for(&config, &run).is_none());
    config.supervised = true;
    assert_eq!(
        backup_for(&config, &run).unwrap().models.default.id,
        "spare"
    );
    run.tools.push("tests".into());
    assert!(backup_for(&config, &run).is_none());
    run.tools.clear();
    run.autonomous = false;
    assert!(backup_for(&config, &run).is_none());
    run.autonomous = true;
    run.candidates.pop();
    assert!(backup_for(&config, &run).is_none());
    run.candidates.push("spare".into());
    let codex = config.with_preferences("processor".into(), String::new(), vec![]);
    assert!(backup_for(&codex, &run).is_none());
    Ok(())
}

#[tokio::test]
async fn automatic_astra_takes_over_replays_and_reviews_a_sol_patch() -> Result<()> {
    // The fixture runs an actual local test program against scratch Git copies.
    let cli=CLI.replace("if args[0] == \"sandbox\":",r#"
if args[0]=="app-server":
    for line in sys.stdin:
        req=json.loads(line)
        if "id" not in req: continue
        rows=[dict(model="gpt-8-"+family,supportedReasoningEfforts=[dict(reasoningEffort=e) for e in ["high","xhigh"]]) for family in ["astra","sol"]]
        print(json.dumps(dict(id=req["id"],result=dict(data=rows))),flush=True)
    sys.exit()
if args[0] == "sandbox":"#)
    .replace("assert model == \"inspector\"","assert model == 'gpt-8-astra' and 'model_reasoning_effort=\"xhigh\"' in args")
    .replace("if json.loads(msg)[\"request\"][\"message\"] == \"speed\":","if json.loads(msg)['request']['message'] == 'first':")
    .replace("task=\"verify speed\"","task='first'")
    .replace("assert phase == \"respond\" and (msg == \"which\" or json.loads(msg)[\"request\"][\"message\"] == \"speed\")","assert phase=='respond' and model=='gpt-8-astra'");
    let (dir, repo, config) = setup_with_cli(&cli)?;
    let root = repo.path();
    fs::create_dir(root.join("tests"))?;
    fs::write(
        root.join("tests/test_dogfood.py"),
        r#"import unittest, subprocess, sys
from pathlib import Path
class Resume(unittest.TestCase):
    def test_save_close_reopen(self):
        subprocess.run([sys.executable,'-c','from answer import answer;open("session","w").write(str(answer))'],check=True)
        self.assertIn(Path("session").read_text(),["3","42"])
"#,
    )?;
    for args in [
        vec!["add", "tests"],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-qm",
            "replay fixture",
        ],
    ] {
        assert!(std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .status()?
            .success());
    }
    let config = config.with_routing(
        fuzukue_v3::routing::Routing {
            family: fuzukue_v3::routing::Family::Auto,
            improve: fuzukue_v3::routing::Improve::Active,
            quota: false,
            ..Default::default()
        },
        vec![],
        None,
        false,
    );
    let (tx, mut rx) = mpsc::channel(128);
    let (_, pending) = prepare(
        config,
        text("first".into()),
        tx,
        Some(AgentRun {
            workers: 1,
            ..Default::default()
        }),
    )
    .await?;
    let mut checks = Vec::new();
    while let Some(e) = rx.recv().await {
        if let Event::Check(msg) = e {
            checks.push(msg)
        }
    }
    let log = fs::read_to_string(dir.path().join("log"))?;
    assert!(
        log.contains("first gpt-8-sol")
            && log.contains("テスト失敗の修正 gpt-8-astra")
            && log.contains("レビュー指摘の修正 gpt-8-astra"),
        "{log}"
    );
    assert_eq!(log.matches("review gpt-8-astra").count(), 2);
    assert!(
        checks.iter().any(|s| s.contains("操作再生 1 件")),
        "{checks:?}"
    );
    assert_eq!(fs::read_to_string(root.join("answer.py"))?, "answer = 0\n");
    pending.unwrap().apply(root)?;
    assert_eq!(fs::read_to_string(root.join("answer.py"))?, "answer = 42\n");
    assert!(!root.join("session").exists());
    Ok(())
}
