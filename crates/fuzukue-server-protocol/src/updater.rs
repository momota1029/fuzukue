//! Server-to-updater handoff for the Windows EXE migration.
//!
//! The updater must independently authenticate and validate the journal and
//! all referenced artifacts before using this protocol to switch versions.

use serde::{Deserialize, Serialize};

/// Version of the handoff format.
pub const HANDOFF_VERSION: u32 = 1;

/// Maximum UTF-8 byte length of a handoff request or result.
pub const MAX_HANDOFF_BYTES: usize = 1024;

/// A request to resume the durable transaction identified by the journal.
///
/// The updater obtains paths, process identities, and artifact claims from
/// the validated journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub version: u32,
    pub transaction_id: String,
    pub restart_nonce: String,
}

impl Handoff {
    /// Validate the version and identifier syntax before authenticating the
    /// caller and comparing the request to the durable journal.
    pub fn is_valid(&self) -> bool {
        self.version == HANDOFF_VERSION
            && valid_identifier(&self.transaction_id)
            && valid_identifier(&self.restart_nonce)
    }
}

fn valid_identifier(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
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

impl HandoffResult {
    /// Check that this result refers to the validated request. The receiver
    /// must also reconcile the durable transaction and readiness evidence.
    pub fn matches(&self, request: &Handoff) -> bool {
        request.is_valid()
            && self.version == request.version
            && self.transaction_id == request.transaction_id
            && self.restart_nonce == request.restart_nonce
    }
}

/// Final result of switching versions while the server was stopped.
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
        let input = r#"{"version":1,"transaction_id":"0123456789abcdef0123456789abcdef","restart_nonce":"fedcba9876543210fedcba9876543210"}"#;
        let request: Handoff = serde_json::from_str(input).unwrap();
        assert_eq!(serde_json::to_string(&request).unwrap(), input);
        assert!(request.is_valid());

        let mut unsupported = request.clone();
        unsupported.version = 2;
        assert!(!unsupported.is_valid());
        unsupported.version = HANDOFF_VERSION;
        unsupported.restart_nonce.make_ascii_uppercase();
        assert!(!unsupported.is_valid());
        assert!(serde_json::from_str::<Handoff>(
            r#"{"version":1,"transaction_id":"transaction","restart_nonce":"nonce","path":"x"}"#
        )
        .is_err());

        let mut result = HandoffResult {
            version: HANDOFF_VERSION,
            transaction_id: request.transaction_id.clone(),
            restart_nonce: request.restart_nonce.clone(),
            outcome: Outcome::RecoveryRequired,
        };
        assert_eq!(
            serde_json::from_str::<HandoffResult>(&serde_json::to_string(&result).unwrap())
                .unwrap(),
            result
        );
        assert!(result.matches(&request));
        result.restart_nonce = result.transaction_id.clone();
        assert!(!result.matches(&request));
    }
}
