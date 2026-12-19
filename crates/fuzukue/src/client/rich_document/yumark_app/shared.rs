//! Local consent belongs to one running panel, independent of the post's tab handle.
use super::*;
use fuzukue_server_protocol::ui::{AppSnapshot, Status};

impl Panel {
    pub(super) fn toggle_share(&mut self) {
        if self.sharing.take().is_none() && self.frame.is_some() && !self.busy() {
            self.sharing = Some(format!("{:032x}", rand::random::<u128>()));
        }
    }
}

impl Viewer {
    pub(crate) fn desk_app_session(&self) -> Option<&str> {
        self.workspace
            .as_ref()?
            .yumark_app
            .as_ref()?
            .sharing
            .as_deref()
    }

    pub(crate) fn desk_app_view(&self) -> Result<AppSnapshot, Status> {
        let session = self.desk_app_session().ok_or(Status::Unavailable)?;
        let panel = self
            .workspace
            .as_ref()
            .and_then(|w| w.yumark_app.as_ref())
            .ok_or(Status::Unavailable)?;
        if panel.busy() {
            return Err(Status::Busy);
        }
        let frame = panel.frame.as_ref().ok_or(Status::Unavailable)?;
        Ok(AppSnapshot {
            session: session.to_owned(),
            revision: frame.revision,
            tools: frame.tools.clone(),
            // Only the rendered tree. No source, hidden button arguments, local
            // draft, selection, runtime state or diagnostic text.
            screen: frame
                .screen
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<_, _>>()
                .map_err(|_| Status::Failed)?,
        })
    }

    pub(crate) fn desk_app_call(
        &mut self,
        session: &str,
        revision: u64,
        name: &str,
        arguments: &serde_json::Map<String, serde_json::Value>,
        cx: &mut Context<Self>,
    ) -> Result<channel::Receiver<Result<u64, ()>>, Status> {
        let panel = self.app_mut().ok_or(Status::Unavailable)?;
        if panel.sharing.as_deref() != Some(session) {
            return Err(Status::Stale);
        }
        if panel.busy() {
            return Err(Status::Busy);
        }
        let frame = panel.frame.as_ref().ok_or(Status::Unavailable)?;
        if frame.revision != revision {
            return Err(Status::Stale);
        }
        if !frame
            .tools
            .iter()
            .any(|tool| tool.get("name").and_then(|n| n.as_str()) == Some(name))
        {
            return Err(Status::Unavailable);
        }
        let (ack, rx) = channel::bounded(1);
        panel
            .send
            .try_send(Request::Call {
                revision,
                name: name.into(),
                arguments: arguments.clone(),
                ack,
            })
            .map_err(|_| Status::Unavailable)?;
        panel.loading = true;
        cx.notify();
        Ok(rx)
    }
}
