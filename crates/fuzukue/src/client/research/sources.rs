//! A question grants no file authority. Resolve only explicitly selected
//! opaque IDs through the current endpoint, never a citation string or path.
mod sheet;
#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(crate) use sheet::Sheet;
#[cfg(test)]
mod tests;
mod view;

use super::{transport, Connection};
use crate::{
    document_content::{Content, DocumentFile, Media, ReadResponseError},
    wire,
};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    citations::{ReleaseComparison, ReviewRow},
    research_desk::ResearchAction,
    source_reference::{SourceLocation as Location, SourceReference as Reference},
    EventBody, Request, Response,
};
use gpui_kit::SvgRenderer;
use gpui_pdf::NormRect;
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, ops::Range};

type Result<T> = std::result::Result<T, &'static str>;
const CHANGED: &str = "research-source-changed";
const UNKNOWN: &str = "research-source-unavailable";
const DENIED: &str = "research-source-denied";
const INVALID: &str = "research-source-location";
const AMBIGUOUS: &str = "research-source-ambiguous";
const DIRTY: &str = "research-source-dirty";
const UNSUPPORTED: &str = "research-source-unsupported";

/// Device-only evidence from an explicit jump in the existing review list.
/// The revision covers the whole literature response, including other edges.
/// A release comparison is a warning, never a means of finding a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Review {
    pub root: String,
    pub key: String,
    pub bib_file: String,
    pub revision: String,
    pub releases: Vec<String>,
    pub comparison: String,
}

