use std::{
    cell::RefCell,
    ffi::OsString,
    net::SocketAddr,
    path::PathBuf,
    process::Command,
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context as _, Result};
use fuzukue_server_protocol::{EventBody, Request, Response};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, AsyncApp, Context, Entity, EntityInputHandler as _,
    Keystroke, MouseDownEvent, MouseUpEvent, OperatingSystem, PlatformInput, Window,
    WindowingModes,
};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

use super::{composing, unexpected, window_options, wire, Client, Role};

pub(super) fn run(output: PathBuf, address: OsString) -> Result<()> {
    use std::net::IpAddr;

    let address = address
        .to_str()
        .context("Expected a fixture address")?
        .parse::<SocketAddr>()?;
    ensure!(
        address.ip() == IpAddr::from([127, 0, 0, 1]),
        "Expected an IPv4 loopback fixture"
    );
    let result = Rc::new(RefCell::new(None));
    let completed = result.clone();
    gpui_kit::platform::linux(WindowingModes::X11)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            let (handle, view) = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                window.set_window_title("fuzukue-client");
                cx.new(|cx| Client::new(address, window, cx))
            })
            .expect("open fuzukue-client capture window");
            cx.spawn(async move |cx| {
                let runner = Runner {
                    handle: handle.into(),
                    view,
                    output,
                };
                *completed.borrow_mut() = Some(runner.verify(address, cx).await);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    let outcome = result
        .borrow_mut()
        .take()
        .context("Capture closed before verification finished")?;
    outcome
}

struct Runner {
    handle: AnyWindowHandle,
    view: Entity<Client>,
    output: PathBuf,
}

impl Runner {
    async fn verify(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        const NOTES: &str = "Does fuzukue-server keep the conversation history?";
        const REVIEW: &str = "The sidebar and composer are ready for review.";
        const MESSAGE: &str = "日本語の入力を確認";
        self.wait(cx, "initial thread list", |view| {
            !view.fetching && view.list_error.is_none()
        })
        .await?;
        let protocol = seed(address, "Protocol notes", NOTES).await?;
        let review = seed(address, "Design review", REVIEW).await?;
        self.click(cx, "refresh-threads")?;
        self.wait(cx, "protocol thread history", |view| {
            rows_match(
                view,
                &protocol,
                &[
                    (Role::User, NOTES),
                    (Role::Reply, &format!("Fixture reply: {NOTES}")),
                ],
            )
        })
        .await?;
        self.click(cx, &format!("thread-{review}"))?;
        self.wait(cx, "design thread history", |view| {
            rows_match(
                view,
                &review,
                &[
                    (Role::User, REVIEW),
                    (Role::Reply, &format!("Fixture reply: {REVIEW}")),
                ],
            )
        })
        .await?;
        self.capture(cx, "fuzukue-client-thread-switch.png")?;

        self.update(cx, |view, window, cx| {
            let input = &view.drafts[&review].input;
            input.update(cx, |input, cx| {
                let end = MESSAGE.encode_utf16().count();
                input.replace_and_mark_text_in_range(None, MESSAGE, Some(end..end), window, cx);
            });
        })?;
        self.key(cx, "enter")?;
        self.key(cx, "ctrl-enter")?;
        self.update(cx, |view, window, cx| {
            let draft = &view.drafts[&review];
            ensure!(
                composing(&draft.input, window, cx),
                "Enter cleared the marked text"
            );
            ensure!(draft.post.is_none(), "Enter posted marked text");
            Ok::<_, anyhow::Error>(())
        })??;
        ensure!(
            posted_messages(address, &review).await? == [REVIEW],
            "Marked text reached the fixture"
        );
        self.capture(cx, "fuzukue-client-ime.png")?;
        self.update(cx, |view, window, cx| {
            view.drafts[&review]
                .input
                .update(cx, |input, cx| input.unmark_text(window, cx));
        })?;
        self.key(cx, "ctrl-enter")?;

        let initial_reply = format!("Fixture reply: {REVIEW}");
        self.wait(cx, "first reply delta", |view| {
            rows_match(
                view,
                &review,
                &[
                    (Role::User, REVIEW),
                    (Role::Reply, &initial_reply),
                    (Role::User, MESSAGE),
                    (Role::Reply, "Fixture reply: "),
                ],
            ) && view.transcript.as_ref().is_some_and(|t| t.active)
        })
        .await?;
        self.capture(cx, "fuzukue-client-streaming.png")?;
        let final_reply = format!("Fixture reply: {MESSAGE}");
        let expected = [
            (Role::User, REVIEW),
            (Role::Reply, initial_reply.as_str()),
            (Role::User, MESSAGE),
            (Role::Reply, final_reply.as_str()),
        ];
        self.wait(cx, "completed reply", |view| {
            rows_match(view, &review, &expected)
                && view.transcript.as_ref().is_some_and(|t| !t.active)
        })
        .await?;
        self.click(cx, &format!("thread-{protocol}"))?;
        self.wait(cx, "return to protocol thread", |view| {
            view.selected.as_deref() == Some(&protocol) && view.transcript.is_some()
        })
        .await?;
        self.click(cx, &format!("thread-{review}"))?;
        self.wait(cx, "reloaded design history", |view| {
            rows_match(view, &review, &expected)
        })
        .await?;
        let draft_is_empty = self.update(cx, |view, _, cx| {
            view.drafts[&review].input.read(cx).value().is_empty()
        })?;
        ensure!(
            draft_is_empty,
            "The confirmed post still occupies the composer"
        );
        ensure!(
            posted_messages(address, &review).await? == [REVIEW, MESSAGE],
            "Expected one committed post"
        );
        self.capture(cx, "fuzukue-client-history.png")?;

        let pending = seed(address, "Pending question", "[question] replay").await?;
        let mut stream = wire::Connection::open(
            address,
            &Request::Subscribe {
                thread_id: pending.clone(),
                after: 0,
            },
        )
        .await?;
        let saved = match stream.receive().await? {
            Response::Event { thread_id, event }
                if thread_id == pending && matches!(event.body, EventBody::UserMessage { .. }) =>
            {
                event.cursor
            }
            response => return Err(unexpected(response)),
        };
        drop(stream);
        // The fixture remains active while the subscription is disconnected.
        smol::Timer::after(Duration::from_millis(500)).await;
        let history = match wire::command(
            address,
            &Request::GetThread {
                thread_id: pending.clone(),
            },
        )
        .await?
        {
            Response::Thread { thread } => thread,
            response => return Err(unexpected(response)),
        };
        ensure!(
            history.active && history.pending.is_some(),
            "Fixture did not stay pending"
        );
        let mut stream = wire::Connection::open(
            address,
            &Request::Subscribe {
                thread_id: pending.clone(),
                after: saved,
            },
        )
        .await?;
        let mut cursor = saved;
        let mut job = false;
        let mut conversation = false;
        loop {
            match stream.receive().await? {
                Response::Event { thread_id, event } if thread_id == pending => {
                    ensure!(event.cursor == cursor + 1, "Replay cursor gap");
                    cursor = event.cursor;
                    job |= matches!(
                        event.body,
                        EventBody::JobLinked { .. } | EventBody::Progress { .. }
                    );
                    conversation |= matches!(event.body, EventBody::ReplyDelta { .. });
                    if matches!(event.body, EventBody::Question { .. }) {
                        break;
                    }
                }
                response => return Err(unexpected(response)),
            }
        }
        ensure!(
            job && conversation,
            "Replay omitted job or conversation events"
        );
        drop(stream);

        self.click(cx, "refresh-threads")?;
        self.wait(cx, "pending thread in sidebar", |view| {
            view.threads.iter().any(|t| t.id == pending)
        })
        .await?;
        self.click(cx, &format!("thread-{pending}"))?;
        self.wait(cx, "pending question", |view| {
            view.selected.as_deref() == Some(&pending)
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.pending.is_some())
        })
        .await?;
        self.capture(cx, "fuzukue-client-question.png")?;
        self.update(cx, |view, window, cx| {
            let input = &view.drafts[&pending].input;
            input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "はい", Some(2..2), window, cx);
            });
        })?;
        self.key(cx, "ctrl-enter")?;
        self.update(cx, |view, window, cx| {
            ensure!(
                composing(&view.drafts[&pending].input, window, cx),
                "Answer cleared marked text"
            );
            ensure!(
                !view.drafts[&pending].action_pending,
                "Answer sent marked text"
            );
            view.drafts[&pending]
                .input
                .update(cx, |input, cx| input.unmark_text(window, cx));
            Ok::<_, anyhow::Error>(())
        })??;
        self.click(cx, "send")?;
        self.wait(cx, "answered question", |view| {
            view.transcript
                .as_ref()
                .is_some_and(|t| !t.active && t.pending.is_none())
        })
        .await?;

        let result_index = self.update(cx, |view, _, _| {
            view.transcript
                .as_ref()
                .unwrap()
                .lines
                .iter()
                .position(|line| line.result_id.as_deref() == Some("fixture-result"))
                .unwrap()
        })?;
        self.click(cx, &format!("result-{result_index}"))?;
        self.wait(cx, "result content", |view| {
            view.results
                .get(&(pending.clone(), "fixture-result".into()))
                .is_some_and(|text| text.contains("Fixture result content"))
        })
        .await?;
        self.capture(cx, "fuzukue-client-result.png")?;

        let missing = seed(address, "Missing result", "[missing-result]").await?;
        self.click(cx, "refresh-threads")?;
        self.wait(cx, "missing result thread", |view| {
            view.threads.iter().any(|t| t.id == missing)
        })
        .await?;
        self.click(cx, &format!("thread-{missing}"))?;
        self.wait(cx, "missing result link", |view| {
            view.selected.as_deref() == Some(&missing)
                && view.transcript.as_ref().is_some_and(|t| {
                    t.lines
                        .iter()
                        .any(|line| line.result_id.as_deref() == Some("missing-result"))
                })
        })
        .await?;
        let result_index = self.update(cx, |view, _, _| {
            view.transcript
                .as_ref()
                .unwrap()
                .lines
                .iter()
                .position(|line| line.result_id.as_deref() == Some("missing-result"))
                .unwrap()
        })?;
        self.click(cx, &format!("result-{result_index}"))?;
        self.wait(cx, "result not found", |view| {
            view.results
                .get(&(missing.clone(), "missing-result".into()))
                .is_some_and(|text| text.contains("not_found") && text.contains("Result not found"))
        })
        .await?;
        self.capture(cx, "fuzukue-client-result-not-found.png")?;

        let approval = seed(address, "Pending approval", "[approval] review").await?;
        self.click(cx, "refresh-threads")?;
        self.wait(cx, "approval thread in sidebar", |view| {
            view.threads.iter().any(|t| t.id == approval)
        })
        .await?;
        self.click(cx, &format!("thread-{approval}"))?;
        self.wait(cx, "pending approval", |view| {
            view.selected.as_deref() == Some(&approval)
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.pending.is_some())
        })
        .await?;
        self.capture(cx, "fuzukue-client-approval.png")?;
        self.click(cx, "decline")?;
        self.wait(cx, "declined approval", |view| {
            view.transcript
                .as_ref()
                .is_some_and(|t| !t.active && t.pending.is_none())
        })
        .await?;

        let cancelled = seed(address, "Cancel pending job", "[question] cancel").await?;
        self.click(cx, "refresh-threads")?;
        self.wait(cx, "cancel thread in sidebar", |view| {
            view.threads.iter().any(|t| t.id == cancelled)
        })
        .await?;
        self.click(cx, &format!("thread-{cancelled}"))?;
        self.wait(cx, "cancel pending job", |view| {
            view.selected.as_deref() == Some(&cancelled)
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.pending.is_some())
        })
        .await?;
        self.click(cx, "cancel")?;
        self.wait(cx, "cancelled job", |view| {
            view.transcript
                .as_ref()
                .is_some_and(|t| !t.active && t.pending.is_none())
        })
        .await?;
        Ok(())
    }

    fn update<R>(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut Client, &mut Window, &mut Context<Client>) -> R,
    ) -> Result<R> {
        cx.update_window(self.handle, |_, window, cx| {
            self.view.update(cx, |view, cx| f(view, window, cx))
        })
    }

    async fn wait(
        &self,
        cx: &mut AsyncApp,
        description: &str,
        ready: impl Fn(&Client) -> bool,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            let (ready, error) = self.update(cx, |view, _, _| {
                (
                    ready(view),
                    view.stream_error
                        .as_ref()
                        .or(view.list_error.as_ref())
                        .cloned(),
                )
            })?;
            if ready {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "Waiting for {description}: {error:?}"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    fn click(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        click(cx, self.handle, id)
    }

    fn key(&self, cx: &mut AsyncApp, key: &str) -> Result<()> {
        let stroke = Keystroke::parse_with_os(key, OperatingSystem::Linux)
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_keystroke(stroke, cx);
        })
    }

    fn capture(&self, cx: &mut AsyncApp, file: &str) -> Result<()> {
        capture(cx, self.handle, &self.output.join(file))
    }
}

