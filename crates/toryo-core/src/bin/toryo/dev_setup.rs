//! Interactive owner operation for the Mac Dev installer, under its exclusive
//! profile lock. Neither the desk nor a worker can answer this prompt via MCP.
use anyhow::{ensure, Result};
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use toryo_core::{ActorId, Mode, PageArgs, RequestId, RunSettings, ToryoCore, WorkspaceState};

pub(super) fn run(state: &Path, checkout: &Path, previous: Option<&str>) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stderr().is_terminal(),
        "Use an interactive terminal"
    );
    let core = ToryoCore::open_for_setup(state)?;
    let result = setup(&core, checkout, previous, confirm);
    core.shutdown()?;
    if let Some(id) = result? {
        println!("{id}");
    }
    Ok(())
}

fn setup(
    core: &ToryoCore,
    checkout: &Path,
    previous: Option<&str>,
    review: impl FnOnce(&Path, &[toryo_core::WorkspaceExecution]) -> Result<bool>,
) -> Result<Option<String>> {
    let actor = ActorId::from("developer");
    let request = || RequestId(format!("dev-{:032x}", rand::random::<u128>()));
    let checkout = checkout.canonicalize()?;
    let mut after = None;
    let project = loop {
        let page = core.list_workspaces(
            &actor,
            PageArgs {
                after,
                limit: 32.try_into()?,
            },
        )?;
        if let Some(project) = page.items.into_iter().find(|w| {
            w.root == checkout && !w.settings.allow_network && !w.settings.allow_local_connections
        }) {
            break project;
        }
        let Some(next) = page.next else {
            // The installer has already selected this trusted checkout. A
            // closed workspace confers no execution rights.
            break core
                .register_workspace(&actor, &request(), &checkout, RunSettings::default())?
                .accepted;
        };
        after = Some(next);
    };
    let id = &project.id;
    let executions = [
        core.workspace_execution(&actor, id, Mode::ReadOnly)?,
        core.workspace_execution(&actor, id, Mode::Writable)?,
    ];
    for execution in &executions {
        if let Some(reason) = &execution.policy.unavailable {
            anyhow::bail!("Toryo: {reason}");
        }
    }
    let pending = |e: &toryo_core::WorkspaceExecution| e.approval_required && !e.approved;
    if previous != Some(id.0.as_str()) || executions.iter().any(pending) {
        ensure!(
            project.state == WorkspaceState::Closed,
            "Close the workspace before setup"
        );
        if !review(&checkout, &executions)? {
            return Ok(None);
        }
        for execution in executions.iter().filter(|e| pending(e)) {
            core.approve_weak_isolation(&actor, &request(), id, &execution.policy)?;
        }
    }
    Ok(Some(id.0.clone()))
}

fn confirm(checkout: &Path, executions: &[toryo_core::WorkspaceExecution]) -> Result<bool> {
    eprintln!(
        "Toryo · {:?} ({})",
        checkout, executions[0].policy.workspace.0
    );
    for execution in executions {
        let policy = &execution.policy;
        eprintln!(
            "{:?} · {:?} · {} / {} v{}",
            policy.mode, policy.host, policy.backend, policy.runner, policy.revision
        );
        for control in &policy.controls {
            eprintln!(
                "  {:?} · {} · {}",
                control.status, control.control, control.reason
            );
        }
    }
    eprintln!("この作業先の上記モードを許可すると、依頼に応じて読み取りや作業コピーの編集を実行できます。");
    eprintln!("「編集のみ」では作業コピーの通常の編集を許可します。コマンドや外部への送信には別の確認があります。");
    eprintln!("テスト用コマンドの IP 通信は禁止。Mac 上の認証情報を含むファイルの読み取りや、子プロセスの完全な停止は保証できません。");
    eprintln!("この Mac・ユーザー・作業先・実行方針に限り、次回以降も有効です。");
    eprintln!(
        "取り消しは Dev 終了後に ~/.fuzukue-dev/fuzukue-dev --revoke-workspace {}",
        executions[0].policy.workspace.0
    );
    eprint!("信頼できる作業先に限り yes で許可（空欄はチャットのみ）> ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(answer.trim() == "yes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use toryo_core::{
        CopyBackend, IsolationCapabilities, Retention, RunContext, RunOutcome, Runner,
    };

    struct Fixture;
    impl Runner for Fixture {
        fn name(&self) -> &'static str {
            "fixture"
        }
        fn isolation(&self) -> IsolationCapabilities {
            // On Mac, exercise the real weak-isolation policy path.
            IsolationCapabilities {
                filesystem_isolation: !cfg!(target_os = "macos"),
                credential_isolation: !cfg!(target_os = "macos"),
                process_tree_isolation: !cfg!(target_os = "macos"),
                read_only_enforcement: true,
                network_isolation: true,
                ..Default::default()
            }
        }
        fn run(&self, _: RunContext<'_>) -> RunOutcome {
            panic!("setup must never run jobs")
        }
    }

    #[test]
    fn one_review_for_both_modes_and_only_the_same_project() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let open = || {
            ToryoCore::with_components(
                tmp.path().join("state"),
                Arc::new(CopyBackend),
                Arc::new(Fixture),
                Retention::default(),
            )
        };
        let repo = tmp.path().join("project");
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()?
            .success());
        let core = open()?;
        let review = |_: &Path, modes: &[toryo_core::WorkspaceExecution]| {
            assert_eq!(modes.len(), 2);
            assert_eq!(modes[0].policy.mode, Mode::ReadOnly);
            assert_eq!(modes[1].policy.mode, Mode::Writable);
            assert!(modes.iter().all(|e| !e.approved
                && !e.policy.allow_network
                && !e.policy.allow_local_connections));
            Ok(false)
        };
        assert!(setup(&core, &repo, None, review)?.is_none());
        let id = setup(&core, &repo, None, |path, modes| {
            review(path, modes)?;
            Ok(true)
        })?
        .unwrap();
        core.shutdown()?;
        drop(core);
        let core = open()?;
        assert_eq!(
            setup(&core, &repo, Some(&id), |_, _| panic!("repeat approval"))?,
            Some(id.clone())
        );
        assert!(setup(&core, &repo, Some("different"), |_, _| Ok(false))?.is_none());
        let actor = ActorId::from("developer");
        let project = core.get_workspace(&actor, &id.as_str().into())?;
        assert_eq!(project.state, WorkspaceState::Closed);
        core.open_workspace(&actor, &"open".into(), &project.id)?;
        assert_eq!(
            core.open_directory(&actor, &repo, false, None)?.id,
            project.id
        );
        core.shutdown()?;
        Ok(())
    }
}
