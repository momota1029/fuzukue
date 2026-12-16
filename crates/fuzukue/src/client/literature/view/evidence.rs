use super::super::evidence::{candidate, Link, Links, Node};
use super::*;
use fuzukue_server_protocol::{LiteratureReviewTodo, ThreadSummary, MAX_LITERATURE_REVIEW_TODOS};
use gpui_kit::base::Disableable as _;
use std::collections::BTreeMap;

const ROWS: usize = 12;

#[derive(Default)]
pub(super) struct EvidenceView {
    pub(super) visible: bool,
    selected: Option<usize>,
    links: Option<Load<Links>>,
    task: Option<Task<()>>,
    page: usize,
    link_page: usize,
    scroll: ScrollHandle,
    checked: BTreeMap<String, LiteratureReviewTodo>,
    threads: Option<Load<Vec<ThreadSummary>>>,
    thread_task: Option<Task<()>>,
    thread_page: usize,
    target: Option<ThreadSummary>,
    busy: bool,
    notice: Option<String>,
    epoch: u64,
}

impl EvidenceView {
    pub(super) fn reset(&mut self) {
        let epoch = self.epoch.wrapping_add(1);
        *self = Self {
            epoch,
            ..Self::default()
        };
    }

    pub(super) fn query_changed(&mut self) {
        self.page = 0;
    }
}

impl Literature {
    pub(super) fn evidence_toggle(&self, cx: &Context<Self>) -> Button {
        self.button("literature-evidence", "literature-evidence-title")
            .selected(self.evidence.visible)
            .on_click(cx.listener(|this, _, _, cx| {
                this.evidence.visible = !this.evidence.visible;
                this.reference_task = None;
                this.reference_failed = false;
                cx.notify();
            }))
    }

