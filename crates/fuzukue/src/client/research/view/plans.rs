use super::*;
use crate::research::plan::{
    Action, Check, Page, Passage, Phase, Review, Selection, Session, Step,
};
use fuzukue_server_protocol::WorkRole;

fn source_label(resource: &Resource, memo: &str) -> String {
    match resource {
        Resource::File { file } => file.locator.relative_path.clone(),
        Resource::Memo { id } => format!("{memo} · {id}"),
        Resource::Folder { path, .. } => path.clone(),
    }
}

// Preserve the distinguishing part of a path and the edition on narrow desks.
fn pdf_id(file: &crate::document_content::DocumentFile) -> String {
    file.id
        .strip_prefix("document-")
        .unwrap_or(&file.id)
        .chars()
        .take(8)
        .collect()
}

fn pdf_name(file: &crate::document_content::DocumentFile) -> String {
    let path = &file.locator.relative_path;
    let mut parts = path.rsplit(['/', '\\']);
    let name = parts.next().unwrap_or(path);
    let folder = parts.next().map(|f| format!(" · {f}")).unwrap_or_default();
    format!("{} · {name}{folder}", pdf_id(file))
}

fn short_source(resource: &Resource, memo: &str, narrow: bool) -> String {
    let Resource::File { file } = resource else {
        return overview::compact_label(&source_label(resource, memo), 20);
    };
    let mut parts = crate::files_tab::breadcrumbs(&file.locator.relative_path);
    let Some((title, _)) = parts.pop() else {
        return file.locator.relative_path.clone();
    };
    if narrow {
        return title;
    }
    match parts.pop() {
        Some((parent, _)) => format!("{parent} / {title}"),
        None => title,
    }
}

impl Client {
    fn plan_link_label(&self, card: &Card) -> String {
        let l = self.locale;
        match card {
            Card::Note { id } => self
                .research
                .notebook
                .data
                .notes
                .iter()
                .find(|n| &n.id == id)
                .map(|n| n.text.clone())
                .unwrap_or_else(|| l.text("editor-comment-unavailable").into()),
            Card::Question { thread, id } | Card::Result { thread, id, .. } => {
                let question = self
                    .research
                    .overview
                    .rows
                    .iter()
                    .find(|r| &r.thread_id == thread && &r.question_id == id);
                let kind = if let Card::Result { cursor, result, .. } = card {
                    format!("{} #{cursor} · {result}", l.text("research-short-result"))
                } else {
                    self.research_destination(thread)
                };
                format!(
                    "{kind} · {}",
                    question.map_or(id.as_str(), |r| r.text.as_str())
                )
            }
            Card::Resource { resource } => source_label(resource, l.text("desk-memo")),
        }
    }