impl Review {
    pub fn from_target(
        root: String,
        key: String,
        bib_file: String,
        page: &fuzukue_server_protocol::CitationLiterature,
        target: &fuzukue_server_protocol::CitationLocation,
    ) -> Self {
        let mut edges = page.review_needed.iter().filter(
            |row| matches!(row, ReviewRow::Evidence { target: site, .. } if site == target),
        );
        let mut releases = vec![];
        let mut comparison = "citations-release-unknown";
        if let (
            Some(
                row @ ReviewRow::Evidence {
                    record_release,
                    source_release,
                    cited_release,
                    ..
                },
            ),
            None,
        ) = (edges.next(), edges.next())
        {
            releases = [record_release, source_release, cited_release]
                .map(|v| v.clone().unwrap_or_else(|| "—".into()))
                .into();
            comparison = match row.release_comparison() {
                ReleaseComparison::Match => "citations-release-matches",
                ReleaseComparison::Changed => "citations-release-differs",
                ReleaseComparison::Unknown => "citations-release-unknown",
            };
        }
        Self {
            root,
            key,
            bib_file,
            revision: page.revision.clone(),
            releases,
            comparison: comparison.into(),
        }
    }
    pub(crate) async fn check(&self, address: SocketAddr) -> Result<()> {
        let query = Request::ListCitationLiterature {
            document: self.root.clone(),
            key: self.key.clone(),
            bib_file: self.bib_file.clone(),
            offset: 0,
        };
        match wire::command(address, &query).await {
            Ok(Response::CitationLiterature(page)) if page.revision == self.revision => Ok(()),
            Ok(Response::CitationLiterature(_)) => Err("research-source-review-changed"),
            Ok(Response::Error { code, .. }) => Err(failure(&code)),
            _ => Err(UNKNOWN),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::research) struct ReviewLink {
    pub question: String,
    pub source: Reference,
    pub review: Review,
}

#[derive(Clone)]
pub(crate) struct Candidate {
    pub file: DocumentFile,
    pub selection: Option<(String, Location)>,
    pub review: Option<Review>,
}

impl Candidate {
    pub fn new(file: DocumentFile) -> Self {
        Self {
            file,
            selection: None,
            review: None,
        }
    }
}

#[derive(Clone)]
struct Link {
    question: String,
    handoff: Option<u64>,
    source: Reference,
    review: Option<Review>,
}

fn failure(code: &str) -> &'static str {
    match code {
        "forbidden" | "permission_denied" | "unauthorized" | "access_denied" => DENIED,
        "not_found" | "document_not_found" => "research-source-missing",
        "ambiguous" => AMBIGUOUS,
        "conflict" | "revision_changed" => CHANGED,
        "unsupported_capability" => UNSUPPORTED,
        _ => UNKNOWN,
    }
}

impl Link {
    fn check(&self, thread: &str, response: Response) -> Result<()> {
        if self.source.scope() != thread {
            return Err(DENIED);
        }
        match response {
            Response::ResearchQuestion {
                thread_id,
                question,
                events,
                ..
            } if thread_id == thread && question.question_id == self.question => {
                if !question.content.sources.contains(&self.source) {
                    return Err("research-source-unlinked");
                }
                if let Some(cursor) = self.handoff {
                    if !events.first().is_some_and(|e| {
                        e.handoff_cursor == cursor
                            && e.event.cursor == cursor
                            && matches!(e.event.body, EventBody::UserMessage { .. })
                    }) {
                        return Err("research-source-unlinked");
                    }
                }
                Ok(())
            }
            Response::Error { code, .. } => Err(failure(&code)),
            _ => Err(DENIED),
        }
    }
    async fn authorize(&self, address: SocketAddr, thread: &str) -> Result<()> {
        if self.source.scope() != thread {
            return Err(DENIED);
        }
        let action = ResearchAction::Get {
            question_id: self.question.clone(),
            after: self.handoff.map_or(0, |n| n.saturating_sub(1)),
        };
        let reply = transport::write(address, thread, action)
            .await
            .map_err(|error| {
                if error == Connection::Unsupported {
                    UNSUPPORTED
                } else {
                    UNKNOWN
                }
            })?;
        self.check(thread, reply)
    }
}

pub(crate) fn span(range: Range<usize>) -> Option<Location> {
    Some(Location::Utf8Span {
        bytes: [range.start.try_into().ok()?, range.end.try_into().ok()?]
            .try_into()
            .ok()?,
    })
}

pub(crate) fn pdf_location(index: usize, rect: Option<NormRect>) -> Option<Location> {
    let page = u32::try_from(index.checked_add(1)?).ok()?.try_into().ok()?;
    Some(match rect {
        None => Location::PdfPage { page },
        Some(r) => Location::PdfRegion {
            page,
            // PdfView supplies normalized rendered coordinates, with crop and
            // intrinsic rotation applied and all viewport transforms removed.
            bounds: [r.x, r.y, r.x + r.w, r.y + r.h]
                .map(f64::from)
                .try_into()
                .ok()?,
        },
    })
}

fn pdf_target(location: &Location, count: usize) -> Result<(usize, Option<NormRect>)> {
    let (page, area) = match location {
        Location::PdfPage { page } => (page, None),
        Location::PdfRegion { page, bounds } => {
            let [x, y, right, bottom] = bounds.edges().map(f32::from);
            (
                page,
                Some(NormRect {
                    x,
                    y,
                    w: right - x,
                    h: bottom - y,
                }),
            )
        }
        _ => return Err(INVALID),
    };
    let index = page.get() as usize - 1;
    if index >= count {
        return Err(INVALID);
    }
    Ok((index, area))
}

fn verify(source: &Reference, saved: &[u8], pdf: bool) -> Result<()> {
    if !source.matches_revision(saved) {
        return Err(CHANGED);
    }
    match source.location() {
        Location::Utf8Span { bytes } if !pdf => std::str::from_utf8(saved)
            .ok()
            .and_then(|s| s.get(bytes.range()))
            .map(|_| ())
            .ok_or(INVALID),
        Location::PdfRegion { .. } | Location::PdfPage { .. } if pdf => Ok(()),
        _ => Err(INVALID),
    }
}

/// A manuscript can span multiple files, including several slices of one
/// input. Resolve each binding once and check every range on that same read.
pub(crate) async fn check_manuscript(
    address: SocketAddr,
    locale: Locale,
    renderer: SvgRenderer,
    thread: &str,
    files: &[(DocumentFile, String)],
    selections: &[(Reference, &str)],
) -> Result<()> {
    if files.is_empty()
        || selections.iter().any(|(r, _)| {
            r.scope() != thread || !files.iter().any(|(file, _)| file.id == r.source())
        })
    {
        return Err(DENIED);
    }
    for (file, revision) in files {
        let candidate = Candidate::new(file.clone());
        let (_, content) = read(
            address,
            locale,
            renderer.clone(),
            thread,
            &file.id,
            Some(&candidate),
            None,
            None,
        )
        .await?;
        let Content::Text(snapshot, _) = content else {
            return Err(UNSUPPORTED);
        };
        if &snapshot.revision != revision {
            return Err(CHANGED);
        }
        for (link, quote) in selections.iter().filter(|(r, _)| r.source() == file.id) {
            if link.utf8_selection(snapshot.text.as_bytes()) != Some(*quote) {
                return Err(CHANGED);
            }
        }
    }
    Ok(())
}

async fn read(
    address: SocketAddr,
    locale: Locale,
    renderer: SvgRenderer,
    thread: &str,
    id: &str,
    candidate: Option<&Candidate>,
    link: Option<&Link>,
    frozen: Option<&Reference>,
) -> Result<(DocumentFile, Content)> {
    if let Some(link) = link {
        link.authorize(address, thread).await?;
    }
    let pin = link.map(|l| &l.source).or(frozen);
    if pin.is_some_and(|s| s.scope() != thread || s.source() != id) {
        return Err(DENIED);
    }
    if let Some(review) = candidate
        .and_then(|c| c.review.as_ref())
        .or_else(|| link?.review.as_ref())
    {
        review.check(address).await?;
    }
    let request = Request::GetDocument {
        document_id: id.into(),
    };
    let file = match wire::command(address, &request).await {
        Ok(Response::Document { document }) if document.id == id => DocumentFile::from(&document),
        Ok(Response::Error { code, .. }) => return Err(failure(&code)),
        _ => return Err(UNKNOWN),
    };
    if candidate.is_some_and(|c| c.file != file) {
        return Err(AMBIGUOUS);
    }
    if matches!(file.media(), Media::Image(_)) {
        return Err(UNSUPPORTED);
    }
    // GetDocument supplies metadata only. This fresh read goes through the
    // document route and Toryo grant even if a tab already has the bytes.
    let content = file
        .read(address, locale, renderer)
        .await
        .map_err(|error| {
            error
                .downcast_ref::<ReadResponseError>()
                .map_or(UNKNOWN, |e| failure(&e.code))
        })?;
    if let Some((revision, _)) = candidate.and_then(|c| c.selection.as_ref()) {
        if revision != content.revision() {
            return Err(CHANGED);
        }
    }
    if let Some(pin) = pin {
        match &content {
            Content::Text(s, _) => verify(pin, s.text.as_bytes(), false)?,
            Content::Pdf { bytes, .. } => verify(pin, bytes, true)?,
            _ => return Err(UNSUPPORTED),
        }
    }
    Ok((file, content))
}
