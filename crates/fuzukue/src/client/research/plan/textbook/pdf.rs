//! Registered PDFs use the host. Selected supplements are read by digest from the local library.
//! The host resolves a registered document and checks the approved SHA-256 for each batch.
use super::*;
use crate::reading::{
    supplements::{Library, Part, Target},
    Source,
};
use crate::{
    document_content::{DocumentFile, Media},
    wire,
};
use fuzukue_server_protocol::{negotiation::PDF_BATCH, Request, Response, DOCUMENT_CHUNK_BYTES};
use std::{collections::VecDeque, num::NonZeroU32, sync::Arc, time::Duration};

const BATCHES: usize = 32;
const MAX_PAGES: u32 = 16;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::research) struct PdfPage {
    pub document_id: String,
    // This remains the parent page for a linked figure.
    pub page: NonZeroU32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplement: Option<Supplement>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::research) struct Supplement {
    pub target: Target,
    pub label: String,
}

impl Supplement {
    pub fn title(&self, l: fuzukue_i18n::Locale) -> String {
        let part = match self.target.part {
            Part::Page(n) => format!("PDF p. {n}"),
            Part::Member(n) => format!("ZIP #{n}"),
            Part::Image => l.text("paper-image").to_owned(),
        };
        format!(
            "{} · {} · {} · {part}",
            self.label,
            l.text("paper-tab"),
            self.target.sha256.chars().take(12).collect::<String>()
        )
    }

    pub fn is_pdf(&self) -> bool {
        matches!(self.target.part, Part::Page(_))
    }

    pub(super) fn valid(&self) -> bool {
        crate::reading::supplements::valid_label(&self.label)
            && self.target.sha256.len() == 64
            && self.target.sha256.bytes().all(|c| c.is_ascii_hexdigit())
            && !matches!(self.target.part, Part::Page(0) | Part::Member(0))
    }

    fn read(&self, root: &std::path::Path, source: &Source, quote: bool) -> Result<String> {
        let (_, bytes) = Library::load(root, source)?.read(root, &self.target)?;
        if !quote {
            return Ok(String::new());
        }
        let Part::Page(n) = self.target.part else {
            anyhow::bail!("Not a PDF page")
        };
        std::panic::catch_unwind(|| {
            let doc = gpui_pdf::parse(Arc::new(bytes)).ok()?;
            Some(
                gpui_pdf::extract_page_text(&doc, n - 1)
                    .map(|p| p.text())
                    .unwrap_or_default(),
            )
        })
        .ok()
        .flatten()
        .ok_or_else(|| anyhow::anyhow!("Cannot read supplement"))
    }
}

pub(super) fn edition(file: &DocumentFile, version: &str) -> Source {
    Source {
        locator: file.locator.clone(),
        sha256: version.into(),
    }
}

impl Material {
    pub(in crate::research::plan) fn supplements(
        &self,
        root: &std::path::Path,
    ) -> Result<Vec<(PdfPage, String)>> {
        let file = self
            .pdf()
            .ok_or_else(|| anyhow::anyhow!("Missing parent PDF"))?;
        let library = Library::load(root, &edition(file, &self.version))?;
        library
            .figures
            .iter()
            .flat_map(|figure| figure.targets.iter().map(move |target| (figure, target)))
            .map(|(figure, target)| {
                let page = u32::try_from(figure.paper.page())?.try_into()?;
                let item = library
                    .item(target)
                    .ok_or_else(|| anyhow::anyhow!("Missing file"))?;
                Ok((
                    PdfPage {
                        document_id: file.id.clone(),
                        page,
                        supplement: Some(Supplement {
                            target: target.clone(),
                            label: figure.label.clone(),
                        }),
                    },
                    item.name.clone(),
                ))
            })
            .collect()
    }
}

impl Material {
    pub(in crate::research) fn pdf(&self) -> Option<&DocumentFile> {
        match &self.resource {
            Resource::File { file } if matches!(file.media(), Media::Pdf) => Some(file),
            _ => None,
        }
    }
}