pub(super) fn click(cx: &mut AsyncApp, handle: AnyWindowHandle, id: &str) -> Result<()> {
    cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        let position = window.shot_element_bounds(id)
            .with_context(|| format!("Missing button {id}"))?.center();
        click_at(window, cx, position);
        Ok(())
    })?
}

pub(super) fn click_at(window: &mut Window, cx: &mut gpui_kit::App, position: gpui_kit::Point<gpui_kit::Pixels>) {
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position, click_count: 1, ..Default::default()
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position, click_count: 1, ..Default::default()
        }),
        cx,
    );
}

pub(super) fn capture(cx: &mut AsyncApp, handle: AnyWindowHandle, target: &std::path::Path) -> Result<()> {
    let xid = cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        window.present_if_needed();
        match window.window_handle()?.as_raw() {
            RawWindowHandle::Xcb(handle) => Ok(u64::from(handle.window.get())),
            RawWindowHandle::Xlib(handle) => Ok(handle.window as u64),
            _ => bail!("Expected an X11 window"),
        }
    })??;
    let status = Command::new("import")
        .args(["-window", &format!("0x{xid:x}")])
        .arg(target)
        .status()
        .context("Running ImageMagick import")?;
    ensure!(status.success(), "Failed to capture {}", target.display());
    println!("{}", target.display());
    Ok(())
}

