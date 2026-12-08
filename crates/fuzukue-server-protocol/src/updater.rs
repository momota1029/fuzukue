//! Proposed server-to-updater handoff, reserved for the Windows EXE migration.
//!
//! These types do not enable the new launch path. The updater must independently
//! authenticate and validate the journal and all referenced artifacts.

use serde::{Deserialize, Serialize};

/// Version of the proposed handoff format.
pub const HANDOFF_VERSION: u32 = 1;

/// A request to resume the durable transaction identified by the journal.
///
/// Paths, process identities, and artifact claims are deliberately not accepted
/// from this message. The updater obtains them from the validated journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub version: u32,
    pub transaction_id: String,
    pub restart_nonce: String,
}

impl Handoff {
    /// Check the protocol version. Callers must also authenticate and match
    /// both identifiers against the durable journal before taking any action.
    pub fn supports_version(&self) -> bool {
        self.version == HANDOFF_VERSION
    }
}

/// Result of a handoff after durable completion or recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffResult {
    pub version: u32,
    pub transaction_id: String,
    pub restart_nonce: String,
    pub outcome: Outcome,
}

/// The updater never treats a failed recovery as a successful update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Committed,
    RolledBack,
    RecoveryRequired,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_wire_shape_and_unknown_fields() {
        let input = r#"{"version":1,"transaction_id":"transaction","restart_nonce":"nonce"}"#;
        let request: Handoff = serde_json::from_str(input).unwrap();
        assert_eq!(serde_json::to_string(&request).unwrap(), input);
        assert!(request.supports_version());
        let mut unsupported = request.clone();
        unsupported.version = 2;
        assert!(!unsupported.supports_version());
        assert!(serde_json::from_str::<Handoff>(
            r#"{"version":1,"transaction_id":"transaction","restart_nonce":"nonce","path":"x"}"#
        )
        .is_err());
        let result = HandoffResult {
            version: HANDOFF_VERSION,
            transaction_id: request.transaction_id,
            restart_nonce: request.restart_nonce,
            outcome: Outcome::RecoveryRequired,
        };
        assert_eq!(
            serde_json::from_str::<HandoffResult>(&serde_json::to_string(&result).unwrap())
                .unwrap(),
            result
        );
    }
}
