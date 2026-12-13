//! Share the unmodified history between consecutive state snapshots. JSON on
//! disk stays an ordinary event array, including for releases without this cache.
use super::AgentEvent;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::value::{to_raw_value, RawValue};
use std::{
    ops::Deref,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(from = "Vec<AgentEvent>")]
pub(crate) struct History {
    events: Arc<Vec<AgentEvent>>,
    encoded: OnceLock<Arc<RawValue>>,
}

impl From<Vec<AgentEvent>> for History {
    fn from(events: Vec<AgentEvent>) -> Self {
        Self {
            events: Arc::new(events),
            encoded: OnceLock::new(),
        }
    }
}

impl Deref for History {
    type Target = [AgentEvent];

    fn deref(&self) -> &Self::Target {
        &self.events
    }
}

impl History {
    pub(crate) fn edit(&mut self) -> &mut Vec<AgentEvent> {
        self.encoded.take();
        Arc::make_mut(&mut self.events)
    }

    pub(crate) fn push(&mut self, event: AgentEvent) {
        self.edit().push(event);
    }
}

impl Serialize for History {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.encoded.get().is_none() {
            let json = to_raw_value(self.events.as_ref()).map_err(serde::ser::Error::custom)?;
            let _ = self.encoded.set(json.into());
        }
        self.encoded
            .get()
            .expect("initialized above")
            .as_ref()
            .serialize(serializer)
    }
}
