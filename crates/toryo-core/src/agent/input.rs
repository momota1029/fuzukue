//! Keep regular and live instructions distinct in the API and replay checks.
//! Older servers also read the durable state. They ignore the optional flag
//! and deliver a live instruction as an ordinary queued command.
use super::{AgentInput, AgentInputId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

type Answers = BTreeMap<String, Vec<String>>;

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Wire<Text, Map> {
    Instruction {
        text: Text,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        steer: bool,
    },
    Answer {
        question: AgentInputId,
        answers: Map,
    },
    Approval {
        question: AgentInputId,
        approve: bool,
    },
}

impl Serialize for AgentInput {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let wire: Wire<&str, &Answers> = match self {
            Self::Instruction { text } => Wire::Instruction { text, steer: false },
            Self::Steer { text } => Wire::Instruction { text, steer: true },
            Self::Answer { question, answers } => Wire::Answer {
                question: *question,
                answers,
            },
            Self::Approval { question, approve } => Wire::Approval {
                question: *question,
                approve: *approve,
            },
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for AgentInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Wire::<String, Answers>::deserialize(deserializer)? {
            Wire::Instruction { text, steer: false } => Self::Instruction { text },
            Wire::Instruction { text, steer: true } => Self::Steer { text },
            Wire::Answer { question, answers } => Self::Answer { question, answers },
            Wire::Approval { question, approve } => Self::Approval { question, approve },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steering_is_optional_in_requests_and_saved_state() {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Legacy {
            Instruction { text: String },
        }
        let plain = json!({"type":"instruction","text":"next"});
        let live = json!({"type":"instruction","text":"next","steer":true});
        let Legacy::Instruction { text } = serde_json::from_value(live.clone()).unwrap();
        assert_eq!(text, "next");
        for (wire, input) in [
            (plain, AgentInput::Instruction { text: text.clone() }),
            (live, AgentInput::Steer { text }),
        ] {
            assert_eq!(serde_json::to_value(&input).unwrap(), wire);
            assert_eq!(serde_json::from_value::<AgentInput>(wire).unwrap(), input);
        }
    }
}
