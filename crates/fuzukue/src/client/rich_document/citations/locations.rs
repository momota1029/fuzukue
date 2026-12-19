use super::*;
use crate::research::sources::{Candidate, Review, span};
use crate::document_content::DocumentFile;
use fuzukue_server_protocol::{CitationLiterature, CitationLocation, CitationLocations};

mod literature;
mod review;

struct Locations {
    owner: WeakEntity<Viewer>,
    root: DocumentFile,
    address: SocketAddr,
    locale: Locale,
    key: String,
    bib_file: Option<String>,
    result: Option<CitationLocations>,
    can_read_literature: bool,
    literature: Option<CitationLiterature>,
    review_open: bool,
    literature_pages: u32,
    pending: Option<Task<()>>,
    error: Option<&'static str>,
}

impl Viewer {
    pub(in crate::rich_document) fn show_citing_locations(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) || window.has_marked_text(cx) || self.tex_composing(cx) {
            return;
        }
        let Some(target) = Target::active(self) else {
            return;
        };
        let (source, caret) = target.snapshot(cx);
        let Some(key) = insertion::key_at(&source, caret) else {
            self.notice = Some(self.locale().text("citations-at-key").into());
            cx.notify();
            return;
        };
        self.open_citation_locations(key, None, window, cx);
    }

    pub(in crate::rich_document) fn open_citation_locations(
        &mut self,
        key: String,
        bib_file: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_locations(key,bib_file,0,window,cx);
    }

    pub(in crate::rich_document) fn citation_literature(
        &mut self,
        key: String,
        pages: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_locations(key, None, pages, window, cx);
    }

    fn open_locations(
        &mut self,
        key: String,
        bib_file: Option<String>,
        literature_pages: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self
            .remote
            .as_ref()
            .filter(|r| r.writing.citation_locations)
        else {
            return;
        };
        let locale = remote.locale;
        if self.notice.as_deref() == Some(locale.text("citations-at-key")) {
            self.notice = None;
            cx.notify();
        }
        let owner = cx.weak_entity();
        let list = cx.new(|cx| {
            let mut list = Locations {
                owner,
                root: remote.file.clone(),
                address: remote.address,
                locale,
                key,
                bib_file,
                result: None,
                can_read_literature: remote.writing.citation_literature
                    && remote.file.locator.root_id
                        != fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT,
                literature: None,
                review_open: false,
                literature_pages,
                pending: None,
                error: None,
            };
            list.fetch(cx);
            list
        });
        window.open_dialog(cx, move |dialog, _, cx| {
            let title = if list.read(cx).review_open {
                locale.text("citations-review-needed")
            } else if list.read(cx).literature.is_some() {
                locale.text("citations-literature")
            } else {
                locale.text("citations-show")
            };
            dialog
                .close_button(false)
                .title(crate::sizes::dialog_title(
                    title,
                    locale.text("fuzukue-client-close"),
                ))
                .w(px(660.))
                .on_ok(|_, _, _| false)
                .child(list.clone())
        });
    }
}

