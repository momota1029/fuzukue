use super::{failed, finish, Event, Phase, Server, Turn, Work};
use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Unit {
    instruction: String,
    #[serde(default)]
    skills: Vec<String>,
    workspace: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

pub(super) fn start(
    server: &Server,
    turn: &Turn,
    workspace: Option<&str>,
    jobs: [Unit; 2],
) -> Result<()> {
    let plan = jobs.map(|unit| {
        if unit.instruction.trim().is_empty() {
            anyhow::bail!("Every delegated job needs an instruction");
        }
        let route = server
            .settings
            .workspace(unit.workspace.as_deref().or(workspace))?;
        let text = unit.instruction.clone();
        let work = Work {
            phase: Phase::Project {
                instruction: unit.instruction,
                skills: unit.skills,
                model: unit.model,
                effort: unit.effort,
                direct_report: true,
            },
            workspace: Some(route.name().to_owned()),
            ..Default::default()
        };
        Ok((text, serde_json::to_value(work)?))
    });
    let [first, second]: [Result<_>; 2] = plan;
    let jobs = match (first, second) {
        (Ok(first), Ok(second)) => [first, second],
        (Err(error), _) | (_, Err(error)) => return failed(server, turn, format!("{error:#}")),
    };
    server.store.start_parallel(turn, jobs, |children| {
        Ok(serde_json::to_value(Work {
            phase: Phase::Parallel { children },
            ..Default::default()
        })?)
    })?;
    server.announce_changes();
    Ok(())
}

pub(super) async fn collect(server: &Server, turn: &Turn, children: &[String; 2]) -> Result<()> {
    let mut changed = server.subscribe_changes();
    loop {
        let cancelled = server.store.cancel_requested(turn)?;
        let mut complete = true;
        let mut succeeded = true;
        let mut events = Vec::new();

        for child in children {
            let thread = server
                .store
                .get(child)?
                .context("Missing delegated thread")?;
            let child_cursor = thread
                .events
                .first()
                .context("Missing delegated turn")?
                .cursor;
            let mut outcome = None;
            let mut report = String::new();
            let mut progress = None;
            let mut links = Vec::new();
            // A child thread can receive new messages after the delegated turn.
            // Collect only the first turn created by the supervisor.
            for event in thread.events {
                match event.body {
                    Event::TurnFinished { outcome: end } => {
                        outcome = Some(end);
                        break;
                    }
                    Event::ReplyDelta { text } => report.push_str(&text),
                    Event::Progress { text } => progress = Some(text),
                    link @ (Event::JobLinked { .. } | Event::ResultLinked { .. }) => {
                        links.push(link)
                    }
                    _ => {}
                }
            }
            if let Some(outcome) = outcome {
                succeeded &= outcome == "completed";
                if report.trim().is_empty() {
                    report = progress.unwrap_or_else(|| outcome.clone());
                }
                events.push(Event::ReplyDelta {
                    text: format!("**{}** ({outcome})\n\n{report}\n\n", thread.title),
                });
                events.extend(links);
            } else {
                complete = false;
                if cancelled {
                    server.store.cancel_turn(child, Some(child_cursor))?;
                    server.notify_jobs();
                }
            }
        }

        if complete {
            let outcome = if cancelled {
                "cancelled"
            } else if succeeded {
                "completed"
            } else {
                "failed"
            };
            return finish(server, turn, outcome, events);
        }
        changed
            .changed()
            .await
            .context("Conversation service stopped")?;
    }
}
