use super::model::Connection;
use crate::wire;
use fuzukue_server_protocol::{
    negotiation::RESEARCH_DESK,
    research_desk::{ResearchAction as Action, ResearchEvent, ResearchQuestion},
    EventBody, Request, Response,
};
use std::{collections::HashMap, net::SocketAddr};

async fn connect(address: SocketAddr) -> Result<wire::Connection, Connection> {
    let stream = wire::Connection::connect(address)
        .await
        .map_err(|_| Connection::Disconnected)?;
    if stream.supports(RESEARCH_DESK) != Some(true) {
        return Err(Connection::Unsupported);
    }
    Ok(stream)
}

async fn exchange(
    stream: &mut wire::Connection,
    thread: &str,
    action: Action,
) -> Result<Response, Connection> {
    if action.needs_break_chat()
        && stream.supports(fuzukue_server_protocol::negotiation::BREAK_CHAT) != Some(true)
    {
        return Err(Connection::Unsupported);
    }
    stream
        .exchange(&Request::ResearchDesk {
            thread_id: thread.into(),
            action,
        })
        .await
        .map_err(|e| {
            if wire::transient(&e) {
                Connection::Disconnected
            } else {
                Connection::Unknown
            }
        })
}

pub(crate) async fn write(
    address: SocketAddr,
    thread: &str,
    action: Action,
) -> Result<Response, Connection> {
    exchange(&mut connect(address).await?, thread, action).await
}

pub(super) struct Update {
    pub question: ResearchQuestion,
    pub reset: bool,
    pub events: Vec<ResearchEvent>,
}

// A refresh is installed as a unit. Never mark a partial page as reviewed or current.
pub(super) async fn read(
    address: SocketAddr,
    thread: &str,
    known: HashMap<String, u64>,
) -> Result<Vec<Update>, Connection> {
    let mut stream = connect(address).await?;
    let mut updates = Vec::new();
    let mut after = None;
    loop {
        let response = exchange(
            &mut stream,
            thread,
            Action::List {
                after: after.clone(),
            },
        )
        .await?;
        let Response::ResearchQuestions {
            thread_id,
            questions,
            has_more,
        } = response
        else {
            return Err(Connection::Unknown);
        };
        if thread_id != thread || has_more && questions.is_empty() {
            return Err(Connection::Unknown);
        }
        for question in questions {
            if after.as_ref().is_some_and(|id| id >= &question.question_id) {
                return Err(Connection::Unknown);
            }
            after = Some(question.question_id.clone());
            let cursor = known.get(&question.question_id).copied().unwrap_or(0);
            let reset = cursor == 0 || cursor > question.latest_cursor;
            updates.push(Update {
                question,
                reset,
                events: Vec::new(),
            });
        }
        if !has_more {
            break;
        }
    }
    for update in &mut updates {
        let id = update.question.question_id.clone();
        let mut cursor = if update.reset { 0 } else { known[&id] };
        while cursor < update.question.latest_cursor {
            let response = exchange(
                &mut stream,
                thread,
                Action::Get {
                    question_id: id.clone(),
                    after: cursor,
                },
            )
            .await?;
            let Response::ResearchQuestion {
                thread_id,
                question,
                events,
                has_more,
            } = response
            else {
                return Err(Connection::Unknown);
            };
            if thread_id != thread || question.question_id != id || events.is_empty() {
                return Err(Connection::Stale);
            }
            for event in events {
                if event.event.cursor <= cursor
                    || event.handoff_cursor > event.event.cursor
                    || event.handoff_cursor == event.event.cursor
                        && !matches!(event.event.body, EventBody::UserMessage { .. })
                {
                    return Err(Connection::Stale);
                }
                cursor = event.event.cursor;
                update.events.push(event);
            }
            if cursor > question.latest_cursor || has_more != (cursor < question.latest_cursor) {
                return Err(Connection::Stale);
            }
            update.question = question;
        }
    }
    Ok(updates)
}

pub(super) async fn overview_stream(address: SocketAddr) -> Result<wire::Connection, Connection> {
    let stream = connect(address).await?;
    if stream.supports(fuzukue_server_protocol::negotiation::RESEARCH_OVERVIEW) != Some(true) {
        return Err(Connection::Unsupported);
    }
    Ok(stream)
}

pub(super) async fn overview_page(
    stream: &mut wire::Connection,
    after: u64,
    through: Option<u64>,
) -> Result<fuzukue_server_protocol::research_desk::OverviewPage, Connection> {
    match stream
        .exchange(&Request::ResearchOverview { after, through })
        .await
    {
        Ok(Response::ResearchOverview { page }) => Ok(page),
        Ok(Response::Error { code, .. }) if code == "conflict" => Err(Connection::Stale),
        Err(e) if wire::transient(&e) => Err(Connection::Disconnected),
        _ => Err(Connection::Unknown),
    }
}
