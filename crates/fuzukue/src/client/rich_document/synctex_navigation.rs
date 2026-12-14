//! Remote SyncTeX integration points. No navigation or requests yet.
use super::*;
use fuzukue_server_protocol::Request;
use gpui_pdf::PdfEvent;

impl remote::Remote {
    fn locate_request(&self, event: &PdfEvent) -> Option<Request> {
        let PdfEvent::PageClicked {
            page,
            x,
            y,
            secondary: true,
            click_count: 1,
            ..
        } = *event
        else {
            return None;
        };
        if !self.writing.synctex_navigation {
            return None;
        }
        Some(Request::LocatePdf {
            document: self.file.id.clone(),
            pdf_revision: self.pdf_revision.clone()?,
            page,
            x: x.try_into().ok()?,
            y: y.try_into().ok()?,
        })
    }
}

impl Viewer {
    pub(super) fn on_remote_pdf_event(
        &mut self,
        event: &PdfEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(request) = self.remote.as_ref().and_then(|r| r.locate_request(event)) {
            self.locate_pdf(request, window, cx);
        }
    }

    fn locate_pdf(&mut self, _request: Request, _window: &mut Window, _cx: &mut Context<Self>) {}

    pub(super) fn show_in_pdf(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        // Resolve the active source caret and the reference PDF's build together.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_content::DocumentFile;
    use fuzukue_i18n::Locale;
    use fuzukue_server_protocol::{DocumentLocator, PdfRevision};

    #[test]
    fn only_a_modified_click_on_a_negotiated_build_prepares_a_lookup() {
        let file = DocumentFile {
            id: "pdf".into(),
            locator: DocumentLocator {
                toryo_id: "host".into(),
                root_id: "root".into(),
                relative_path: "paper.pdf".into(),
            },
        };
        let viewer = Viewer::remote(
            "127.0.0.1:1".parse().unwrap(),
            file,
            Locale::JAPANESE,
            px(0.),
        );
        let mut remote = viewer.remote.unwrap();
        let click = |secondary, click_count| PdfEvent::PageClicked {
            page: 2,
            x: 0.25,
            y: 0.75,
            position: Point::default(),
            secondary,
            click_count,
        };
        let modified = click(true, 1);
        remote.writing.synctex_navigation = true;
        assert!(remote.locate_request(&modified).is_none());
        let build = PdfRevision::from_build(b"pdf", b"sync");
        remote.pdf_revision = Some(build.clone());
        remote.writing.synctex_navigation = false;
        remote.writing.citations = true;
        assert!(remote.locate_request(&modified).is_none());
        remote.writing.synctex_navigation = true;
        assert!(remote.locate_request(&click(false, 1)).is_none());
        assert!(remote.locate_request(&click(true, 2)).is_none());
        assert!(matches!(
            remote.locate_request(&modified),
            Some(Request::LocatePdf { document, pdf_revision, page: 2, x, y })
                if document == "pdf" && pdf_revision == build
                    && f32::from(x) == 0.25 && f32::from(y) == 0.75
        ));
    }
}
