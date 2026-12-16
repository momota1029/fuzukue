use std::ops::Range;

use fuzukue_server_protocol::{valid_document_text, DocumentRoute, DocumentSnapshot};
use sha2::{Digest, Sha256};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Purpose {
    Research,
    Review,
}

impl Purpose {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Research => "literature-draft-research",
            Self::Review => "literature-draft-review",
        }
    }

    pub(super) fn instruction(self) -> &'static str {
        match self {
            Self::Research => "literature-instruction-research",
            Self::Review => "literature-instruction-review",
        }
    }
}

pub(super) fn selected_text(body: &str, range: Range<usize>) -> Option<&str> {
    body.get(range)
        .filter(|text| !text.trim().is_empty() && valid_document_text(text))
}

// Match the exporter's body boundary, including any UTF-8 BOM and front matter.
fn body_start(text: &str) -> usize {
    let without_bom = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = text.len() - without_bom.len();
    let mut lines = without_bom.split_inclusive('\n');
    let Some(first) = lines.next().filter(|line| line.trim() == "---") else {
        return bom;
    };
    let mut end = bom + first.len();
    for line in lines {
        end += line.len();
        if matches!(line.trim(), "---" | "...") {
            return end;
        }
    }
    bom
}

#[derive(Clone)]
pub(super) struct Passage {
    pub(super) file: DocumentFile,
    pub(super) base: DocumentSnapshot,
    range: Range<usize>,
    reference: String,
    entry: String,
}

impl Passage {
    fn new(
        file: DocumentFile,
        base: DocumentSnapshot,
        entry: &str,
        body: &str,
        range: Range<usize>,
    ) -> Result<Self> {
        ensure!(
            selected_text(body, range.clone()).is_some(),
            "Invalid passage"
        );
        let start = body_start(&base.text);
        ensure!(
            &base.text[start..] == body,
            "The index and the document differ"
        );
        let range = start + range.start..start + range.end;
        let identity = serde_json::to_vec(&(&file, &base.revision, entry, range.start, range.end))?;
        let reference = format!("lit-{:x}", Sha256::digest(identity));
        Ok(Self {
            file,
            base,
            range,
            reference,
            entry: entry.into(),
        })
    }

    pub(super) fn id(&self) -> &str {
        &self.reference
    }

    pub(super) fn reference_data(&self) -> serde_json::Value {
        let line = |offset| {
            self.base.text.as_bytes()[..offset]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
                + 1
        };
        let mut data = serde_json::json!({
            "reference_id": self.reference,
            "claim_id": self.entry,
            "document_id": self.file.id,
            "revision": self.base.revision,
            "start_byte": self.range.start,
            "end_byte_exclusive": self.range.end,
            "start_line": line(self.range.start),
            "end_line": line(self.range.end - 1),
            "passage": &self.base.text[self.range.clone()],
        });
        // The actual locator remains in the request's routing metadata.
        if self.file.locator.root_id != ENVIRONMENT_DOCUMENT_ROOT {
            data["document"] = serde_json::json!(self.file.locator);
        }
        data
    }

    pub(super) fn replacement(&self, text: &str) -> Option<String> {
        if !self.base.is_valid()
            || !valid_document_text(text)
            || self.base.text[self.range.clone()] == *text
        {
            return None;
        }
        let mut updated = self.base.text.clone();
        updated.replace_range(self.range.clone(), text);
        valid_document_text(&updated).then_some(updated)
    }

    pub(super) fn draft_message(
        &self,
        locale: fuzukue_i18n::Locale,
        purpose: Purpose,
        instructions: &str,
    ) -> String {
        format!(
            "{}\n{}\n\n{}\n\n{}",
            locale.text("literature-scope"),
            locale.text(purpose.instruction()),
            instructions,
            self.reference_data()
        )
    }
}

#[derive(Clone)]
pub(super) struct Selection {
    pub(super) generation: String,
    pub(super) index: usize,
    pub(super) entry: String,
    pub(super) card: DocumentLocator,
    pub(super) body: String,
    pub(super) range: Range<usize>,
}