impl PdfPage {
    pub(super) fn matches(&self, link: &sources::ReviewLink, version: &str) -> bool {
        self.supplement.is_none()
            && link.source.source() == self.document_id
            && link.source.sha256() == version
            && matches!(link.source.location(), SourceLocation::PdfPage { page } if *page == self.page)
    }

    pub(super) fn marker(&self, m: &Material, line: usize, text: &str) -> String {
        let hash = digest(&serde_json::to_string(&(m, self, line, text)).unwrap());
        format!("[{}]", &hash[..12])
    }

    fn passage(
        &self,
        source: usize,
        m: &Material,
        line: usize,
        text: &str,
        kyogo: Option<sources::ReviewLink>,
    ) -> Passage {
        Passage {
            source,
            version: m.version.clone(),
            line,
            text: text.into(),
            tag: self.marker(m, line, text),
            pdf: Some(self.clone()),
            card: None,
            kyogo,
        }
    }
}

#[derive(Clone)]
pub(in crate::research) enum SearchMode {
    Supplement {
        source: usize,
        location: PdfPage,
        quote: bool,
    },
    All,
    Continue,
    Page {
        source: usize,
        page: NonZeroU32,
        visual: bool,
    },
}

#[derive(Default)]
pub(in crate::research) struct SearchStatus {
    pub progress: Option<(usize, u32)>,
    pub pages: usize,
    pub notices: Vec<(&'static str, String)>,
    pub omitted: usize,
    queue: VecDeque<(usize, u32)>,
    ranked: Vec<(usize, Passage)>,
    query: Vec<String>,
}

impl SearchStatus {
    pub fn more(&self) -> bool {
        !self.queue.is_empty()
    }

    pub(in crate::research::plan) fn exclude(&mut self, tag: &str) {
        self.ranked.retain(|(_, p)| p.tag != tag);
    }

    fn warn(&mut self, key: &'static str, source: usize, page: u32) {
        if self.notices.len() < 8 {
            self.notices.push((key, format!("#{source} · p. {page}")));
        } else {
            self.omitted += 1;
        }
    }
}

const FAILED: &str = "book-pdf-extractor";
const INVALID: &str = "book-pdf-invalid";
const CHANGED: &str = "plan-changed-help";
const LIMIT: &str = "book-pdf-limit";

fn unpack(
    response: Response,
    id: &str,
    version: &str,
    first: u32,
    last: u32,
) -> std::result::Result<Vec<String>, &'static str> {
    match response {
        Response::PdfBatch {
            document_id,
            revision,
            first: start,
            pages,
        } if document_id == id
            && revision == version
            && first == start
            && !pages.is_empty()
            && pages.len() <= (last - first + 1) as usize
            && pages.iter().map(|page| page.len() + 1).sum::<usize>() <= DOCUMENT_CHUNK_BYTES =>
        {
            Ok(pages)
        }
        Response::Error { code, .. } => Err(match code.as_str() {
            "revision_changed" | "forbidden" | "not_found" | "rename_pending" => CHANGED,
            "invalid_request" => INVALID,
            "file_too_large" => LIMIT,
            _ => FAILED,
        }),
        _ => Err(CHANGED),
    }
}

async fn read(
    address: SocketAddr,
    file: &DocumentFile,
    version: &str,
    first: u32,
    last: u32,
) -> std::result::Result<Vec<String>, &'static str> {
    let mut connection = wire::Connection::connect(address)
        .await
        .map_err(|_| FAILED)?;
    if connection.supports(PDF_BATCH) != Some(true) {
        return Err(FAILED);
    }
    connection
        .send(&Request::ReadPdfBatch {
            document_id: file.id.clone(),
            revision: version.to_owned(),
            first,
            last,
        })
        .await
        .map_err(|_| FAILED)?;
    // Allow the host's 15 second decoder deadline plus transport time.
    let response = smol::future::race(
        async { connection.receive_document().await.map_err(|_| FAILED) },
        async {
            smol::Timer::after(Duration::from_secs(20)).await;
            Err(FAILED)
        },
    )
    .await?;
    unpack(response, &file.id, version, first, last)
}

