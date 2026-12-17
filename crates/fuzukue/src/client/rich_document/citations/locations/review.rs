use super::*;
use fuzukue_server_protocol::citations::{
    EvidenceClass, EvidenceRole, ReleaseComparison, ReviewRow, SavedRun,
};
use gpui_kit::AnyElement;

impl Locations {
    pub(super) fn role_label(&self, role: EvidenceRole) -> &'static str {
        self.locale.text(match role {
            EvidenceRole::Supports => "citations-supports",
            EvidenceRole::Against => "citations-against",
            EvidenceRole::Null => "citations-null",
            EvidenceRole::Context => "citations-context",
        })
    }

    fn review_link(
        &self,
        id: String,
        site: &CitationLocation,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let site = site.clone();
        let hover = cx.theme().muted;
        v_flex()
            .id(id)
            .min_w_0()
            .min_h(crate::sizes::CONTROL_HEIGHT)
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .child(
                div()
                    .text_color(cx.theme().link)
                    .child(format!("{} · {}:{}", site.file, site.line, site.column)),
            )
            .child(div().child(site.preview.clone()))
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.jump_to(site.clone(), true, window, cx)
                }),
            )
    }

    pub(super) fn review_rows(
        &self,
        page: &CitationLiterature,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let locale = self.locale;
        let muted = cx.theme().muted_foreground;
        let link = cx.theme().link;
        let mut rows = Vec::new();
        let plain = |s: String| div().flex_none().text_color(muted).child(s);
        rows.push(plain(locale.text("citations-review-scope").to_owned()).into_any_element());
        for (index, item) in page.review_needed.iter().enumerate() {
            let mut row = v_flex()
                .id(format!("citation-check-{index}"))
                .flex_none()
                .min_w_0()
                .gap_1();
            match item {
                ReviewRow::Claim {
                    id,
                    classification,
                    target,
                } => {
                    let class = locale.text(match classification {
                        EvidenceClass::Conflict => "citations-conflict",
                        EvidenceClass::Single => "citations-single",
                        EvidenceClass::Multiple => "citations-multiple",
                        EvidenceClass::Unsupported => "citations-no-support",
                    });
                    row = row
                        .pt_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(div().font_semibold().child(format!(
                            "{} · {id}  /  {class}",
                            locale.text("citations-claim")
                        )))
                        .child(self.review_link(format!("citation-claim-{index}"), target, cx));
                }
                ReviewRow::Evidence {
                    role,
                    record,
                    target,
                    location,
                    record_release,
                    source_release,
                    state,
                    matched_by,
                    cited_release,
                    ..
                } => {
                    let mut labels = vec![
                        self.role_label(*role).to_owned(),
                        record.clone(),
                        target.file.clone(),
                    ];
                    labels.extend(location.iter().cloned());
                    if let Some(state) = state.as_deref().filter(|s| *s != "current") {
                        labels.push(
                            locale
                                .text(match state {
                                    "corrected" => "citations-corrected",
                                    "retracted" => "citations-retracted",
                                    "superseded" => "citations-superseded",
                                    _ => "citations-source-unknown",
                                })
                                .to_owned(),
                        );
                    }
                    let mut editions = vec![
                        format!(
                            "{} {}",
                            locale.text("citations-record-release"),
                            record_release.as_deref().unwrap_or("—")
                        ),
                        format!(
                            "{} {}",
                            locale.text("citations-source-release"),
                            source_release.as_deref().unwrap_or("—")
                        ),
                    ];
                    if matched_by.is_some() {
                        editions.push(format!(
                            "{} {}",
                            locale.text("citations-cited-release"),
                            cited_release.as_deref().unwrap_or("—")
                        ));
                    }
                    labels.push(
                        locale
                            .text(match item.release_comparison() {
                                ReleaseComparison::Match => "citations-release-matches",
                                ReleaseComparison::Changed => "citations-release-differs",
                                ReleaseComparison::Unknown => "citations-release-unknown",
                            })
                            .to_owned(),
                    );
                    let site = target.clone();
                    let hover = cx.theme().muted;
                    row = row
                        .px_2()
                        .min_h(crate::sizes::CONTROL_HEIGHT)
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |row| row.bg(hover))
                        .child(
                            div()
                                .font_semibold()
                                .text_color(link)
                                .child(labels.join(" · ")),
                        )
                        .child(plain(editions.join(" · ")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.jump_to(site.clone(), true, window, cx)
                        }));
                }
                ReviewRow::Search { id, counts, .. } => {
                    let c = counts;
                    let mut labels = vec![
                        format!(
                            "{id} · {} {}/{}",
                            locale.text("citations-screened"),
                            c.screened,
                            c.hits
                        ),
                        format!("{} {}", locale.text("citations-included"), c.included),
                        format!("{} {}", locale.text("citations-excluded"), c.excluded),
                    ];
                    for (key, count) in [
                        (
                            "citations-incomplete",
                            c.screened
                                .saturating_sub(c.included.saturating_add(c.excluded)),
                        ),
                        ("citations-outside", c.outside),
                        ("citations-duplicates", c.duplicates),
                    ] {
                        if count > 0 {
                            labels.push(format!("{} {count}", locale.text(key)));
                        }
                    }
                    if c.stale {
                        labels.push(locale.text("citations-search-stale").to_owned());
                    }
                    row = row.px_2().child(plain(labels.join(" · ")));
                }
                ReviewRow::Dependent {
                    id,
                    via,
                    target,
                    anchor,
                    run,
                    excerpt,
                } => {
                    let label = match id.split_once(':').map(|(ns, _)| ns) {
                        Some("lit") => locale.text("citations-dependent-claim"),
                        Some("cite") => locale.text("citations-related-site"),
                        Some("method") => locale.text("citations-method"),
                        Some("writing") => locale.text("citations-manuscript"),
                        _ => locale.text("citations-teaching"),
                    };
                    row = row
                        .pt_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .font_semibold()
                                .child(format!("{label} · {via} → {id}")),
                        )
                        .child(self.review_link(format!("citation-dependent-{index}"), target, cx));
                    if let Some(anchor) = anchor {
                        row = row.child(plain(format!(
                            "{} {anchor}",
                            locale.text("citations-anchor")
                        )));
                    }
                    if let Some(e) = excerpt {
                        let status = if e.changed {
                            "citations-excerpt-changed"
                        } else if e.target.is_some() {
                            "citations-excerpt"
                        } else {
                            "citations-excerpt-missing"
                        };
                        row = row.child(plain(format!(
                            "{} · {} · {}:{}–{}",
                            locale.text(status),
                            e.citation,
                            e.path,
                            e.first_line,
                            e.last_line
                        )));
                        if let Some(site) = &e.target {
                            row = row.child(self.review_link(
                                format!("citation-excerpt-{index}"),
                                site,
                                cx,
                            ));
                        }
                    }
                    if let Some(run) = run {
                        row = row.child(
                            div()
                                .text_color(link)
                                .child(locale.text("citations-run-preview")),
                        );
                        match run {
                            SavedRun::Missing => {
                                row = row
                                    .child(plain(locale.text("citations-run-missing").to_owned()))
                            }
                            SavedRun::Invalid => {
                                row = row
                                    .child(plain(locale.text("citations-run-invalid").to_owned()))
                            }
                            SavedRun::Recorded {
                                date,
                                exit,
                                stdout_fp,
                                files,
                                definition_changed,
                                ..
                            } => {
                                row = row.child(plain(format!(
                                    "{date} · {} {exit} · {} {stdout_fp}",
                                    locale.text("citations-exit"),
                                    locale.text("citations-output")
                                )));
                                if *definition_changed {
                                    row = row.child(plain(
                                        locale.text("citations-run-changed").to_owned(),
                                    ));
                                }
                                for (file, fp) in files {
                                    row = row.child(plain(format!(
                                        "{file} · {}",
                                        fp.as_deref().unwrap_or("—")
                                    )));
                                }
                            }
                        }
                    }
                }
                ReviewRow::Unavailable { path } => {
                    let label = if path.is_empty() {
                        "citations-literature-limit"
                    } else {
                        "citations-pool-invalid"
                    };
                    row = row.child(div().child(format!("{} {path}", locale.text(label))));
                }
            }
            rows.push(row.into_any_element());
        }
        if page.next_offset.is_none() {
            rows.push(plain(locale.text("citations-review-sites").to_owned()).into_any_element());
            for (i, site) in self
                .result
                .iter()
                .flat_map(|r| &r.locations)
                .enumerate()
                .filter(|(_, s)| !s.listed)
            {
                rows.push(
                    div()
                        .id(format!("citation-review-site-{i}"))
                        .flex_none()
                        .min_h(crate::sizes::CONTROL_HEIGHT)
                        .cursor_pointer()
                        .text_color(link)
                        .child(format!("{}:{} · {}", site.file, site.line, site.preview))
                        .on_click(cx.listener(move |this, _, window, cx| this.jump(i, window, cx)))
                        .into_any_element(),
                );
            }
        }
        rows
    }
}
