use super::*;
use fuzukue_server_protocol::citations::{LiteratureIssue, LiteratureItem, LiteratureMatch};

impl Locations {
    pub(super) fn fetch_literature(&mut self, cx: &mut Context<Self>) {
        let Some([file]) = self.result.as_ref().map(|r| r.definitions.as_slice()) else {
            return;
        };
        let offset = self
            .literature
            .as_ref()
            .and_then(|p| p.next_offset)
            .unwrap_or_default();
        let request = Request::ListCitationLiterature {
            document: self.root.id.clone(),
            key: self.key.clone(),
            bib_file: file.clone(),
            offset,
        };
        let address = self.address;
        self.error = None;
        self.pending = Some(cx.spawn(async move |list, cx| {
            let reply = wire::command(address, &request).await;
            let _ = list.update(cx, |this, cx| {
                this.pending = None;
                match reply {
                    Ok(Response::CitationLiterature(page)) => {
                        if let Some(previous) = &mut this.literature {
                            if previous.revision == page.revision {
                                previous.items.extend(page.items);
                                previous.review_needed.extend(page.review_needed);
                                previous.next_offset = page.next_offset;
                            } else {
                                this.literature = None;
                                this.review_open = false;
                                this.error = Some(this.locale.text("citations-stale"));
                            }
                        } else {
                            this.literature = Some(page);
                        }
                        this.literature_pages=this.literature_pages.saturating_sub(1);
                        if this.literature_pages>0 && this.literature.as_ref().is_some_and(|p|p.next_offset.is_some()) {
                            this.fetch_literature(cx);
                        }
                    }
                    Ok(Response::Error { code, .. }) if code == "unsupported_capability" => {
                        this.error = Some(this.locale.text("citations-literature-unsupported"));
                    }
                    _ => this.error = Some(this.locale.text("citations-failed")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn literature_rows(
        &self,
        page: &CitationLiterature,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locale = self.locale;
        let muted = cx.theme().muted_foreground;
        let mut rows = v_flex()
            .id(if self.review_open {
                "citation-review"
            } else {
                "citation-literature"
            })
            .min_w_0()
            .max_h(height)
            .overflow_y_scroll()
            .gap_2()
            .text_sm();
        for issue in &page.issues {
            let message = match issue {
                LiteratureIssue::UnsupportedStore => {
                    locale.text("citations-store-version").to_owned()
                }
                LiteratureIssue::InvalidStore => locale.text("citations-store-invalid").to_owned(),
                LiteratureIssue::ConcurrentHeads => {
                    locale.text("citations-store-conflict").to_owned()
                }
                LiteratureIssue::InvalidPool { path } => {
                    format!("{} · {path}", locale.text("citations-pool-invalid"))
                }
                LiteratureIssue::LimitExceeded => {
                    locale.text("citations-literature-limit").to_owned()
                }
            };
            rows = rows.child(div().flex_none().child(message));
        }
        if self.review_open {
            rows = rows.children(self.review_rows(page, cx));
        } else if page.items.is_empty() && page.issues.is_empty() {
            rows = rows.child(
                div()
                    .text_color(muted)
                    .child(locale.text("citations-literature-none")),
            );
        }
        let items = if self.review_open {
            &[][..]
        } else {
            page.items.as_slice()
        };
        for (i, item) in items.iter().enumerate() {
            let mut row = v_flex()
                .id(format!("citation-literature-{i}"))
                .flex_none()
                .min_w_0()
                .gap_1()
                .py_2()
                .border_t_1()
                .border_color(cx.theme().border);
            match item {
                LiteratureItem::Claim {
                    id,
                    statement,
                    role,
                    record,
                    source,
                    matched_by,
                    location,
                    record_release,
                    source_release,
                    cited_release,
                    review,
                } => {
                    let label = self.role_label(*role);
                    let method = match matched_by {
                        LiteratureMatch::Bibkey => locale.text("citations-bibkey"),
                        LiteratureMatch::Doi => "DOI",
                        LiteratureMatch::Arxiv => "arXiv",
                    };
                    let mut evidence = vec![format!("{label} · {record}"), source.clone()];
                    if let Some(loc) = location {
                        evidence.push(loc.clone());
                    }
                    let mut editions =
                        vec![format!("{} ({method})", locale.text("citations-candidate"))];
                    if let Some(release) = record_release {
                        editions.push(format!(
                            "{} {release}",
                            locale.text("citations-record-release")
                        ));
                    }
                    if let Some(release) = source_release {
                        editions.push(format!(
                            "{} {release}",
                            locale.text("citations-source-release")
                        ));
                    }
                    if let Some(release) = cited_release {
                        editions.push(format!(
                            "{} {release}",
                            locale.text("citations-cited-release")
                        ));
                    }
                    row = row
                        .child(
                            div()
                                .font_semibold()
                                .child(format!("{} · {id}", locale.text("citations-claim"))),
                        )
                        .child(div().child(statement.clone()))
                        .child(div().child(evidence.join(" · ")))
                        .child(div().text_color(muted).child(editions.join(" · ")));
                    if let Some(old) = review {
                        let reviewer = old
                            .reviewer
                            .as_ref()
                            .map(|name| format!("{} {name}", locale.text("citations-reviewer")))
                            .unwrap_or_else(|| {
                                locale.text("citations-reviewer-unknown").to_owned()
                            });
                        let mut details =
                            vec![locale.text("citations-provenance").to_owned(), reviewer];
                        details.extend(
                            [&old.date, &old.result, &old.report]
                                .into_iter()
                                .flatten()
                                .cloned(),
                        );
                        row = row.child(div().text_color(muted).child(details.join(" · ")));
                    }
                }
                LiteratureItem::Correspondence { group, members } => {
                    row = row
                        .child(
                            div()
                                .font_semibold()
                                .child(format!("{} · {group}", locale.text("citations-group"))),
                        )
                        .child(div().text_color(muted).child(members.join("  ↔  ")));
                }
            }
            rows = rows.child(row);
        }
        rows.when(
            page.next_offset.is_some() && self.pending.is_none(),
            |rows| {
                rows.child(
                    touch_button("citation-literature-more")
                        .ghost()
                        .label(locale.text(if self.review_open {
                            "citations-review-more"
                        } else {
                            "citations-literature-more"
                        }))
                        .on_click(cx.listener(|this, _, _, cx| this.fetch_literature(cx))),
                )
            },
        )
    }
}