// The author can cite an image page without Poppler. Check the page tree with
// the same parser as the viewer. Never turn a note or a file name into a quote.
async fn page_count(address: SocketAddr, file: &DocumentFile, version: &str) -> Result<usize> {
    let Some((revision, bytes, _)) = file
        .read_binary(address, fuzukue_i18n::Locale::JAPANESE)
        .await?
    else {
        anyhow::bail!("PDF changed");
    };
    ensure!(revision == version);
    smol::unblock(move || {
        gpui_pdf::parse(Arc::new(bytes))
            .map(|doc| doc.pages().len())
            .map_err(|_| anyhow::anyhow!("Unreadable PDF"))
    })
    .await
}

// Poppler can return an entire paragraph as one line. Keep exact UTF-8
// substrings and use the identical segmentation during review.
fn extracts(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .flat_map(|mut rest| {
            std::iter::from_fn(move || {
                rest = rest.trim_start();
                if rest.is_empty() {
                    return None;
                }
                let mut end = rest.floor_char_boundary(LINE_BYTES);
                if end < rest.len() {
                    if let Some(at) = rest[..end]
                        .rfind(char::is_whitespace)
                        .filter(|at| *at > LINE_BYTES / 2)
                    {
                        end = at;
                    }
                }
                let quote = rest[..end].trim_end();
                rest = &rest[end..];
                Some(quote)
            })
        })
        .filter(|s| !s.contains('\0') && !s.is_empty())
}

pub(super) async fn verify(
    address: SocketAddr,
    file: &DocumentFile,
    version: &str,
    selected: &[&Passage],
) -> Result<()> {
    let count = if selected
        .iter()
        .any(|p| p.line == 0 || p.pdf.as_ref().is_some_and(|l| l.supplement.is_some()))
    {
        page_count(address, file, version).await?
    } else {
        0
    };
    let mut pages = std::collections::BTreeSet::new();
    for p in selected {
        let location = p
            .pdf
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Missing PDF location"))?;
        ensure!(location.document_id == file.id && p.version == version);
        if let Some(extra) = location.supplement.clone() {
            ensure!(location.page.get() as usize <= count && p.kyogo.is_none());
            let source = edition(file, version);
            let quote = p.line > 0;
            let text =
                smol::unblock(move || extra.read(&crate::client_state_dir(), &source, quote))
                    .await
                    .map_err(|_| anyhow::Error::msg("paper-changed"))?;
            ensure!(!quote || extracts(&text).nth(p.line - 1) == Some(p.text.as_str()));
            continue;
        }
        if p.line == 0 {
            ensure!(location.page.get() as usize <= count);
        } else {
            pages.insert(location.page);
        }
        if let Some(k) = &p.kyogo {
            ensure!(location.matches(k, version) && k.review.check(address).await.is_ok());
        }
    }
    for page in pages {
        let text = read(address, file, version, page.get(), page.get())
            .await
            .map_err(anyhow::Error::msg)?
            .remove(0);
        for p in selected.iter().filter(|p| {
            p.line > 0
                && p.pdf
                    .as_ref()
                    .is_some_and(|l| l.supplement.is_none() && l.page == page)
        }) {
            ensure!(extracts(&text).nth(p.line - 1) == Some(p.text.as_str()));
        }
    }
    Ok(())
}

