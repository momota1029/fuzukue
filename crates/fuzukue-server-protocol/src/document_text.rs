//! A legacy string costs at most 6 × 65,536 = 393,216 JSON bytes.
//! A larger document costs at most 349,528 base64 bytes plus the wrapper.
//! Even a pair leaves over 250 KiB for metadata in a 1 MiB line. A tagged
//! object is unambiguous even if the manuscript itself looks like base64.
use crate::{LEGACY_DOCUMENT_BYTES, MAX_DOCUMENT_BYTES};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

#[derive(Serialize)]
struct Encoded {
    utf8_base64: String,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Text {
    Plain(String),
    Encoded { utf8_base64: String },
}

impl Text {
    fn decode<E: Error>(self) -> Result<String, E> {
        match self {
            Self::Plain(text) => Ok(text),
            Self::Encoded { utf8_base64 } => {
                if utf8_base64.len() > MAX_DOCUMENT_BYTES.div_ceil(3) * 4 {
                    return Err(E::custom("Oversized encoded document"));
                }
                let bytes = STANDARD.decode(utf8_base64).map_err(E::custom)?;
                if bytes.len() > MAX_DOCUMENT_BYTES {
                    return Err(E::custom("Oversized decoded document"));
                }
                String::from_utf8(bytes).map_err(E::custom)
            }
        }
    }
}

pub fn serialize<S: Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if text.len() <= LEGACY_DOCUMENT_BYTES {
        serializer.serialize_str(text)
    } else {
        Encoded {
            utf8_base64: STANDARD.encode(text),
        }
        .serialize(serializer)
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Text::deserialize(deserializer)?.decode()
}

pub(crate) mod optional {
    use super::*;

    pub fn serialize<S: Serializer>(
        text: &Option<String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match text {
            Some(text) => super::serialize(text, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
        Option::<Text>::deserialize(de)?
            .map(Text::decode)
            .transpose()
    }
}
