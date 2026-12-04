//! Job-local skill content, selected without filesystem discovery.
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// One selected element of a specific extension distribution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PinnedSkill {
    pub extension_id: String,
    pub distribution_version: String,
    pub distribution_digest: String,
    pub element_id: String,
    /// UTF-8 skill text, exactly as selected by the submitter.
    pub content: String,
    /// Lowercase hexadecimal SHA-256 of the UTF-8 content bytes.
    pub content_sha256: String,
}

impl PinnedSkill {
    /// Compute the digest to use when constructing a pinned skill.
    pub fn hash_content(content: &str) -> String {
        format!("{:x}", Sha256::digest(content.as_bytes()))
    }
}

/// The complete, ordered selection for one job. Empty is an explicit selection.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SkillSnapshot {
    skills: Vec<PinnedSkill>,
}

impl SkillSnapshot {
    /// Reject mismatched content hashes, missing identities, and duplicate elements.
    pub fn new(skills: Vec<PinnedSkill>) -> Result<Self, crate::Error> {
        let mut ids = BTreeSet::new();
        for skill in &skills {
            if skill.extension_id.is_empty()
                || skill.distribution_version.is_empty()
                || skill.distribution_digest.is_empty()
                || skill.element_id.is_empty()
                || skill.content_sha256 != PinnedSkill::hash_content(&skill.content)
                || !ids.insert((&skill.extension_id, &skill.element_id))
            {
                return Err(crate::Error::InvalidInput);
            }
        }
        Ok(Self { skills })
    }

    pub fn skills(&self) -> &[PinnedSkill] {
        &self.skills
    }
}

// Apply the same validation to requests and persisted records, including after restart.
impl<'de> Deserialize<'de> for SkillSnapshot {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            skills: Vec<PinnedSkill>,
        }
        let wire = Wire::deserialize(deserializer)?;
        Self::new(wire.skills).map_err(serde::de::Error::custom)
    }
}