impl Search {
    fn scan_pdf(
        &mut self,
        source: usize,
        m: &Material,
        page: NonZeroU32,
        text: &str,
        links: &[sources::ReviewLink],
        manual: bool,
    ) -> bool {
        let location = PdfPage {
            supplement: None,
            document_id: m.pdf().unwrap().id.clone(),
            page,
        };
        let mut edges = links.iter().filter(|k| location.matches(k, &m.version));
        let kyogo = match (edges.next(), edges.next()) {
            (Some(k), None) => Some(k.clone()),
            _ => None,
        };
        let mut readable = false;
        for (n, quote) in extracts(text).enumerate() {
            readable = true;
            let score = self.score(quote) + usize::from(manual) + 4 * usize::from(kyogo.is_some());
            if score == 0 {
                continue;
            }
            // When scores tie, let another document contribute before
            // repeated hits in the same source exhaust the shortlist.
            let mut pos = self.hits.partition_point(|(s, _)| *s >= score);
            if !self.hits[..pos].iter().any(|(_, p)| p.source == source) {
                if let Some(i) = (0..pos).find(|&i| {
                    self.hits[i].0 == score
                        && self.hits[..i]
                            .iter()
                            .any(|(_, p)| p.source == self.hits[i].1.source)
                }) {
                    pos = i;
                }
            }
            if pos < MAX_PASSAGES {
                self.hits.insert(
                    pos,
                    (
                        score,
                        location.passage(source, m, n + 1, quote, kyogo.clone()),
                    ),
                );
                self.hits.truncate(MAX_PASSAGES);
            }
        }
        readable
    }

    pub(super) async fn find(
        mut self,
        address: SocketAddr,
        plan: &Plan,
        links: Vec<sources::ReviewLink>,
        mode: SearchMode,
        mut status: SearchStatus,
        mut progress: impl FnMut(usize, u32) -> bool,
    ) -> Result<(Vec<Passage>, SearchStatus)> {
        let links = Arc::new(links);
        let manual = matches!(mode, SearchMode::Page { .. });
        match mode {
            SearchMode::Supplement {
                source,
                location,
                quote,
            } => {
                let m = &plan.materials[source - 1];
                let file = m.pdf().ok_or_else(|| anyhow::Error::msg(CHANGED))?;
                ensure!(
                    file.id == location.document_id
                        && m.resource.check(address).await.as_ref() == Some(&m.version)
                );
                let extra = location
                    .supplement
                    .clone()
                    .ok_or_else(|| anyhow::Error::msg(INVALID))?;
                let parent = edition(file, &m.version);
                let text =
                    smol::unblock(move || extra.read(&crate::client_state_dir(), &parent, quote))
                        .await
                        .map_err(|_| anyhow::Error::msg("paper-changed"))?;
                let hits = if quote {
                    let mut budget = PASSAGE_BYTES;
                    extracts(&text)
                        .take(MAX_PASSAGES)
                        .enumerate()
                        .map_while(|(i, line)| {
                            budget = budget.checked_sub(line.len())?;
                            Some(location.passage(source, m, i + 1, line, None))
                        })
                        .collect()
                } else {
                    vec![location.passage(source, m, 0, "", None)]
                };
                return Ok((hits, status));
            }
            SearchMode::All => {
                status.query = self.query.clone();
                for (i, m) in plan.materials.iter().enumerate() {
                    if m.pdf().is_some() {
                        status.queue.push_back((i + 1, 1));
                        continue;
                    }
                    if matches!(&m.resource, Resource::File { file } if !matches!(file.media(), Media::Text))
                    {
                        continue;
                    }
                    ensure!(
                        progress(i + 1, 0)
                            && m.resource.check(address).await.as_ref() == Some(&m.version)
                    );
                    let text = read_material(address, m).await?;
                    let material = m.clone();
                    let reviews = links.clone();
                    self = smol::unblock(move || {
                        self.scan(i + 1, &material, &text, &reviews);
                        self
                    })
                    .await;
                }
            }
            SearchMode::Continue => {
                ensure!(self.query == status.query);
                self.hits = std::mem::take(&mut status.ranked);
            }
            SearchMode::Page { source, page, .. } => status.queue.push_back((source, page.get())),
        }
        for _ in 0..BATCHES {
            let Some((source, first)) = status.queue.pop_front() else {
                break;
            };
            let m = &plan.materials[source - 1];
            let file = m.pdf().unwrap();
            ensure!(progress(source, first));
            match m.resource.check(address).await {
                Some(now) if now == m.version => {}
                Some(_) => return Err(anyhow::Error::msg("book-pdf-changed")),
                None => return Err(anyhow::Error::msg("research-source-unavailable")),
            }
            if let SearchMode::Page {
                page, visual: true, ..
            } = mode
            {
                if page_count(address, file, &m.version)
                    .await
                    .is_ok_and(|n| first as usize <= n)
                {
                    let location = PdfPage {
                        supplement: None,
                        document_id: file.id.clone(),
                        page,
                    };
                    self.hits
                        .push((1, location.passage(source, m, 0, "", None)));
                    status.pages += 1;
                } else {
                    status.warn(INVALID, source, first);
                }
                break;
            }
            let mut width = if manual { 1 } else { MAX_PAGES };
            let result = loop {
                let batch = read(address, file, &m.version, first, first + width - 1).await;
                if matches!(&batch, Err(LIMIT)) && width > 1 {
                    ensure!(progress(source, first));
                    width /= 2;
                } else {
                    break batch;
                }
            };
            let mut pages = match result {
                Ok(pages) => pages,
                Err(CHANGED) => return Err(anyhow::Error::msg(CHANGED)),
                Err(key) => {
                    // One very dense page must not hide later readable pages.
                    if key == LIMIT && !manual {
                        status.queue.push_back((source, first + 1));
                    }
                    status.warn(key, source, first);
                    continue;
                }
            };
            // Poppler clips the final batch. Keep one lookahead page to avoid
            // probing beyond an exact multiple and mistaking EOF for a failure.
            if !manual && pages.len() == width as usize {
                if width > 1 {
                    pages.pop();
                }
                status.queue.push_back((source, first + pages.len() as u32));
            }
            status.pages += pages.len();
            let reviews = links.clone();
            let material = m.clone();
            (self, status) = smol::unblock(move || {
                for (offset, text) in pages.into_iter().enumerate() {
                    let page = NonZeroU32::new(first + offset as u32).unwrap();
                    if !self.scan_pdf(source, &material, page, &text, &reviews, manual) {
                        status.warn("book-pdf-empty", source, page.get());
                    }
                }
                (self, status)
            })
            .await;
        }
        if status.more() {
            status.ranked = self.hits.clone();
        }
        let hits = self.finish();
        for k in hits.iter().filter_map(|p| p.kyogo.as_ref()) {
            ensure!(k.review.check(address).await.is_ok());
        }
        Ok((hits, status))
    }
}