impl Locations {
    fn fetch(&mut self, cx: &mut Context<Self>) {
        let offset = self
            .result
            .as_ref()
            .and_then(|r| r.next_offset)
            .unwrap_or_default();
        let request = Request::ListCitationLocations {
            document: self.root.id.clone(),
            key: self.key.clone(),
            bib_file: self.bib_file.clone(),
            offset,
        };
        let address = self.address;
        self.error = None;
        self.pending = Some(cx.spawn(async move |list, cx| {
            let reply = wire::command(address, &request).await;
            let _ = list.update(cx, |this, cx| {
                this.pending = None;
                match reply {
                    Ok(Response::CitationLocations(page)) => {
                        if let Some(result) = &mut this.result {
                            if result.root == page.root && result.definitions == page.definitions {
                                result.locations.extend(page.locations);
                                result.next_offset = page.next_offset;
                            } else {
                                this.error = Some(this.locale.text("citations-stale"));
                            }
                        } else {
                            this.result = Some(page);
                            if this.literature_pages>0 && this.can_read_literature {
                                this.fetch_literature(cx);
                            }
                        }
                    }
                    Ok(Response::Error { code, .. }) if code == "unsupported_capability" => {
                        this.error = Some(this.locale.text("citations-locations-unsupported"));
                    }
                    _ => this.error = Some(this.locale.text("citations-failed")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn jump(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(site) = self
            .result
            .as_ref()
            .and_then(|r| r.locations.get(index))
            .cloned()
        else {
            return;
        };
        self.jump_to(site, false, window, cx);
    }

    fn jump_to(
        &mut self,
        site: CitationLocation,
        project: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let address = self.address;
        let root = self.root.clone();
        let review = if self.review_open {
            let Some([file]) = self.result.as_ref().map(|r| r.definitions.as_slice()) else {
                return;
            };
            let Some(page) = &self.literature else { return };
            Some(Review::from_target(root.id.clone(), self.key.clone(), file.clone(), page, &site))
        } else {
            None
        };
        self.error = None;
        self.pending = Some(cx.spawn_in(window, async move |list, cx| {
            // A changed upstream source invalidates a review jump even if
            // the selected dependent card itself is byte-for-byte unchanged.
            let current = match &review {
                Some(review) => review.check(address).await.is_ok(),
                None => true,
            };
            let target = if current {
                read_location(address, &root, &site, project).await
            } else {
                None
            };
            let _ = list.update_in(cx, |this, window, cx| {
                this.pending = None;
                let Some((file, text)) = target else {
                    this.error = Some(this.locale.text("citations-stale"));
                    cx.notify();
                    return;
                };
                window.close_dialog(cx);
                let _ = this.owner.update(cx, |viewer, cx| {
                    if viewer
                        .remote
                        .as_ref()
                        .is_some_and(|r| r.file == root && r.address == address)
                    {
                        let label = format!("{} · {}:{}", site.file, site.line, site.column);
                        let target = review.and_then(|review| Some(Candidate {
                            file: file.clone(),
                            selection: Some((site.revision.clone(), span(site.range.start..site.range.end)?)),
                            review: Some(review),
                        }));
                        viewer.open_source_range(
                            file,
                            text,
                            site.range.start..site.range.end,
                            label,
                            window,
                            cx,
                        );
                        viewer.remote.as_mut().unwrap().navigation.review_target = target;
                    }
                });
            });
        }));
        cx.notify();
    }
}

// Saved citation sites use the manuscript directory. Review targets are
// relative to the same registered workspace, including for nested manuscripts.
async fn read_location(
    address: SocketAddr,
    root: &DocumentFile,
    site: &CitationLocation,
    project: bool,
) -> Option<(DocumentFile, String)> {
    if !synctex_navigation::valid_path(&site.file) {
        return None;
    }
    let mut locator = root.locator.clone();
    locator.relative_path = if project {
        if locator.root_id == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            return None;
        }
        site.file.clone()
    } else {
        sibling_path(&locator.relative_path, &site.file)?
    };
    let file = if locator == root.locator {
        root.clone()
    } else {
        DocumentFile::resolve(address, locator).await.ok()?
    };
    let snapshot = file.read_text(address).await.ok()?;
    if snapshot.revision != site.revision
        || snapshot
            .text
            .get(site.range.start..site.range.end)?
            .is_empty()
    {
        return None;
    }
    Some((file, snapshot.text))
}

impl Render for Locations {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let hover = cx.theme().muted;
        let locale = self.locale;
        let mut header = h_flex().min_w_0().gap_2().child(
            div()
                .flex_1()
                .font_semibold()
                .text_color(cx.theme().link)
                .truncate()
                .child(self.key.clone()),
        );
        if let Some(page) = &self.literature {
            if self.review_open || !page.review_needed.is_empty() || page.next_offset.is_some() {
                header = header.child(
                    touch_button("citation-toggle-review")
                        .ghost()
                        .label(locale.text(if self.review_open {
                            "citations-literature"
                        } else {
                            "citations-review-needed"
                        }))
                        .disabled(self.pending.is_some())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.review_open = !this.review_open;
                            this.error = None;
                            cx.notify();
                        })),
                );
            }
            header = header.child(
                touch_button("citation-return-sites")
                    .ghost()
                    .label(locale.text("citations-return-sites"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pending = None;
                        this.literature = None;
                        this.review_open = false;
                        this.error = None;
                        cx.notify();
                    })),
            );
        } else if self.can_read_literature
            && self.result.as_ref().is_some_and(|r| {
                r.definitions.len() == 1 && r.locations.first().is_some_and(|site| !site.listed)
            })
        {
            header = header.child(
                touch_button("citation-open-literature")
                    .ghost()
                    .label(locale.text("citations-literature"))
                    .disabled(self.pending.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.fetch_literature(cx))),
            );
        }
        let mut body = v_flex()
            .id("citation-locations")
            .min_w_0()
            .gap_2()
            .child(header);
        if let Some(result) = &self.result {
            let definitions = match result.definitions.as_slice() {
                [] => locale.text("citations-undefined").to_owned(),
                [file] => file.clone(),
                files => format!(
                    "{} · {}",
                    locale.text("citations-ambiguous"),
                    files.join(", ")
                ),
            };
            body = body.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .truncate()
                    .child(format!("{} · {}", result.root, definitions)),
            );
            let height = (window.viewport_size().height - px(260.)).clamp(px(120.), px(430.));
            if let Some(page) = &self.literature {
                body = body.child(self.literature_rows(page, height, cx));
            } else {
                let mut rows = v_flex()
                    .id("citation-sites")
                    .min_w_0()
                    .max_h(height)
                    .overflow_y_scroll();
                if result.locations.is_empty() || result.locations[0].listed {
                    rows = rows.child(
                        div()
                            .py_2()
                            .text_sm()
                            .text_color(muted)
                            .child(locale.text("citations-none")),
                    );
                }
                let mut previous = None;
                for (index, site) in result.locations.iter().enumerate() {
                    let group = (site.listed, &site.file);
                    if previous != Some(group) {
                        let label = if site.listed {
                            format!("{} · {}", locale.text("citations-listed"), site.file)
                        } else {
                            site.file.clone()
                        };
                        rows = rows.child(
                            div()
                                .flex_none()
                                .pt_3()
                                .pb_1()
                                .text_sm()
                                .font_semibold()
                                .truncate()
                                .child(label),
                        );
                        previous = Some(group);
                    }
                    rows =
                        rows.child(
                            h_flex()
                                .id(format!("citation-site-{index}"))
                                .flex_none()
                                .min_h(crate::sizes::CONTROL_HEIGHT)
                                .px_2()
                                .gap_2()
                                .rounded_md()
                                .text_sm()
                                .cursor_pointer()
                                .hover(move |row| row.bg(hover))
                                .child(
                                    div()
                                        .flex_none()
                                        .min_w(px(62.))
                                        .text_color(cx.theme().link)
                                        .child(format!("{}:{}", site.line, site.column)),
                                )
                                .child(div().flex_1().min_w_0().child(site.preview.clone()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.jump(index, window, cx)
                                })),
                        );
                }
                body = body.child(rows);
                if result.next_offset.is_some() && self.pending.is_none() {
                    body = body.child(
                        touch_button("citation-more")
                            .ghost()
                            .label(locale.text("citations-more"))
                            .on_click(cx.listener(|this, _, _, cx| this.fetch(cx))),
                    );
                }
            }
        }
        let status = self.error.or_else(|| {
            self.pending
                .as_ref()
                .map(|_| locale.text("citations-searching"))
        });
        body.when_some(status, |body, text| {
            body.child(
                div()
                    .id(if self.error.is_some() {
                        "citation-error"
                    } else {
                        "citation-loading"
                    })
                    .text_sm()
                    .text_color(muted)
                    .child(text),
            )
        })
    }
}