fn rows_match(view: &Client, id: &str, expected: &[(Role, &str)]) -> bool {
    view.selected.as_deref() == Some(id)
        && view.transcript.as_ref().is_some_and(|t| {
            t.lines
                .iter()
                .filter(|line| line.role != Role::Status)
                .map(|line| (line.role, line.text.as_str()))
                .eq(expected.iter().copied())
        })
}

async fn seed(address: SocketAddr, title: &str, text: &str) -> Result<String> {
    let request = Request::CreateThread {
        title: title.into(),
    };
    let id = match wire::command(address, &request).await? {
        Response::Thread { thread } => thread.id,
        response => return Err(unexpected(response)),
    };
    let request = Request::PostMessage {
        thread_id: id.clone(),
        client_request_id: "seed".into(),
        text: text.into(),
    };
    match wire::command(address, &request).await? {
        Response::Accepted { thread_id, .. } if thread_id == id => Ok(id),
        response => Err(unexpected(response)),
    }
}

async fn posted_messages(address: SocketAddr, id: &str) -> Result<Vec<String>> {
    let request = Request::GetThread {
        thread_id: id.into(),
    };
    match wire::command(address, &request).await? {
        Response::Thread { thread } if thread.id == id => Ok(thread
            .events
            .into_iter()
            .filter_map(|event| match event.body {
                EventBody::UserMessage { text, .. } => Some(text),
                _ => None,
            })
            .collect()),
        response => Err(unexpected(response)),
    }
}