impl Selection {
    pub(super) async fn resolve(
        &self,
        address: SocketAddr,
        index_file: &DocumentFile,
    ) -> Result<Passage> {
        let (location, manifest) = manifest(address, index_file).await?;
        ensure!(
            manifest.generation == self.generation
                && manifest
                    .entries
                    .get(self.index)
                    .is_some_and(|entry| entry.kind == Kind::Claim && entry.id == self.entry),
            "Index changed"
        );
        let detail = detail(
            address,
            location.detail(&self.generation, self.index),
            &self.entry,
            Kind::Claim,
        )
        .await?;
        ensure!(
            detail.body == self.body
                && detail
                    .card
                    .as_deref()
                    .and_then(|card| location.reference(card, Target::Claim))
                    .as_ref()
                    == Some(&self.card),
            "Passage changed"
        );
        let file = resolve(address, self.card.clone()).await?;
        let base = file.read_bounded_text(address, DETAIL_LIMIT).await?;
        if file.locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
            revalidate(address, &file).await?;
        }
        Passage::new(file, base, &self.entry, &self.body, self.range.clone())
    }
}

pub(super) async fn send(
    address: SocketAddr,
    file: DocumentFile,
    title: String,
    client_request_id: String,
    text: String,
) -> Result<String> {
    let response = super::super::wire::command(
        address,
        &Request::PostDocumentInstruction {
            document_id: file.id,
            client_request_id,
            route: DocumentRoute::Passage {
                locator: file.locator,
                title,
            },
            text,
        },
    )
    .await?;
    match response {
        Response::Accepted { thread_id, .. } => Ok(thread_id),
        _ => anyhow::bail!("Could not confirm passage request"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passage() -> Passage {
        Passage::new(
            DocumentFile {
                id: "fixture-doc".into(),
                locator: DocumentLocator {
                    toryo_id: "fixture".into(),
                    root_id: "workspace".into(),
                    relative_path: "Lantern/pool/claims/library.md".into(),
                },
            },
            DocumentSnapshot::new("---\nclass: conflict\n---\n前 雨の日 後\n".into()),
            "library",
            "前 雨の日 後\n",
            4..13,
        )
        .unwrap()
    }

    #[test]
    fn literature_selection_uses_utf8_and_only_transfers_the_range() {
        let passage = passage();
        let data = passage.reference_data();
        assert_eq!(data["document_id"], "fixture-doc");
        assert_eq!(data["start_line"], 4);
        assert_eq!(data["passage"], "雨の日");
        assert!(selected_text("雨", 1..3).is_none());
        assert!(selected_text("雨", 0..0).is_none());
        assert!(!data.to_string().contains("class: conflict"));
        assert!(!data.to_string().contains(" 後"));
    }

    #[test]
    fn literature_reference_identity_is_stable_and_document_specific() {
        let passage = passage();
        assert_eq!(passage.id(), self::passage().id());
        let mut other = passage.file.clone();
        other.id = "other".into();
        let other = Passage::new(
            other,
            passage.base.clone(),
            "library",
            "前 雨の日 後\n",
            4..13,
        )
        .unwrap();
        assert_ne!(other.id(), passage.id());
        assert_ne!(Purpose::Research.key(), Purpose::Review.key());
        let locale = fuzukue_i18n::Locale::JAPANESE;
        assert_ne!(
            passage.draft_message(locale, Purpose::Research, ""),
            passage.draft_message(locale, Purpose::Review, "")
        );
    }

    #[test]
    fn literature_environment_passage_keeps_host_path_out_of_message() {
        let mut passage = passage();
        passage.file.locator.root_id = ENVIRONMENT_DOCUMENT_ROOT.into();
        passage.file.locator.relative_path = "/fixture/Private Shelf/Lantern/pool/claims/library.md".into();
        let data = passage.reference_data();
        assert_eq!(data["document_id"], "fixture-doc");
        assert_eq!(data["passage"], "雨の日");
        assert!(data.get("document").is_none());
        let message = passage.draft_message(fuzukue_i18n::Locale::JAPANESE, Purpose::Review, "");
        assert!(!message.contains("/fixture/Private Shelf"));
    }

    #[test]
    fn literature_proposal_preserves_unselected_text_and_refuses_stale_export() {
        let passage = passage();
        assert_eq!(
            passage.replacement("晴れの日").unwrap(),
            "---\nclass: conflict\n---\n前 晴れの日 後\n"
        );
        assert!(passage.replacement("雨の日").is_none());
        assert!(Passage::new(passage.file, passage.base, "library", "雨の日", 0..9).is_err());
    }
}