    pub(super) fn trace(&mut self, ordinal: usize, cx: &mut Context<Self>) {
        let Load::Ready((location, index)) = &self.manifest else {
            return;
        };
        let Some(node) = index.evidence.get(ordinal) else {
            return;
        };
        let generation = index.generation.clone();
        let locator = location.evidence(&generation, ordinal);
        let id = node.id.clone();
        let address = self.address;
        self.evidence.visible = true;
        self.reference_task = None;
        self.reference_failed = false;
        self.evidence.selected = Some(ordinal);
        self.evidence.link_page = 0;
        self.evidence.scroll = ScrollHandle::new();
        self.evidence.links = Some(Load::Loading);
        self.evidence.task = Some(cx.spawn(async move |view, cx| {
            let loaded = timely(super::super::navigation::load(
                address,
                locator,
                &id,
                &generation,
            ))
            .await;
            let _ = view.update(cx, |this, cx| {
                this.evidence.links = Some(match loaded {
                    Ok(links) => Load::Ready(links),
                    Err(_) => Load::Unavailable,
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn choose_review_thread(&mut self, cx: &mut Context<Self>) {
        if self.evidence.busy {
            return;
        }
        self.evidence.threads = Some(Load::Loading);
        self.evidence.thread_page = 0;
        let address = self.address;
        self.evidence.thread_task = Some(cx.spawn(async move |view, cx| {
            let result = timely(super::super::super::wire::command(
                address,
                &Request::ListThreads,
            ))
            .await;
            let _ = view.update(cx, |this, cx| {
                this.evidence.threads = Some(match result {
                    Ok(Response::Threads { threads }) => Load::Ready(threads),
                    _ => Load::Unavailable,
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn confirm_reviews(&mut self, cx: &mut Context<Self>) {
        let Load::Ready((_, index)) = &self.manifest else {
            return;
        };
        let Some(target) = &self.evidence.target else {
            return;
        };
        if self.evidence.checked.is_empty() || self.evidence.busy || !self.is_active(cx) {
            return;
        }
        let generation = index.generation.clone();
        let thread = target.id.clone();
        let items: Vec<_> = self.evidence.checked.values().cloned().collect();
        let count = items.len();
        let epoch = self.evidence.epoch;
        let address = self.address;
        let file = self.file.clone();
        self.evidence.busy = true;
        self.evidence.notice = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = timely(async {
                let (_, current) = manifest(address, &file).await?;
                if current.generation != generation {
                    return Ok(None);
                }
                let active = view.update(cx, |this, cx| {
                    this.evidence.epoch == epoch
                        && this.evidence.visible
                        && this.is_active(cx)
                        && this
                            .evidence
                            .target
                            .as_ref()
                            .is_some_and(|target| target.id == thread)
                })?;
                ensure!(active, "Literature confirmation changed");
                let reply = super::super::super::wire::command(
                    address,
                    &Request::AddLiteratureReviewTodos {
                        thread_id: thread.clone(),
                        items,
                    },
                )
                .await?;
                match reply {
                    Response::LiteratureReviewTodosAdded { thread_id, created }
                        if thread_id == thread && created <= count =>
                    {
                        Ok(Some(created))
                    }
                    _ => anyhow::bail!("Review TODOs unavailable"),
                }
            })
            .await;
            let _ = view.update(cx, |this, cx| {
                if this.evidence.epoch != epoch {
                    return;
                }
                this.evidence.busy = false;
                this.evidence.notice = Some(match result {
                    Ok(Some(created)) => {
                        this.evidence.checked.clear();
                        let mut args = FluentArgs::new();
                        args.set("count", created.to_string());
                        this.locale.format("literature-evidence-created", &args)
                    }
                    Ok(None) => this.locale.text("literature-evidence-stale").into(),
                    Err(_) => this.locale.text("literature-evidence-write-failed").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn evidence_row(&self, ordinal: usize, node: &Node, cx: &Context<Self>) -> Button {
        self.button(format!("evidence-node-{}", node.id), node.kind.key())
            .label(format!(
                "{} · {} · {}",
                self.locale.text(node.kind.key()),
                node.title(),
                node.id
            ))
            .selected(self.evidence.selected == Some(ordinal))
            .on_click(cx.listener(move |this, _, _, cx| this.trace(ordinal, cx)))
    }

    fn evidence_link(
        &self,
        index: &Manifest,
        link: &Link,
        row: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = format!("{} · {}", link.id, self.locale.text(link.status.key()));
        match index
            .evidence
            .binary_search_by(|node| node.id.as_str().cmp(link.id.as_str()))
        {
            Ok(ordinal) => self
                .button(format!("evidence-link-{row}"), link.status.key())
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.trace(ordinal, cx)))
                .into_any_element(),
            Err(_) => div().child(label).into_any_element(),
        }
    }

    fn review_candidate(
        &self,
        node: &Node,
        reason: &str,
        reason_key: &'static str,
        cx: &Context<Self>,
    ) -> Button {
        let text = format!(
            "{} · {} · {}",
            self.locale.text(reason_key),
            node.title(),
            node.id
        );
        let item = candidate(&self.file, node, reason, text.clone());
        self.button(format!("evidence-review-{reason}"), reason_key)
            .label(text)
            .selected(self.evidence.checked.contains_key(&item.key))
            .disabled(
                self.evidence.busy
                    || (self.evidence.checked.len() >= MAX_LITERATURE_REVIEW_TODOS
                        && !self.evidence.checked.contains_key(&item.key)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.evidence.busy
                    && this.evidence.checked.remove(&item.key).is_none()
                    && this.evidence.checked.len() < MAX_LITERATURE_REVIEW_TODOS
                {
                    this.evidence.checked.insert(item.key.clone(), item.clone());
                }
                cx.notify();
            }))
    }

    fn evidence_target(&self, cx: &Context<Self>) -> AnyElement {
        let mut box_ = v_flex().gap_2();
        if let Some(notice) = &self.evidence.notice {
            box_ = box_.child(div().id("evidence-notice").child(notice.clone()));
        }
        if self.evidence.checked.is_empty() {
            return box_.into_any_element();
        }
        for item in self.evidence.checked.values() {
            let key = item.key.clone();
            box_ = box_.child(
                h_flex()
                    .gap_2()
                    .child(div().child(item.text.clone()))
                    .child(
                        self.button(
                            format!("evidence-remove-{key}"),
                            "literature-evidence-remove",
                        )
                        .disabled(self.evidence.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.evidence.busy {
                                this.evidence.checked.remove(&key);
                            }
                            cx.notify();
                        })),
                    ),
            );
        }
        if let Some(target) = &self.evidence.target {
            box_ = box_
                .child(self.field(
                    "literature-evidence-target",
                    &format!("{} · {}", target.title, target.id),
                    cx,
                ))
                .child(
                    self.button("evidence-confirm", "literature-evidence-confirm")
                        .disabled(self.evidence.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.confirm_reviews(cx))),
                );
        }
        box_ = box_.child(
            self.button("evidence-choose-target", "literature-evidence-choose")
                .disabled(self.evidence.busy)
                .on_click(cx.listener(|this, _, _, cx| this.choose_review_thread(cx))),
        );
        match &self.evidence.threads {
            Some(Load::Ready(threads)) if !threads.is_empty() => {
                let start = self.evidence.thread_page * ROWS;
                for (ordinal, thread) in threads.iter().enumerate().skip(start).take(ROWS) {
                    let thread = thread.clone();
                    box_ = box_.child(
                        self.button(
                            format!("evidence-thread-{ordinal}"),
                            "literature-evidence-target",
                        )
                        .label(format!("{} · {}", thread.title, thread.id))
                        .disabled(self.evidence.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.evidence.busy {
                                this.evidence.target = Some(thread.clone());
                                this.evidence.threads = None;
                                cx.notify();
                            }
                        })),
                    );
                }
                box_ = box_.child(self.evidence_pages(
                    "review-threads",
                    self.evidence.thread_page,
                    threads.len(),
                    |view| &mut view.thread_page,
                    cx,
                ));
            }
            Some(Load::Loading) => box_ = box_.child(self.locale.text("literature-loading")),
            Some(_) => box_ = box_.child(self.locale.text("literature-evidence-no-threads")),
            None => {}
        }
        box_.into_any_element()
    }

    fn evidence_pages(
        &self,
        id: &'static str,
        page: usize,
        len: usize,
        select: fn(&mut EvidenceView) -> &mut usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        h_flex()
            .gap_2()
            .children((page > 0).then(|| {
                self.button((id, 0usize), "literature-prev")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        *select(&mut this.evidence) = page.saturating_sub(1);
                        cx.notify();
                    }))
            }))
            .children(((page + 1) * ROWS < len).then(|| {
                self.button((id, 1usize), "literature-next")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        *select(&mut this.evidence) = page + 1;
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    pub(super) fn evidence_panel(
        &self,
        location: &Location,
        index: &Manifest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut panel = v_flex()
            .id("literature-evidence-panel")
            .track_scroll(&self.evidence.scroll)
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_2();
        if let Some(node) = self.evidence.selected.and_then(|i| index.evidence.get(i)) {
            panel = panel
                .child(div().text_xl().child(node.title().to_owned()))
                .child(div().child(node.id.clone()));
            if let Some(route) = &node.route {
                panel = panel.child(self.field("literature-evidence-section", route, cx));
                if let Some(ordinal) = index
                    .routes
                    .iter()
                    .position(|descriptor| descriptor.id == *route)
                {
                    panel = panel.child(
                        self.button("evidence-route", "literature-evidence-open-route")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.evidence.visible = false;
                                this.navigate(true, ordinal, cx);
                            })),
                    );
                }
            }
            if let Some(path) = node.path.as_deref() {
                if let Some(locator) = location.imported(path, node.kind) {
                    panel = panel.child(
                        self.button("evidence-card", "literature-open-claim")
                            .label(path.to_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open(locator.clone(), window, cx)
                            })),
                    );
                }
            }
            if let Some(entry) = node.entry {
                panel = panel.child(
                    self.button("evidence-entry", "literature-evidence-open-entry")
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.select(entry, window, cx)),
                        ),
                );
            }
            if self.reference_failed {
                panel = panel.child(self.locale.text("literature-reference-unavailable"));
            }
            if let Some((reason, label)) = node.review.and_then(|reason| reason.candidate()) {
                panel = panel.child(self.review_candidate(node, reason, label, cx));
            }
            if node.impacted {
                panel = panel.child(self.review_candidate(
                    node,
                    "impact",
                    "literature-evidence-impact",
                    cx,
                ));
            }
            match &self.evidence.links {
                Some(Load::Ready(links)) => {
                    let total = links.links.len() + links.incoming.len();
                    let start = self.evidence.link_page * ROWS;
                    let iter = links
                        .links
                        .iter()
                        .map(|link| ("literature-evidence-outgoing", link))
                        .chain(
                            links
                                .incoming
                                .iter()
                                .map(|link| ("literature-evidence-incoming", link)),
                        );
                    let mut heading = "";
                    for (row, (key, link)) in iter.enumerate().skip(start).take(ROWS) {
                        if heading != key {
                            heading = key;
                            panel = panel.child(div().font_semibold().child(self.locale.text(key)));
                        }
                        panel = panel.child(self.evidence_link(index, link, row, cx));
                    }
                    if total == 0 {
                        panel = panel.child(self.locale.text("literature-evidence-no-links"));
                    }
                    panel = panel.child(self.evidence_pages(
                        "evidence-links",
                        self.evidence.link_page,
                        total,
                        |view| &mut view.link_page,
                        cx,
                    ));
                }
                Some(Load::Unavailable) => {
                    panel = panel.child(self.locale.text("literature-unavailable"))
                }
                _ => panel = panel.child(self.locale.text("literature-loading")),
            }
        }
        panel = panel.child(self.evidence_target(cx)).child(
            div()
                .font_semibold()
                .child(self.locale.text("literature-evidence-find")),
        );
        let matches = index.evidence.iter().enumerate().filter(|(_, node)| {
            matches_query(
                &normalize(&format!("{} {}", node.id, node.title())),
                &self.query,
            )
        });
        let len = matches.clone().count();
        for (ordinal, node) in matches.skip(self.evidence.page * ROWS).take(ROWS) {
            panel = panel.child(self.evidence_row(ordinal, node, cx));
        }
        if len == 0 {
            panel = panel.child(self.locale.text("literature-evidence-no-matches"));
        }
        panel
            .child(self.evidence_pages(
                "evidence-results",
                self.evidence.page,
                len,
                |view| &mut view.page,
                cx,
            ))
            .into_any_element()
    }
}