    pub(super) fn plan_view(&self, s: &Session, narrow: bool, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let plan = &s.plan;
        let group = self
            .research
            .pins
            .layout
            .groups
            .iter()
            .find(|g| g.id == s.store.group);
        let muted = cx.theme().muted_foreground;
        let accent = ink(cx);
        let border = cx.theme().border;
        let btn =
            |id: String, label: String, action: Action, primary: bool| {
                let key = s.key.clone();
                touch_button(id)
                    .when(primary, |b| b.primary())
                    .when(!primary, |b| b.ghost())
                    .disabled(s.busy && !matches!(action, Action::Back | Action::CancelSearch))
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.plan_action(&key, action.clone(), w, cx)
                    }))
            };
        let button = |key: &'static str, action, primary| {
            btn(key.into(), l.text(key).into(), action, primary)
        };
        let row = || h_flex().w_full().min_w_0().gap_1().flex_wrap();
        let field = |i: usize, key: &'static str| {
            v_flex()
                .gap_1()
                .w_full()
                .child(div().font_semibold().text_sm().child(l.text(key)))
                .child(
                    Textarea::new(&s.inputs[i])
                        .aria_label(l.text(key))
                        .disabled(s.busy),
                )
        };
        let hint = |text: String| {
            div()
                .text_sm()
                .text_color(muted)
                .whitespace_normal()
                .child(text)
        };
        let box_ = || {
            v_flex()
                .gap_2()
                .w_full()
                .min_w_0()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(border)
        };
        let choice = |id: String, name: String, selected: bool, action: Action| {
            btn(
                id,
                format!("{}   {name}", if selected { "✓" } else { "○" }),
                action,
                false,
            )
            .w_full()
            .min_w_0()
            .justify_start()
            .when(selected, |b| b.bg(accent.opacity(0.10)).text_color(accent))
        };
        let roles = [
            (WorkRole::Light, "run-light"),
            (WorkRole::Heavy, "run-heavy"),
            (WorkRole::Bulk, "run-bulk"),
        ];
        let role_label = |role| l.text(roles.iter().find(|(r, _)| *r == role).unwrap().1);
        let guidance = |i: usize, text: &str, passages: &[Passage]| {
            let mut info = v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .text_sm()
                .whitespace_normal();
            let affected = plan
                .impact(i)
                .iter()
                .map(|j| format!("#{}", j + 1))
                .collect::<Vec<_>>();
            if !affected.is_empty() {
                info = info.child(hint(format!(
                    "{}  {}",
                    l.text("book-impact"),
                    affected.join(", ")
                )));
            }
            let findings = plan.findings(i, text, passages);
            for item in findings.iter().take(20) {
                let color = if matches!(item.message, "book-hypothesis" | "book-verify") {
                    accent
                } else {
                    cx.theme().danger
                };
                info = info.child(div().text_color(color).child(format!(
                    "{}  ·  {}",
                    l.text(item.message),
                    item.detail
                )));
            }
            if findings.len() > 20 {
                info = info.child(hint(format!("+ {}", findings.len() - 20)));
            }
            info
        };
        let passage_list = |passages: &[Passage], editing: bool| {
            let mut list = v_flex().w_full().min_w_0().gap_2();
            for (j, p) in passages.iter().enumerate() {
                let m = &plan.materials[p.source - 1];
                let source = if let (Some(file), Some(pdf)) = (m.pdf(), &p.pdf) {
                    let parent = format!("PDF · p. {} · {}", pdf.page, pdf_name(file));
                    match &pdf.supplement {
                        Some(extra) => format!("{} · {parent}", extra.title(l)),
                        None => parent,
                    }
                } else {
                    format!(
                        "{} · L{}",
                        short_source(&m.resource, l.text("desk-memo"), narrow),
                        p.line
                    )
                };
                let mut card = box_()
                    .text_sm()
                    .whitespace_normal()
                    .child(
                        div()
                            .font_semibold()
                            .text_color(accent)
                            .child(format!("{}  {}", p.tag, source)),
                    )
                    .child(div().child(if p.text.is_empty() {
                        l.text("book-pdf-visual").to_owned()
                    } else {
                        p.text.clone()
                    }))
                    .child(hint(format!(
                        "#{} · {}  {}",
                        p.source,
                        p.version,
                        p.card.as_deref().unwrap_or_default()
                    )));
                if let Some(k) = &p.kyogo {
                    card = card.child(hint(format!(
                        "kyogo · {} · {} · {}",
                        k.review.key,
                        l.text(&k.review.comparison),
                        k.review.releases.join(" / ")
                    )));
                }
                let mut controls = row();
                if let Some(pdf) = &p.pdf {
                    controls = controls.child(
                        btn(
                            format!("book-page-{j}"),
                            if pdf.supplement.is_some() {
                                l.text("paper-open").to_owned()
                            } else {
                                format!("{} · p. {}", l.text("book-pdf-open"), pdf.page)
                            },
                            Action::OpenPage(p.clone()),
                            false,
                        )
                        .tooltip(source_label(&m.resource, l.text("desk-memo"))),
                    );
                }
                if editing {
                    controls = controls
                        .child(btn(
                            format!("book-cite-{j}"),
                            l.text("book-cite").into(),
                            Action::Cite(j),
                            false,
                        ))
                        .child(btn(
                            format!("book-exclude-{j}"),
                            l.text("book-exclude").into(),
                            Action::Exclude(j),
                            false,
                        ));
                }
                if editing || p.pdf.is_some() {
                    card = card.child(controls);
                }
                list = list.child(card);
            }
            list
        };
        let desc = |step: &Step, steps: &[Step]| {
            let mut details = v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .text_sm()
                .whitespace_normal()
                .child(div().font_semibold().child(step.title.clone()));
            if !step.after.is_empty() {
                let nums = step
                    .after
                    .iter()
                    .filter_map(|dep| steps.iter().position(|p| p.id == *dep))
                    .map(|n| format!("#{}", n + 1))
                    .collect::<Vec<_>>()
                    .join(", ");
                details = details.child(hint(format!("{}  {nums}", l.text("plan-after"))));
            }
            for (key, value) in [
                ("plan-output", &step.output),
                ("plan-criteria", &step.criteria),
                ("plan-evidence", &step.evidence),
            ] {
                if !value.is_empty()
                    && !(key == "plan-evidence"
                        && (step.attempt.is_some() || step.section.is_some()))
                {
                    details = details.child(div().child(format!("{}  ·  {value}", l.text(key))));
                }
            }
            if let Some(unit) = &step.section {
                for (key, value) in [
                    ("book-needs", &unit.requires),
                    ("book-teaches", &unit.teaches),
                    ("book-cards", &unit.cards),
                ] {
                    if !value.is_empty() {
                        details = details.child(hint(format!("{} · {value}", l.text(key))));
                    }
                }
            }
            if let Review::Accepted(note) | Review::Returned(note) = &step.review {
                details = details.child(hint(format!("{}  ·  {note}", l.text("plan-review"))));
            }
            details
        };
        let mut panel = v_flex()
            .w_full()
            .max_w(px(816.))
            .mx_auto()
            .flex_none()
            .px(px(if narrow { 14. } else { 32. }))
            .py(px(if narrow { 16. } else { 32. }))
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .w_full()
                    .child(button("research-back", Action::Back, false))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(muted)
                            .child(group.map_or(String::new(), |g| g.name.clone())),
                    )
                    .child(
                        div()
                            .text_color(accent)
                            .font_semibold()
                            .child(l.text("plan-title")),
                    ),
            );
        if s.busy {
            panel = panel.child(hint(
                l.text(if matches!(s.page, Page::Todos(_)) {
                    "plan-todo-loading"
                } else {
                    "research-source-checking"
                })
                .into(),
            ));
        }
        if let Some(error) = s.error {
            panel = panel.child(
                row()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(l.text(error)),
                    )
                    .when(error == "plan-conflict", |bar| {
                        bar.child(button("plan-reload", Action::Reload, false))
                    }),
            );
        }
        if plan.revision > 0 {
            panel = panel.child(
                div()
                    .text_xl()
                    .font_semibold()
                    .whitespace_normal()
                    .child(plan.artifact.clone()),
            );
        }
        match &s.page {
            Page::Book(b) => {
                panel = panel.child(hint(l.text("book-help").into()));
                for (planner, role, key) in [
                    (true, b.planner, "book-planner"),
                    (false, b.writer, "book-writer"),
                ] {
                    let mut bar = row()
                        .items_center()
                        .child(div().font_semibold().text_sm().child(l.text(key)));
                    for (r, name) in roles {
                        bar = bar.child(btn(
                            format!("{key}-{name}"),
                            l.text(name).into(),
                            Action::BookRole(planner, r),
                            r == role,
                        ));
                    }
                    panel = panel.child(bar);
                }
                for (i, key) in [
                    "book-audience",
                    "book-goals",
                    "book-prior",
                    "book-notation",
                    "book-style",
                ]
                .into_iter()
                .enumerate()
                {
                    panel = panel.child(field(i, key));
                }
                panel = panel.child(row().child(button("book-save", Action::Save, true)));
            }
            Page::Draft(i, passages) => {
                let step = &plan.steps[*i];
                let unit = step.section.as_ref().unwrap();
                let b = plan.book.as_ref().unwrap();
                panel = panel
                    .child(
                        box_()
                            .bg(accent.opacity(0.045))
                            .child(
                                div()
                                    .font_semibold()
                                    .whitespace_normal()
                                    .child(step.title.clone()),
                            )
                            .child(hint(format!("{} · {}", b.audience, b.goals)))
                            .when_some(
                                match &step.review {
                                    Review::Returned(note) => Some(note),
                                    _ => None,
                                },
                                |panel, note| {
                                    panel.child(
                                        div()
                                            .text_sm()
                                            .text_color(accent)
                                            .whitespace_normal()
                                            .child(format!("{} · {note}", l.text("plan-returned"))),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .whitespace_normal()
                                    .child(step.output.clone()),
                            )
                            .when(!b.prior.is_empty(), |panel| {
                                panel.child(hint(format!("{} · {}", l.text("book-known"), b.prior)))
                            })
                            .when(!b.notation.is_empty(), |panel| {
                                panel.child(hint(b.notation.clone()))
                            })
                            .when(!b.style.is_empty(), |panel| {
                                panel.child(hint(b.style.clone()))
                            }),
                    )
                    .child(field(
                        0,
                        if unit.outline {
                            "book-json"
                        } else {
                            "book-draft"
                        },
                    ))
                    .child(hint(
                        l.text(if unit.outline {
                            "book-import-help"
                        } else {
                            "book-format"
                        })
                        .into(),
                    ))
                    .child(guidance(*i, &s.value(0, cx), passages))
                    .child(row().child(button("book-save-draft", Action::Save, true)))
                    .child(field(1, "book-query"))
                    .child(row().child(button("book-search", Action::Search(None), false)))
                    .child(hint(l.text("book-search-help").into()));
                if let Some(source) = s.pdf_source {
                    let mut pdf = box_();
                    let selected = &plan.materials[source - 1];
                    let file = selected.pdf().unwrap();
                    pdf = pdf.child(
                        btn(
                            "book-pdf-source".into(),
                            format!(
                                "▾  {} #{} · {}",
                                l.text("book-pdf-source"),
                                source,
                                short_source(&selected.resource, l.text("desk-memo"), true)
                            ),
                            Action::PdfList,
                            false,
                        )
                        .w_full()
                        .justify_start()
                        .tooltip(source_label(&selected.resource, l.text("desk-memo"))),
                    );
                    if !s.choosing_pdf {
                        pdf = pdf.child(hint(pdf_name(file)));
                    }
                    if s.choosing_pdf {
                        for (i, m) in plan.materials.iter().enumerate() {
                            if let Some(file) = m.pdf() {
                                pdf = pdf.child(
                                    choice(
                                        format!("book-pdf-source-{i}"),
                                        if narrow {
                                            format!(
                                                "#{} · {} · {}",
                                                i + 1,
                                                pdf_id(file),
                                                short_source(
                                                    &m.resource,
                                                    l.text("desk-memo"),
                                                    true
                                                )
                                            )
                                        } else {
                                            format!("#{} · {}", i + 1, pdf_name(file))
                                        },
                                        source == i + 1,
                                        Action::ChoosePdf(i + 1),
                                    )
                                    .tooltip(source_label(&m.resource, l.text("desk-memo"))),
                                );
                                if narrow {
                                    pdf = pdf.child(hint(short_source(
                                        &m.resource,
                                        l.text("desk-memo"),
                                        false,
                                    )));
                                }
                            }
                        }
                    }
                    pdf = pdf
                        .child(field(2, "book-pdf-page"))
                        .child(
                            row()
                                .child(button("book-pdf-read", Action::ReadPage(false), false))
                                .child(button("book-pdf-add", Action::ReadPage(true), false)),
                        )
                        .child(hint(l.text("book-pdf-help").into()));
                    if s.search.progress.is_some()
                        || s.search.pages > 0
                        || s.search.more()
                        || !s.search.notices.is_empty()
                    {
                        let mut status = v_flex().id("book-pdf-status").gap_2().w_full().min_w_0();
                        if let Some((n, page)) = s.search.progress {
                            let at = if page == 0 {
                                format!("#{n}")
                            } else {
                                format!("#{n} · p. {page}")
                            };
                            status = status.child(row().child(hint(at)).child(button(
                                "book-pdf-cancel",
                                Action::CancelSearch,
                                false,
                            )));
                        } else if s.search.pages > 0 {
                            status = status.child(hint(format!(
                                "{}  {}",
                                l.text("book-pdf-read-count"),
                                s.search.pages
                            )));
                        }
                        if s.search.more() {
                            status = status.child(row().child(button(
                                "book-pdf-more",
                                Action::ContinueSearch,
                                true,
                            )));
                        }
                        for (key, at) in &s.search.notices {
                            status = status.child(hint(format!("{at}  ·  {}", l.text(key))));
                        }
                        if s.search.omitted > 0 {
                            status = status.child(hint(format!("+ {}", s.search.omitted)));
                        }
                        pdf = pdf.child(status);
                    }
                    pdf = pdf.child(button("paper-citations", Action::Supplements, false));
                    if let Some(choices) = &s.supplements {
                        pdf = pdf.child(hint(
                            l.text(if choices.is_empty() {
                                "paper-no-links"
                            } else {
                                "paper-cite-help"
                            })
                            .into(),
                        ));
                        for (i, (loc, name)) in choices.iter().enumerate() {
                            let Some(extra) = &loc.supplement else {
                                continue;
                            };
                            let mut actions = row().child(btn(
                                format!("book-supp-{i}"),
                                l.text("paper-visual").into(),
                                Action::SelectSupplement(i, false),
                                false,
                            ));
                            if extra.is_pdf() {
                                actions = actions.child(btn(
                                    format!("book-supp-text-{i}"),
                                    l.text("book-pdf-read").into(),
                                    Action::SelectSupplement(i, true),
                                    false,
                                ));
                            }
                            pdf = pdf
                                .child(hint(format!("{} · {name}", extra.title(l))))
                                .child(actions);
                        }
                    }
                    panel = panel.child(pdf);
                }
                panel = panel.child(passage_list(passages, true));
            }
            Page::Configure(selection) => {
                let book = selection
                    .steps
                    .first()
                    .copied()
                    .filter(|i| plan.book_role(*i).is_some());
                if let Some(i) = book {
                    panel = panel
                        .child(div().font_semibold().child(plan.steps[i].title.clone()))
                        .child(hint(format!(
                            "{} · {}",
                            l.text("run-role"),
                            role_label(selection.role)
                        )))
                        .child(hint(l.text("book-delegate").into()));
                } else {
                    panel = panel.child(hint(l.text("run-selection").into()));
                    for (i, step) in plan
                        .steps
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| plan.can_send(*i) && plan.book_role(*i).is_none())
                    {
                        panel = panel.child(choice(
                            format!("run-step-{i}"),
                            format!("#{}  {}", i + 1, step.title),
                            selection.steps.contains(&i),
                            Action::PickStep(i),
                        ));
                    }
                }
                panel = panel.child(div().font_semibold().child(l.text("desk-choose")));
                if self.threads.is_empty() && !self.fetching {
                    panel = panel.child(hint(l.text("plan-no-chat").into()));
                }
                for (i, (thread, title)) in self.research_choices().into_iter().enumerate() {
                    panel = panel.child(
                        choice(
                            format!("run-chat-{i}"),
                            title,
                            selection.thread == thread,
                            Action::PickChat(thread.clone()),
                        )
                        .tooltip(thread),
                    );
                }
                if book.is_none() {
                    let mut choices = row();
                    for (role, name) in roles {
                        choices = choices.child(button(
                            name,
                            Action::PickRole(role),
                            role == selection.role,
                        ));
                    }
                    panel = panel
                        .child(div().font_semibold().child(l.text("run-role")))
                        .child(choices);
                    if !plan.materials.is_empty() {
                        panel = panel.child(hint(l.text("run-lines-help").into()));
                        for (i, m) in plan.materials.iter().enumerate() {
                            panel = panel.child(
                                box_()
                                    .child(div().text_sm().whitespace_normal().child(format!(
                                        "#{}  {}",
                                        i + 1,
                                        source_label(&m.resource, l.text("desk-memo"))
                                    )))
                                    .child(field(i, "run-range")),
                            );
                        }
                    }
                }
                panel = panel.child(row().child(
                    button("run-preview", Action::Prepare, true).disabled(
                        s.busy
                            || self.fetching
                            || selection.thread.is_empty()
                            || selection.steps.is_empty(),
                    ),
                ));
            }
            Page::Dispatch(batch) => {
                if let Some((_, a)) = batch.first() {
                    let d = &a.dispatch.destination;
                    let role = match d.role {
                        WorkRole::Light => "run-light",
                        WorkRole::Heavy => "run-heavy",
                        WorkRole::Bulk => "run-bulk",
                    };
                    let model = if d.selection.automatic {
                        l.text("run-auto")
                    } else {
                        &d.selection.model
                    };
                    panel = panel.child(
                        box_()
                            .bg(accent.opacity(0.045))
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(accent)
                                    .child(l.text("run-destination")),
                            )
                            .child(div().text_sm().whitespace_normal().child(format!(
                                "{} · {}",
                                self.research_destination(&a.thread),
                                a.thread
                            )))
                            .child(
                                div()
                                    .text_sm()
                                    .whitespace_normal()
                                    .child(format!("{} · {} / {}", d.host, d.workspace, d.project)),
                            )
                            .child(hint(format!(
                                "{} · {} · {} {} · {} {}",
                                l.text(role),
                                model,
                                l.text("run-chat-mode"),
                                crate::permission_label(&l, d.permission),
                                l.text("run-parallel"),
                                d.limit.min(2)
                            )))
                            .child(hint(l.text("run-scope").into())),
                    );
                    if let Some(unit) = &plan.steps[batch[0].0].section {
                        panel = panel.child(passage_list(&unit.passages, false));
                    }
                    if let Some(brief) = a.brief() {
                        for quote in brief["excerpts"].as_array().into_iter().flatten() {
                            let n = quote["source"].as_u64().unwrap_or_default() as usize;
                            if let Some(m) = n.checked_sub(1).and_then(|i| plan.materials.get(i)) {
                                let name = source_label(&m.resource, l.text("desk-memo"));
                                let range = quote["lines"].as_str().unwrap_or_default();
                                let version = m.version.chars().take(12).collect::<String>();
                                panel = panel.child(
                                    box_()
                                        .child(
                                            div()
                                                .font_semibold()
                                                .text_sm()
                                                .whitespace_normal()
                                                .child(format!(
                                                    "#{n}  {name}  ·  {} {range}  ·  {version}",
                                                    l.text("run-lines")
                                                )),
                                        )
                                        .child(div().whitespace_normal().child(
                                            quote["text"].as_str().unwrap_or_default().to_owned(),
                                        )),
                                );
                            }
                        }
                    }
                    for (i, attempt) in batch {
                        panel = panel.child(
                            box_()
                                .child(div().font_semibold().child(format!(
                                    "#{}  {}",
                                    i + 1,
                                    l.text("run-exact")
                                )))
                                .child(
                                    div()
                                        .text_sm()
                                        .whitespace_normal()
                                        .child(attempt.dispatch.instruction.clone()),
                                ),
                        );
                    }
                    panel = panel.child(row().child(button(
                        "run-dispatch",
                        Action::Check(Check::Dispatch),
                        true,
                    )));
                }
            }
            Page::Artifact(i) => {
                let step = &plan.steps[*i];
                if let Some(a) = &step.attempt {
                    if let Some(output) = &a.artifact {
                        panel = panel.child(box_().child(desc(step, &plan.steps)));
                        let reference = a
                            .brief()
                            .and_then(|b| {
                                if let Some(original) = b["textbook"]["current_draft"].as_str() {
                                    return Some(original.to_owned());
                                }
                                b["excerpts"].as_array().map(|items| {
                                    items
                                        .iter()
                                        .filter_map(|q| q["text"].as_str())
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                })
                            })
                            .unwrap_or_default();
                        let mut changes =
                            box_().child(div().font_semibold().text_color(accent).child(l.text(
                                if step.section.is_some() {
                                    "book-diff"
                                } else if reference.is_empty() {
                                    "run-diff"
                                } else {
                                    "run-compare"
                                },
                            )));
                        let diff = similar::TextDiff::from_lines(&reference, &output.body);
                        for change in diff.iter_all_changes() {
                            let (sign, color) = match change.tag() {
                                similar::ChangeTag::Delete => ("−", cx.theme().danger),
                                similar::ChangeTag::Insert => ("+", accent),
                                similar::ChangeTag::Equal => (" ", muted),
                            };
                            changes =
                                changes.child(div().text_color(color).whitespace_normal().child(
                                    format!("{sign}  {}", change.value().trim_end_matches('\n')),
                                ));
                        }
                        panel = panel.child(changes);
                        if !reference.is_empty() {
                            panel = panel.child(
                                box_()
                                    .bg(accent.opacity(0.045))
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_color(accent)
                                            .child(l.text("run-draft")),
                                    )
                                    .child(div().whitespace_normal().child(output.body.clone())),
                            );
                        }
                        panel = panel.child(hint(l.text("run-proof-help").into()));
                        let mut actions = row();
                        if let Some(section) = &step.section {
                            panel = panel
                                .child(
                                    box_()
                                        .child(div().font_semibold().child(l.text("book-draft")))
                                        .child(
                                            div().whitespace_normal().child(step.text().to_owned()),
                                        ),
                                )
                                .child(guidance(*i, step.text(), &section.passages))
                                .child(passage_list(&section.passages, false));
                            if !plan.pending() && !plan.stale {
                                actions = actions.child(button(
                                    "book-edit",
                                    Action::Show(Page::Draft(*i, section.passages.clone())),
                                    false,
                                ));
                            }
                        }
                        if let Some(id) = &a.memo {
                            actions = actions.child(button(
                                "run-open",
                                Action::Visit(Resource::Memo { id: id.clone() }.into()),
                                true,
                            ));
                        } else if plan.approved && !plan.pending() {
                            actions = if step.accepted() {
                                actions.child(button(
                                    "run-adopt",
                                    Action::Check(Check::Adopt(*i)),
                                    true,
                                ))
                            } else if step.review == Review::Submitted {
                                actions.child(button(
                                    "plan-review",
                                    Action::Show(Page::Review(*i)),
                                    true,
                                ))
                            } else {
                                actions.child(button(
                                    "plan-submit",
                                    Action::Check(Check::Submit(*i)),
                                    true,
                                ))
                            };
                        }
                        panel = panel.child(actions).child(
                            box_()
                                .child(div().font_semibold().text_sm().child(l.text("run-receipt")))
                                .child(hint(self.research_destination(&a.thread)))
                                .child(hint(a.evidence().unwrap_or_default()))
                                .child(hint(format!(
                                    "{}  {}",
                                    l.text("run-remote"),
                                    output.remote
                                ))),
                        );
                    }
                }
            }
            Page::Goal(chosen) => {
                panel = panel
                    .child(field(0, "plan-artifact"))
                    .child(hint(l.text("plan-materials").into()));
                let mut options: Vec<_> = group
                    .into_iter()
                    .flat_map(|g| &g.cards)
                    .filter_map(|c| match c {
                        Card::Resource { resource }
                            if !matches!(resource, Resource::Folder { .. }) =>
                        {
                            Some(resource)
                        }
                        _ => None,
                    })
                    .collect();
                for r in chosen {
                    if !options.contains(&r) {
                        options.push(r);
                    }
                }
                if options.iter().any(|r| matches!(r, Resource::File {file} if matches!(file.media(),crate::document_content::Media::Pdf))) {
                    panel = panel.child(row().child(button("book-pdf-all", Action::AddPdfs, false)));
                }
                for (i, r) in options.into_iter().enumerate() {
                    let mut label = match r {
                        Resource::File { file }
                            if matches!(file.media(), crate::document_content::Media::Pdf) =>
                        {
                            pdf_name(file)
                        }
                        _ => short_source(r, l.text("desk-memo"), false),
                    };
                    if !group.is_some_and(|g| g.cards.contains(&r.clone().into())) {
                        label = format!("{} · {label}", l.text("editor-comment-unavailable"));
                    }
                    panel = panel.child(
                        choice(
                            format!("plan-source-{i}"),
                            overview::compact_label(&label, if narrow { 30 } else { 80 }),
                            chosen.contains(r),
                            Action::Toggle(r.clone()),
                        )
                        .tooltip(source_label(r, l.text("desk-memo"))),
                    );
                }
                panel = panel.child(row().child(button(
                    "plan-save-goal",
                    Action::Check(Check::Goal),
                    true,
                )));
            }
            Page::Step(i, step) => {
                panel = panel
                    .child(field(
                        0,
                        if step.section.is_some() {
                            "book-title"
                        } else {
                            "plan-step"
                        },
                    ))
                    .child(field(
                        1,
                        if step.section.is_some() {
                            "book-goals"
                        } else {
                            "plan-output"
                        },
                    ))
                    .child(field(2, "plan-criteria"));
                if step.section.is_some() {
                    panel = panel
                        .child(field(3, "book-needs"))
                        .child(field(4, "book-teaches"))
                        .child(field(5, "book-cards"))
                        .child(hint(l.text("book-order").into()));
                }
                if *i > 0 {
                    panel = panel.child(hint(l.text("plan-after").into()));
                    for (j, prev) in plan.steps[..*i].iter().enumerate() {
                        panel = panel.child(choice(
                            format!("plan-after-{j}"),
                            format!("{} · {}", j + 1, prev.title),
                            step.after.contains(&prev.id),
                            Action::Dependency(prev.id.clone()),
                        ));
                    }
                }
                let mut links: Vec<_> = group
                    .into_iter()
                    .flat_map(|g| &g.cards)
                    .filter(|c| !matches!(c, Card::Resource { .. }))
                    .collect();
                if let Some(link) = &step.link {
                    if !links.contains(&link) {
                        links.push(link);
                    }
                }
                if !links.is_empty() && step.todo_thread.is_none() {
                    panel = panel.child(hint(l.text("plan-links").into()));
                    for (j, card) in links.into_iter().enumerate() {
                        panel = panel.child(choice(
                            format!("plan-link-{j}"),
                            self.plan_link_label(card),
                            step.link.as_ref() == Some(card),
                            Action::Link(card.clone()),
                        ));
                    }
                }
                for todo in &s.todos {
                    let (id, title) = (todo.id, &todo.title);
                    panel = panel.child(choice(
                        format!("plan-todo-{id}"),
                        format!("TODO #{id} · {title}"),
                        step.todo == Some(id),
                        Action::Todo(id),
                    ));
                }
                if let Some(id) = step.todo.filter(|id| !s.todos.iter().any(|t| t.id == *id)) {
                    panel = panel.child(choice(
                        "plan-todo-saved".into(),
                        format!(
                            "TODO #{id} · {}",
                            self.research_destination(step.thread().unwrap_or_default())
                        ),
                        true,
                        Action::Todo(id),
                    ));
                }
                let mut bar = row().child(button("plan-save-step", Action::Save, true));
                if *i < plan.steps.len() {
                    bar = bar.child(button("plan-remove", Action::Show(Page::Delete(*i)), false));
                }
                panel = panel.child(bar);
            }
            Page::Delete(i) => {
                panel = panel
                    .child(desc(&plan.steps[*i], &plan.steps))
                    .child(hint(l.text("plan-remove-help").into()))
                    .child(row().child(button("plan-remove", Action::Save, true)));
            }
            Page::Submit(i) | Page::Review(i) => {
                panel = panel.child(box_().child(desc(&plan.steps[*i], &plan.steps)));
                let step = &plan.steps[*i];
                if let Some(unit) = &step.section {
                    panel = panel
                        .child(
                            box_()
                                .child(div().font_semibold().child(l.text("book-draft")))
                                .child(div().whitespace_normal().child(step.text().to_owned())),
                        )
                        .child(guidance(*i, step.text(), &unit.passages))
                        .child(hint(l.text("book-check").into()))
                        .child(passage_list(&unit.passages, false));
                } else if let Some(a) = &plan.steps[*i].attempt {
                    if let Some(artifact) = &a.artifact {
                        panel = panel.child(
                            box_()
                                .child(div().font_semibold().child(l.text("run-draft")))
                                .child(div().whitespace_normal().child(artifact.body.clone())),
                        );
                    }
                }
                if matches!(s.page, Page::Review(_)) {
                    panel = panel.child(field(0, "plan-verdict")).child(
                        row()
                            .child(button(
                                "plan-accept",
                                Action::Check(Check::Review(*i, true)),
                                true,
                            ))
                            .child(button(
                                "plan-return",
                                Action::Check(Check::Review(*i, false)),
                                false,
                            )),
                    );
                } else {
                    panel = panel
                        .child(field(0, "plan-evidence"))
                        .child(row().child(button(
                            "plan-submit",
                            Action::Check(Check::Submit(*i)),
                            true,
                        )));
                }
            }
            Page::Todos(thread) => {
                panel = panel
                    .child(
                        div()
                            .font_semibold()
                            .child(self.research_destination(thread)),
                    )
                    .child(hint(l.text("plan-todo-help").into()));
                if !s.busy && s.error.is_none() && s.todos.is_empty() {
                    panel = panel.child(hint(l.text("plan-todo-empty").into()));
                }
                for todo in &s.todos {
                    let mut item = box_().child(
                        btn(
                            format!("plan-pick-{}", todo.id),
                            format!("TODO #{} · {}", todo.id, todo.title),
                            Action::Show(Page::Step(plan.steps.len(), todo.step(thread))),
                            false,
                        )
                        .justify_start()
                        .w_full(),
                    );
                    if !todo.spec.is_empty() {
                        item = item.child(hint(todo.spec.clone()));
                    }
                    panel = panel.child(item);
                }
            }
            Page::Ask | Page::Chats => {
                let ask = matches!(s.page, Page::Ask);
                if ask {
                    panel = panel.child(hint(l.text("plan-ask-help").into())).child(
                        box_()
                            .text_sm()
                            .whitespace_normal()
                            .child(s.prompt(l.text("plan-prompt"))),
                    );
                } else {
                    panel = panel.child(hint(l.text("plan-todo-help").into()));
                }
                panel = panel.child(div().font_semibold().child(l.text("desk-choose")));
                let unsupported = ask && self.research.supported == Some(false);
                if unsupported {
                    panel = panel.child(hint(l.text("research-unsupported").into()));
                } else if self.threads.is_empty() && !self.fetching {
                    panel = panel.child(hint(l.text("plan-no-chat").into()));
                }
                for (i, (thread, title)) in self.research_choices().into_iter().enumerate() {
                    let action = if ask {
                        Action::Request(thread.clone())
                    } else {
                        Action::Show(Page::Todos(thread.clone()))
                    };
                    panel = panel.child(
                        btn(format!("plan-chat-{i}"), title, action, false)
                            .justify_start()
                            .w_full()
                            .disabled(s.busy || unsupported || self.fetching)
                            .tooltip(thread),
                    );
                }
            }
            Page::Import(_) => {
                panel = panel
                    .child(hint(
                        l.text(if plan.book.is_some() {
                            "book-import-help"
                        } else {
                            "plan-import-help"
                        })
                        .into(),
                    ))
                    .child(field(
                        0,
                        if plan.book.is_some() {
                            "book-json"
                        } else {
                            "plan-import-text"
                        },
                    ))
                    .child(row().child(button("plan-preview", Action::Parse, true)));
            }
            Page::Preview(items, _) => {
                panel = panel.child(hint(
                    l.text(if plan.book.is_some() {
                        "book-import-help"
                    } else {
                        "plan-import-help"
                    })
                    .into(),
                ));
                let all: Vec<_> = plan.steps.iter().chain(items).cloned().collect();
                for (i, step) in items.iter().enumerate() {
                    panel = panel.child(
                        box_()
                            .child(hint(format!("#{}", plan.steps.len() + i + 1)))
                            .child(desc(step, &all)),
                    );
                }
                panel = panel.child(row().child(button("plan-append", Action::Save, true)));
            }
            Page::Summary => {
                let next = plan.next();
                let done = plan.steps.iter().filter(|p| p.accepted()).count();
                let status = if plan.stale {
                    "plan-changed"
                } else if !plan.approved {
                    "plan-draft"
                } else if next.is_none() {
                    "plan-finished"
                } else {
                    "plan-approved"
                };
                let mut banner = box_().bg(accent.opacity(0.045)).child(
                    div().font_semibold().text_color(accent).child(format!(
                        "{}   ·   {done}/{}   ·   v{}",
                        l.text(status),
                        plan.steps.len(),
                        plan.revision
                    )),
                );
                if plan.stale {
                    banner = banner.child(hint(l.text("plan-changed-help").into()));
                }
                let mut bar = row();
                if let Some(i) = next.filter(|_| plan.approved && !plan.pending()) {
                    banner = banner.child(div().whitespace_normal().child(format!(
                        "{}  #{}   {}",
                        l.text("plan-next"),
                        i + 1,
                        plan.steps[i].title
                    )));
                    let page = if plan.steps[i].review == Review::Submitted {
                        Page::Review(i)
                    } else if let Some(unit) = &plan.steps[i].section {
                        Page::Draft(i, unit.passages.clone())
                    } else if plan.steps[i]
                        .attempt
                        .as_ref()
                        .is_some_and(|a| a.phase == Phase::Complete)
                    {
                        Page::Artifact(i)
                    } else if plan.steps[i].attempt.is_some() {
                        Page::Configure(Selection {
                            steps: vec![i],
                            ..Default::default()
                        })
                    } else {
                        Page::Submit(i)
                    };
                    let label = match &page {
                        Page::Review(_) => "plan-review",
                        Page::Draft(..) if matches!(plan.steps[i].review, Review::Returned(_)) => {
                            "book-revise"
                        }
                        Page::Draft(..) => "book-edit",
                        Page::Artifact(_) => "run-result",
                        _ => "plan-resume",
                    };
                    bar = bar.child(btn(
                        "plan-resume".into(),
                        l.text(label).into(),
                        Action::Show(page),
                        true,
                    ));
                }
                if !plan.pending()
                    && (0..plan.steps.len())
                        .any(|i| plan.can_send(i) && plan.book_role(i).is_none())
                {
                    bar = bar.child(button(
                        "run-configure",
                        Action::Show(Page::Configure(Selection::default())),
                        true,
                    ));
                }
                if !plan.pending() && !plan.approved && !plan.stale && !plan.steps.is_empty() {
                    bar = bar.child(button("plan-approve", Action::Check(Check::Approve), true));
                }
                bar = bar
                    .child(button("plan-edit-goal", Action::Show(s.goal()), plan.stale))
                    .child(button("plan-refresh", Action::Reload, false));
                banner = banner.child(bar);
                if plan.pending() {
                    banner = banner.child(hint(l.text("run-in-flight").into()));
                    if plan.approved && plan.queued() {
                        banner = banner.child(row().child(if s.running {
                            button("run-pause", Action::Pause, false)
                        } else {
                            button("run-continue", Action::Check(Check::Continue), true)
                        }));
                    }
                }
                for (i, step) in plan.steps.iter().enumerate() {
                    let Some(a) = &step.attempt else { continue };
                    let mut status =
                        box_().child(div().font_semibold().text_sm().whitespace_normal().child(
                            format!("#{}  {}  ·  {}", i + 1, step.title, l.text(a.phase.label())),
                        ));
                    if !a.progress.is_empty() {
                        status = status.child(hint(a.progress.clone()));
                    }
                    let mut actions = row();
                    let ctl = |key: &'static str, action, primary| {
                        btn(format!("{key}-{i}"), l.text(key).into(), action, primary)
                    };
                    if a.phase == Phase::Complete {
                        actions =
                            actions.child(ctl("run-result", Action::Show(Page::Artifact(i)), true));
                    }
                    if a.phase == Phase::Sending && plan.approved {
                        actions =
                            actions.child(ctl("run-retry", Action::Check(Check::Retry(i)), true));
                    }
                    if a.phase.active() || a.phase == Phase::Queued {
                        actions = actions.child(ctl("run-stop", Action::Stop(i), false));
                    }
                    if a.cursor.is_some() {
                        actions = actions.child(ctl(
                            "run-activity",
                            Action::Visit(Card::Question {
                                thread: a.thread.clone(),
                                id: a.dispatch.request_id.clone(),
                            }),
                            false,
                        ));
                    }
                    banner = banner.child(status.child(actions));
                }
                for (i, m) in plan.materials.iter().enumerate() {
                    let name = source_label(&m.resource, l.text("desk-memo"));
                    let key = s.key.clone();
                    let card = Card::from(m.resource.clone());
                    let changed = s
                        .observed
                        .iter()
                        .find(|now| now.resource == m.resource && now.version != m.version);
                    let mut full = format!("{name} · {}", m.version);
                    let mut version = m.version.chars().take(10).collect::<String>();
                    if let Some(now) = changed {
                        full.push_str(&format!(" → {}", now.version));
                        version.push_str(&format!(
                            " → {}",
                            now.version.chars().take(10).collect::<String>()
                        ));
                    }
                    banner = banner.child(
                        touch_button(format!("plan-open-{i}"))
                            .ghost()
                            .w_full()
                            .min_w_0()
                            .disabled(s.busy || !group.is_some_and(|g| g.cards.contains(&card)))
                            .accessibility_label(full.clone())
                            .tooltip(full)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .w_full()
                                    .min_w_0()
                                    .child(
                                        div().min_w_0().flex_1().text_left().truncate().child(
                                            m.pdf()
                                                .map(|f| format!("#{} · {}", i + 1, pdf_name(f)))
                                                .unwrap_or_else(|| {
                                                    short_source(
                                                        &m.resource,
                                                        l.text("desk-memo"),
                                                        narrow,
                                                    )
                                                }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(if changed.is_some() {
                                                cx.theme().danger
                                            } else {
                                                muted
                                            })
                                            .child(version),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.plan_action(&key, Action::Visit(card.clone()), w, cx)
                            })),
                    );
                }
                panel = panel.child(banner);
                let mut author = row().child(button(
                    "book-settings",
                    Action::Show(Page::Book(plan.book.clone().unwrap_or_default())),
                    false,
                ));
                if let Some(b) = &plan.book {
                    for (outline, key) in [(true, "book-outline"), (false, "book-section")] {
                        let mut step = Step::book_step(outline, plan.book_after());
                        if outline {
                            step.title = l.text("book-outline").into();
                            step.output = b.goals.clone();
                            step.criteria = l.text("book-order").into();
                        }
                        author = author.child(button(
                            key,
                            Action::Show(Page::Step(plan.steps.len(), step)),
                            !outline,
                        ));
                    }
                    for (i, m) in plan.materials.iter().enumerate() {
                        if matches!(&m.resource,Resource::File{file} if file.locator.relative_path.rsplit(['/', '\\']).next()==Some("structure.yaml"))
                        {
                            author = author.child(btn(
                                format!("book-structure-{i}"),
                                format!("{} #{}", l.text("book-structure"), i + 1),
                                Action::Search(Some(i)),
                                false,
                            ));
                        }
                    }
                }
                panel = panel.child(author);
                let add = Page::Step(
                    plan.steps.len(),
                    Step::new(String::new(), String::new(), String::new(), vec![]),
                );
                panel = panel.child(
                    row()
                        .child(button("plan-add", Action::Show(add), plan.steps.is_empty()))
                        .child(button("plan-from-todo", Action::Show(Page::Chats), false))
                        .when(plan.book.is_none(), |bar| {
                            bar.child(
                                button("plan-ask", Action::Show(Page::Ask), false)
                                    .disabled(s.busy || plan.stale),
                            )
                        })
                        .child(button(
                            "plan-import",
                            Action::Show(Page::Import(String::new())),
                            false,
                        )),
                );
                if let Some(q) = &plan.request {
                    let mut request = row().child(button(
                        "plan-request",
                        Action::Visit(Card::Question {
                            thread: q.thread.clone(),
                            id: q.id.clone(),
                        }),
                        false,
                    ));
                    if let Some(reply) = self.plan_reply(q).filter(|_| !plan.stale) {
                        request = request.child(button(
                            "plan-use-reply",
                            Action::Show(Page::Import(reply.into())),
                            true,
                        ));
                    }
                    panel = panel.child(request);
                }
                for (i, step) in plan.steps.iter().enumerate() {
                    let ready = plan.ready(step);
                    let state = match &step.review {
                        Review::Accepted(_) => "plan-accepted",
                        Review::Submitted => "plan-submitted",
                        Review::Returned(_) => "plan-returned",
                        Review::Outdated => "plan-outdated",
                        Review::Open if !ready => "plan-blocked",
                        Review::Open => "plan-open",
                    };
                    let mut card = box_()
                        .when(plan.approved && Some(i) == next, |b| b.border_color(accent))
                        .child(
                            div()
                                .text_sm()
                                .text_color(accent)
                                .font_semibold()
                                .child(format!("#{}   {}", i + 1, l.text(state))),
                        )
                        .child(desc(step, &plan.steps));
                    if let Some(link) = &step.link {
                        let mut label = self.plan_link_label(link);
                        if let Some(id) = step.todo {
                            label = format!("TODO #{id} · {label}");
                        }
                        card = card.child(
                            btn(
                                format!("plan-visit-{i}"),
                                label,
                                Action::Visit(link.clone()),
                                false,
                            )
                            .w_full()
                            .justify_start(),
                        );
                    } else if let (Some(thread), Some(id)) = (&step.todo_thread, step.todo) {
                        card = card.child(
                            btn(
                                format!("plan-visit-{i}"),
                                format!("TODO #{id} · {}", self.research_destination(thread)),
                                Action::VisitChat(thread.clone()),
                                false,
                            )
                            .w_full()
                            .justify_start()
                            .tooltip(thread.clone()),
                        );
                    }
                    let topic = take_break::Topic::Step(s.store.group.clone(), step.id.clone());
                    let chat = step
                        .attempt
                        .as_ref()
                        .map(|a| a.thread.clone())
                        .or_else(|| step.thread().map(str::to_owned));
                    let mut controls = row().child(
                        touch_button(format!("plan-break-{i}"))
                            .ghost()
                            .label(l.text("break-title"))
                            .disabled(s.busy)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.open_break(chat.clone(), Some(topic.clone()), w, cx)
                            })),
                    );
                    let item = |key: &'static str, action, primary| {
                        btn(format!("{key}-{i}"), l.text(key).into(), action, primary)
                    };
                    if let Some(unit) = &step.section {
                        let role = plan.book_role(i).unwrap();
                        card = card
                            .child(hint(format!(
                                "{} · {} · {} {}",
                                l.text(if unit.outline {
                                    "book-planner"
                                } else {
                                    "book-writer"
                                }),
                                role_label(role),
                                unit.passages.len(),
                                l.text("book-passages")
                            )))
                            .child(guidance(i, step.text(), &unit.passages));
                        if !plan.pending() && !plan.stale {
                            controls = controls.child(item(
                                "book-edit",
                                Action::Show(Page::Draft(i, unit.passages.clone())),
                                !step.accepted(),
                            ));
                            if plan.can_send(i) {
                                controls = controls.child(item(
                                    "book-run",
                                    Action::Show(Page::Configure(Selection {
                                        steps: vec![i],
                                        role,
                                        ..Default::default()
                                    })),
                                    false,
                                ));
                            }
                            if unit.outline && step.accepted() {
                                controls = controls.child(item(
                                    "book-use",
                                    Action::Show(Page::Import(step.text().into())),
                                    false,
                                ));
                            }
                        }
                    }
                    if plan.approved
                        && !plan.pending()
                        && ready
                        && !step.accepted()
                        && (step.attempt.is_none() || step.review == Review::Submitted)
                        && (step.section.is_none() || step.proof().is_some())
                    {
                        controls = controls.child(if step.review == Review::Submitted {
                            item("plan-review", Action::Show(Page::Review(i)), true)
                        } else if step.section.is_some() {
                            item("plan-submit", Action::Check(Check::Submit(i)), true)
                        } else {
                            item("plan-record", Action::Show(Page::Submit(i)), true)
                        });
                    }
                    if step.accepted() || step.review == Review::Submitted {
                        controls = controls.child(item("plan-reopen", Action::Reopen(i), false));
                    }
                    controls = controls.child(item(
                        "research-edit",
                        Action::Show(Page::Step(i, step.clone())),
                        false,
                    ));
                    for (j, key, arrow) in [
                        (i.saturating_sub(1), "desk-up", "↑"),
                        (i + 1, "desk-down", "↓"),
                    ] {
                        if plan.can_swap(i, j) {
                            controls = controls.child(
                                btn(
                                    format!("{key}-{i}"),
                                    arrow.into(),
                                    Action::Move(i, j),
                                    false,
                                )
                                .accessibility_label(l.text(key))
                                .tooltip(l.text(key)),
                            );
                        }
                    }
                    panel = panel.child(card.child(controls));
                }
            }
        }
        let scroll = s.scroll.clone();
        v_flex()
            .size_full()
            .min_h_0()
            .id("desk-plan")
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .vertical_scrollbar(&scroll)
            .child(panel)
            .into_any_element()
    }
}