// Keep claims already attached to the edited draft. Manual additions also keep
// other selected evidence whenever the same six-item / 3 KiB budget allows.
pub(super) fn merge(
    old: &[Passage],
    draft: &str,
    hits: Vec<Passage>,
    manual: bool,
) -> Vec<Passage> {
    let mut out = Vec::<Passage>::new();
    let mut bytes = 0;
    let cited = old.iter().filter(|p| draft.contains(&p.tag)).cloned();
    for p in cited
        .chain(hits)
        .chain(old.iter().filter(|_| manual).cloned())
    {
        if out.len() == MAX_PASSAGES {
            break;
        }
        if bytes + p.text.len() <= PASSAGE_BYTES && !out.iter().any(|hit| hit.tag == p.tag) {
            bytes += p.text.len();
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::DocumentLocator;

    fn material(id: &str) -> Material {
        Material {
            resource: Resource::File {
                file: DocumentFile {
                    id: id.into(),
                    locator: DocumentLocator {
                        toryo_id: "host".into(),
                        root_id: "fixture".into(),
                        relative_path: format!("private/{id}/paper.pdf"),
                    },
                },
            },
            version: digest("same synthetic edition"),
        }
    }

    #[test]
    fn duplicate_titles_across_large_collections_keep_exact_pages_after_restart() -> Result<()> {
        let mut plan = super::super::tests::unit_plan();
        plan.materials = (1..=100).map(|i| material(&format!("doc-{i}"))).collect();
        let mut search = Search::new(&plan.steps[0], "sunset");
        let page = NonZeroU32::new(18).unwrap();
        assert!(!search.scan_pdf(1, &plan.materials[0], page, " \n\n", &[], false));
        for (i, m) in plan.materials.iter().enumerate() {
            search.scan_pdf(i + 1, m, page, &"sunset\n".repeat(100), &[], false);
            assert!(search.hits.len() <= MAX_PASSAGES);
        }
        search.scan_pdf(
            100,
            &plan.materials[99],
            page,
            "Gauge Reading sunset",
            &[],
            false,
        );
        let hits = search.finish();
        assert_eq!(hits[0].source, 100);
        assert_eq!(hits[1].source, 1);
        assert_eq!(hits[2].source, 2);
        assert_ne!(hits[1].tag, hits[2].tag);
        let mut claim = String::from("Evening reading");
        assert!(hits[0].cite(&mut claim) && hits[2].cite(&mut claim));
        let selected = vec![hits[0].clone(), hits[2].clone()];
        plan.save_draft(0, claim.clone(), selected.clone())?;
        plan.approve()?;
        plan.submit(0, plan.steps[0].proof().unwrap())?;
        let mut restored: Plan = serde_json::from_slice(&serde_json::to_vec(&plan)?)?;
        restored.validate()?;
        assert_eq!(restored.steps[0].text(), claim);
        let brief = restored.book_brief(0)?;
        assert_eq!(brief["passages"][0]["document_id"], "doc-100");
        assert_eq!(brief["passages"][1]["page"], 18);
        assert_eq!(brief["passages"][1]["edition"], plan.materials[1].version);
        assert!(brief.to_string().len() < 12 * 1024 && !brief.to_string().contains("private/"));
        for field in ["source", "page", "id", "text", "edition"] {
            let mut tampered = restored.clone();
            let p = &mut tampered.steps[0].section.as_mut().unwrap().passages[0];
            match field {
                "page" => p.pdf.as_mut().unwrap().page = NonZeroU32::new(17).unwrap(),
                "id" => p.pdf.as_mut().unwrap().document_id = "doc-1".into(),
                "source" => p.source = 1,
                "text" => p.text.push('!'),
                _ => p.version = digest("different edition"),
            }
            assert!(tampered.validate().is_err());
        }
        restored.review(0, "Verified".into(), true)?;
        let mut changed = restored.materials.clone();
        changed[99].version = digest("replacement");
        restored.set_goal(restored.artifact.clone(), changed);
        assert!(restored.steps[0].review == Review::Outdated);
        assert!(restored
            .findings(0, &claim, &[])
            .iter()
            .any(|f| f.message == "book-bad-cite"));
        Ok(())
    }

    #[test]
    fn manual_page_keeps_cited_text_and_never_invents_a_scan_quote() -> Result<()> {
        let mut plan = super::super::tests::unit_plan();
        let mut search = Search::new(&plan.steps[0], "missing");
        search.scan(1, &plan.materials[0], "Gauge = 1", &[]);
        let lines = search.finish();
        assert!(serde_json::to_value(&lines[0])?.get("pdf").is_none());
        let mut claim = String::new();
        lines[0].cite(&mut claim);
        let m = material("scan");
        let location = PdfPage {
            supplement: None,
            document_id: "scan".into(),
            page: NonZeroU32::new(2).unwrap(),
        };
        let visual = location.passage(2, &m, 0, "", None);
        assert!(!visual.cite(&mut claim));
        claim.push_str("The chart shows a rise");
        assert!(visual.cite(&mut claim));
        let mut search = Search::new(&plan.steps[0], "missing");
        search.scan_pdf(2, &m, location.page, &"あ".repeat(1500), &[], true);
        let found = search.finish();
        assert!(found.len() > 1 && found.iter().all(|p| p.text.len() <= LINE_BYTES));
        let refs = merge(&lines, &claim, vec![visual], true);
        assert_eq!(refs.len(), 2);
        plan.materials.push(m);
        plan.save_draft(0, claim, refs)?;
        let brief = plan.book_brief(0)?;
        assert_eq!(brief["passages"].as_array().unwrap().len(), 1);
        assert_eq!(brief["passages"][0]["line"], 1);
        Ok(())
    }

    #[test]
    fn distinguish_extractor_failure_empty_page_and_mismatched_batches() {
        let parse = |reply| unpack(reply, "doc", "saved", 2, 3);
        let error = |code: &str| Response::Error {
            code: code.into(),
            message: String::new(),
        };
        let batch = |first, pages| Response::PdfBatch {
            document_id: "doc".into(),
            revision: "saved".into(),
            first,
            pages,
        };
        assert_eq!(parse(error("unsupported_capability")), Err(FAILED));
        assert_eq!(parse(error("toryo_unavailable")), Err(FAILED));
        assert_eq!(parse(error("revision_changed")), Err(CHANGED));
        assert_eq!(parse(error("forbidden")), Err(CHANGED));
        assert_eq!(parse(error("invalid_request")), Err(INVALID));
        assert_eq!(
            parse(batch(2, vec![String::new(), "harbor".into()])).unwrap()[1],
            "harbor"
        );
        assert!(parse(batch(1, vec!["wrong".into()])).is_err());
        assert!(parse(batch(2, vec!["x".repeat(DOCUMENT_CHUNK_BYTES)])).is_err());
        assert!(parse(batch(2, vec![String::new(); 3])).is_err());
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Client {
    // Exercise the same saved locator and excerpt selection as the editor,
    // independently of the live provider and without opening a chat.
    pub(crate) async fn check_linked_figure(
        address: SocketAddr,
        file: DocumentFile,
        version: String,
    ) -> Result<()> {
        let m = Material {
            resource: Resource::File { file },
            version,
        };
        let mut step = Step::book_step(false, vec![]);
        step.title = "Fig. 2".into();
        step.output = "Compare panels".into();
        step.criteria = "Compare arrivals".into();
        let mut plan = Plan {
            revision: 1,
            artifact: "Fictional moths".into(),
            book: Some(Book {
                audience: "Students".into(),
                goals: "Read the chart".into(),
                ..Default::default()
            }),
            materials: vec![m.clone()],
            steps: vec![step],
            ..Default::default()
        };
        let mut choices = m.supplements(&crate::client_state_dir())?;
        ensure!(choices.len() == 1);
        let (location, _) = choices.remove(0);
        let mut parent = location.clone();
        parent.supplement = None;
        let main = parent.passage(1, &m, 0, "", None);
        let visual = location.passage(1, &m, 0, "", None);
        ensure!(main.tag != visual.tag);
        let search = Search::new(&plan.steps[0], "");
        let (quotes, _) = search
            .find(
                address,
                &plan,
                vec![],
                SearchMode::Supplement {
                    source: 1,
                    location,
                    quote: true,
                },
                SearchStatus::default(),
                |_, _| true,
            )
            .await?;
        let excerpt = quotes
            .into_iter()
            .find(|p| p.text.contains("24"))
            .ok_or_else(|| anyhow::anyhow!("Missing fictional observation"))?;
        let mut draft = "Panel B".to_owned();
        ensure!(main.cite(&mut draft) && visual.cite(&mut draft) && excerpt.cite(&mut draft));
        plan.save_draft(0, draft, vec![main, visual, excerpt])?;
        let restored: Plan = serde_json::from_slice(&serde_json::to_vec(&plan)?)?;
        restored.validate()?;
        let brief = restored.book_brief(0)?;
        ensure!(brief["passages"].as_array().unwrap().len() == 1);
        ensure!(brief["passages"][0]["supplement"]["part"]["Page"] == 1);
        ensure!(
            !brief.to_string().contains("publisher.invalid")
                && !brief.to_string().contains("S1.pdf")
        );
        verify_passages(address, &restored, &[0]).await?;
        let p = &mut plan.steps[0].section.as_mut().unwrap().passages[2];
        p.pdf
            .as_mut()
            .unwrap()
            .supplement
            .as_mut()
            .unwrap()
            .target
            .part = Part::Page(2);
        ensure!(plan.validate().is_err());
        Ok(())
    }
}
