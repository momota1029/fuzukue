mod navigation;
mod evidence;
mod workflow;
mod recipes;

use super::passage::{selected_text, Passage, Purpose, Selection};

use fuzukue_i18n::{FluentArgs, Locale};
use gpui_kit::{
    base::{Selectable as _, StyledExt as _},
    canvas,
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        v_flex, ActiveTheme as _,
    },
    div,
    prelude::*,
    px, relative, AnyElement, Context, Entity, FocusHandle, Focusable, Pixels, ScrollHandle, Task,
    WeakEntity, Window,
};

use super::*;
use crate::{sizes::touch_button, Client};

const PAGE: usize = 24;
const EVIDENCE_PAGE: usize = 10;

#[derive(Default)]
enum Load<T> {
    #[default]
    Loading,
    Ready(T),
    Unavailable,
}

pub(crate) struct Literature {
    client: WeakEntity<Client>,
    address: SocketAddr,
    file: DocumentFile,
    locale: Locale,
    input: Entity<InputState>,
    width: Pixels,
    manifest: Load<(Location, Manifest)>,
    manifest_task: Option<Task<()>>,
    browse: Browse,
    class: Option<Class>,
    review: Option<Option<Review>>,
    query: String,
    search_text: Vec<String>,
    rows: Vec<usize>,
    page: usize,
    selected: Option<usize>,
    detail: Load<Detail>,
    detail_task: Option<Task<()>>,
    body: Option<Entity<EditorState>>,
    scroll: ScrollHandle,
    evidence_pages: [usize; 4],
    reference_task: Option<Task<()>>,
    reference_failed: bool,
    workflow: workflow::Workflow,
    recipes: recipes::Recipes,
    navigation: navigation::Navigation,
    evidence: evidence::EvidenceView,
}

impl Literature {
    pub(crate) fn new(
        client: WeakEntity<Client>,
        address: SocketAddr,
        file: DocumentFile,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("literature-search")));
        cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = normalize(&input.read(cx).value());
                this.evidence.query_changed();
                this.filter();
                cx.notify();
            }
        })
        .detach();
        let mut view = Self {
            client,
            address,
            file,
            locale,
            input,
            width: px(0.),
            manifest: Load::Loading,
            manifest_task: None,
            browse: Browse::Claims,
            class: None,
            review: None,
            query: String::new(),
            search_text: Vec::new(),
            rows: Vec::new(),
            page: 0,
            selected: None,
            detail: Load::Loading,
            detail_task: None,
            body: None,
            scroll: ScrollHandle::new(),
            evidence_pages: [0; 4],
            reference_task: None,
            reference_failed: false,
            workflow: workflow::Workflow::default(),
            recipes: recipes::Recipes::new(locale, window, cx),
            navigation: navigation::Navigation::default(),
            evidence: evidence::EvidenceView::default(),
        };
        view.reload(cx);
        view
    }

    pub(crate) fn focus(&self, cx: &gpui_kit::App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }

    pub(crate) fn title(&self) -> Option<&str> {
        match &self.manifest {
            Load::Ready((_, manifest)) => Some(&manifest.title),
            _ => None,
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.recipes.busy() {
            return;
        }
        self.recipes.reset();
        self.workflow.clear_selection();
        self.navigation = navigation::Navigation::default();
        self.evidence.reset();
        self.manifest = Load::Loading;
        self.selected = None;
        self.detail = Load::Loading;
        self.body = None;
        self.detail_task = None;
        self.reference_task = None;
        self.reference_failed = false;
        let (address, file) = (self.address, self.file.clone());
        self.manifest_task = Some(cx.spawn(async move |view, cx| {
            let result = timely(manifest(address, &file)).await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok((location, manifest)) => {
                        this.search_text = manifest
                            .entries
                            .iter()
                            .map(|entry| {
                                normalize(&format!("{} {} {}", entry.id, entry.title, entry.search))
                            })
                            .collect();
                        if !manifest
                            .entries
                            .iter()
                            .any(|entry| Browse::for_entry(entry) == this.browse)
                        {
                            this.browse = Browse::ALL
                                .into_iter()
                                .find(|kind| {
                                    manifest
                                        .entries
                                        .iter()
                                        .any(|entry| Browse::for_entry(entry) == *kind)
                                })
                                .unwrap_or(Browse::Sources);
                            this.class = None;
                            this.review = None;
                        }
                        this.manifest = Load::Ready((location, manifest));
                        this.filter();
                    }
                    Err(_) => this.manifest = Load::Unavailable,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn matching(&self, index: usize) -> bool {
        matches_query(&self.search_text[index], &self.query)
            && matches!(&self.manifest, Load::Ready((_, manifest))
                if self.navigation.matches(&manifest.entries[index]))
    }

    fn filter(&mut self) {
        let Load::Ready((_, manifest)) = &self.manifest else {
            return;
        };
        self.rows = manifest
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                (Browse::for_entry(entry) == self.browse
                    && self.matching(index)
                    && self.class.is_none_or(|class| Some(class) == entry.class)
                    && self.review.is_none_or(|review| review == entry.review))
                .then_some(index)
            })
            .collect();
        self.page = 0;
        if self
            .selected
            .is_some_and(|index| !self.rows.contains(&index))
        {
            self.workflow.clear_selection();
            self.selected = None;
            self.detail = Load::Loading;
            self.body = None;
            self.detail_task = None;
            self.reference_task = None;
            self.reference_failed = false;
        }
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Load::Ready((location, manifest)) = &self.manifest else {
            return;
        };
        let entry = &manifest.entries[index];
        self.navigation.visible = false;
        self.evidence.visible = false;
        let locator = location.detail(&manifest.generation, index);
        let (address, id, kind) = (self.address, entry.id.clone(), entry.kind);
        self.workflow.clear_selection();
        self.selected = Some(index);
        self.detail = Load::Loading;
        self.body = None;
        self.scroll = ScrollHandle::new();
        self.evidence_pages = [0; 4];
        self.reference_task = None;
        self.reference_failed = false;
        self.detail_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = timely(detail(address, locator, &id, kind)).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.detail = match result {
                    Ok(mut detail) => {
                        let body = std::mem::take(&mut detail.body);
                        if !body.is_empty() {
                            this.body = Some(cx.new(|cx| {
                                EditorState::new(window, cx)
                                    .soft_wrap(true)
                                    .default_value(body)
                            }));
                        }
                        Load::Ready(detail)
                    }
                    Err(_) => Load::Unavailable,
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open(&mut self, locator: DocumentLocator, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address;
        self.reference_failed = false;
        self.reference_task = Some(cx.spawn_in(window, async move |view, cx| {
            let file = timely(resolve(address, locator)).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.reference_task = None;
                match file {
                    Ok(file) => {
                        let _ = this.client.update(cx, |client, cx| {
                            if client.literature_is_active(&this.file.id) {
                                client.show_literature_reference(file, window, cx);
                            }
                        });
                    }
                    Err(_) => this.reference_failed = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn button(&self, id: impl Into<gpui_kit::ElementId>, key: &'static str) -> Button {
        touch_button(id).ghost().label(self.locale.text(key))
    }

    fn count(&self, key: &'static str, count: usize) -> String {
        let mut args = FluentArgs::new();
        args.set("label", self.locale.text(key));
        args.set("count", count.to_string());
        self.locale.format("literature-count", &args)
    }

    fn status(&self, id: &'static str, key: &'static str, cx: &Context<Self>) -> AnyElement {
        div()
            .id(id)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(self.locale.text(key))
            .into_any_element()
    }

    fn filters(&self, index: &Manifest, cx: &Context<Self>) -> AnyElement {
        let mut kinds = [0; 4];
        let mut classes = [0; 4];
        let mut reviews = [0; 4];
        let review_options = [
            Some(Review::Pass),
            Some(Review::Findings),
            Some(Review::Stale),
            None,
        ];
        for (ordinal, entry) in index.entries.iter().enumerate() {
            if !self.matching(ordinal) {
                continue;
            }
            let browse = Browse::for_entry(entry);
            if let Some(pos) = Browse::ALL.iter().position(|kind| *kind == browse) {
                kinds[pos] += 1;
            }
            if browse != self.browse {
                continue;
            }
            if self.review.is_none_or(|review| review == entry.review) {
                if let Some(pos) = Class::FILTERS
                    .iter()
                    .position(|class| Some(*class) == entry.class)
                {
                    classes[pos] += 1;
                }
            }
            if self.class.is_none_or(|class| Some(class) == entry.class) {
                if let Some(pos) = review_options
                    .iter()
                    .position(|review| *review == entry.review)
                {
                    reviews[pos] += 1;
                }
            }
        }
        let browse = h_flex()
            .gap_1()
            .flex_wrap()
            .children(Browse::ALL.into_iter().zip(kinds).map(|(mode, count)| {
                self.button(mode.key(), mode.key())
                    .label(self.count(mode.key(), count))
                    .selected(mode == self.browse)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.browse = mode;
                        this.class = None;
                        this.review = None;
                        this.filter();
                        cx.notify();
                    }))
            }));
        let filters = |key| {
            h_flex().gap_1().flex_wrap().child(
                div()
                    .px_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.locale.text(key)),
            )
        };
        v_flex()
            .gap_1()
            .child(browse)
            .when(self.browse == Browse::Claims, |view| {
                view.child(
                    filters("literature-class").children(
                        Class::FILTERS
                            .into_iter()
                            .zip(classes)
                            .map(|(class, count)| {
                                self.button(class.key(), class.key())
                                    .label(self.count(class.key(), count))
                                    .selected(self.class == Some(class))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.class = (this.class != Some(class)).then_some(class);
                                        this.filter();
                                        cx.notify();
                                    }))
                            }),
                    ),
                )
            })
            .when(
                matches!(self.browse, Browse::Claims | Browse::Gaps),
                |view| {
                    view.child(
                        filters("literature-review").children(
                            review_options
                                .into_iter()
                                .zip(reviews)
                                .map(|(review, count)| {
                                    self.button(review_key(review), review_key(review))
                                        .label(self.count(review_key(review), count))
                                        .selected(self.review == Some(review))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.review =
                                                (this.review != Some(review)).then_some(review);
                                            this.filter();
                                            cx.notify();
                                        }))
                                }),
                        ),
                    )
                },
            )
            .into_any_element()
    }

    fn rows(&self, index: &Manifest, wide: bool, cx: &Context<Self>) -> AnyElement {
        let start = self.page * PAGE;
        let end = (start + PAGE).min(self.rows.len());
        let paging = h_flex()
            .gap_1()
            .children((start > 0).then(|| {
                self.button("literature-prev", "literature-prev")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.page -= 1;
                        cx.notify();
                    }))
            }))
            .child(div().px_2().text_sm().child(if end == 0 {
                "0".to_owned()
            } else {
                format!("{}–{} / {}", start + 1, end, self.rows.len())
            }))
            .children((end < self.rows.len()).then(|| {
                self.button("literature-next", "literature-next")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.page += 1;
                        cx.notify();
                    }))
            }));
        v_flex()
            .min_h_0()
            .min_w_0()
            .when(wide, |list| {
                list.w(px(225.))
                    .flex_none()
                    .border_r_1()
                    .border_color(cx.theme().border)
            })
            .when(!wide, |list| {
                list.h(px(150.))
                    .flex_none()
                    .w_full()
                    .border_b_1()
                    .border_color(cx.theme().border)
            })
            .child(paging)
            .child(
                v_flex()
                    .id(("literature-list", self.page))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .children(
                        (end == 0).then(|| self.status("literature-empty", "literature-empty", cx)),
                    )
                    .children(self.rows[start..end].iter().map(|&ordinal| {
                        let entry = &index.entries[ordinal];
                        touch_button(format!("literature-row-{ordinal}"))
                            .ghost()
                            .w_full()
                            .justify_start()
                            .selected(self.selected == Some(ordinal))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .text_left()
                                    .child(div().truncate().child(entry.title.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(entry.id.clone()),
                                    ),
                            )
                            .accessibility_label(entry.title.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select(ordinal, window, cx)
                            }))
                    })),
            )
            .into_any_element()
    }

    fn field(&self, key: &'static str, value: &str, cx: &Context<Self>) -> AnyElement {
        div()
            .text_sm()
            .min_w_0()
            .whitespace_normal()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.locale.text(key)),
            )
            .child(value.to_owned())
            .into_any_element()
    }

    fn link(
        &self,
        location: &Location,
        path: Option<&str>,
        target: Target,
        id: String,
        key: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        match path.and_then(|path| location.reference(path, target)) {
            Some(locator) => {
                let button = self.button(id, key);
                let button = if matches!(target, Target::Original) {
                    let name = locator.relative_path.rsplit('/').next().unwrap_or_default();
                    button
                        .tooltip(name.to_owned())
                        .label(format!("{} · {name}", self.locale.text(key)))
                } else {
                    button
                };
                button
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open(locator.clone(), window, cx)
                    }))
                    .into_any_element()
            }
            None => self.status(
                "literature-invalid-reference",
                "literature-reference-unavailable",
                cx,
            ),
        }
    }

    fn source(
        &self,
        location: &Location,
        source: &Source,
        prefix: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        v_flex()
            .min_w_0()
            .gap_1()
            .child(div().font_semibold().child(source.title.clone()))
            .children(
                [
                    ("literature-depth", &source.depth),
                    ("literature-license", &source.license),
                    ("literature-terms", &source.terms_url),
                ]
                .into_iter()
                .filter(|(_, value)| !value.is_empty())
                .map(|(key, value)| self.field(key, value, cx)),
            )
            .child(
                h_flex().gap_1().flex_wrap().children(
                    std::iter::once(self.link(
                        location,
                        source.card.as_deref(),
                        Target::Source,
                        format!("{prefix}-source"),
                        "literature-open-source",
                        cx,
                    ))
                    .chain(source.originals.iter().take(32).enumerate().map(
                        |(i, path)| {
                            self.link(
                                location,
                                Some(path),
                                Target::Original,
                                format!("{prefix}-original-{i}"),
                                "literature-open-original",
                                cx,
                            )
                        },
                    )),
                ),
            )
            .into_any_element()
    }

    fn record(
        &self,
        location: &Location,
        record: &Record,
        prefix: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        v_flex()
            .min_w_0()
            .gap_2()
            .rounded_md()
            .p_3()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(record.id.clone()),
            )
            .when(record.missing, |card| {
                card.child(self.status(
                    "literature-missing-record",
                    "literature-missing-record",
                    cx,
                ))
            })
            .when(!record.missing, |card| {
                card.children((!record.about.is_empty()).then(|| div().child(record.about.clone())))
                    .child(self.field(
                        "literature-location",
                        if record.loc.is_empty() {
                            self.locale.text("literature-missing-locator")
                        } else {
                            &record.loc
                        },
                        cx,
                    ))
                    .children(
                        [
                            ("literature-conditions", &record.conditions),
                            ("literature-group-conditions", &record.group_conditions),
                            ("literature-direction", &record.direction),
                        ]
                        .into_iter()
                        .filter(|(_, value)| !value.is_empty())
                        .map(|(key, value)| self.field(key, value, cx)),
                    )
                    .children(record.file.as_ref().map(|path| {
                        self.link(
                            location,
                            Some(path),
                            Target::Record,
                            format!("{prefix}-record"),
                            "literature-open-record",
                            cx,
                        )
                    }))
                    .child(match &record.source_info {
                        Some(source) => self.source(location, source, prefix, cx),
                        None => self.field("literature-source-unavailable", &record.source, cx),
                    })
            })
            .into_any_element()
    }

    fn evidence(
        &self,
        location: &Location,
        records: &[Record],
        key: &'static str,
        group: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let start = self.evidence_pages[group] * EVIDENCE_PAGE;
        let end = (start + EVIDENCE_PAGE).min(records.len());
        v_flex()
            .flex_basis(relative(0.47))
            .flex_grow_1()
            .min_w(px(200.))
            .min_h_0()
            .gap_2()
            .rounded_md()
            .p_2()
            .bg(cx.theme().muted)
            .child(
                div()
                    .px_1()
                    .font_semibold()
                    .child(self.count(key, records.len())),
            )
            .children(records[start..end].iter().enumerate().map(|(i, record)| {
                self.record(
                    location,
                    record,
                    &format!("literature-evidence-{group}-{}", start + i),
                    cx,
                )
            }))
            .children(
                (records.is_empty())
                    .then(|| self.status("literature-no-evidence", "literature-no-evidence", cx)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .children((start > 0).then(|| {
                        self.button(
                            format!("literature-evidence-prev-{group}"),
                            "literature-prev",
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.evidence_pages[group] -= 1;
                            cx.notify();
                        }))
                    }))
                    .children((end < records.len()).then(|| {
                        self.button(
                            format!("literature-evidence-next-{group}"),
                            "literature-next",
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.evidence_pages[group] += 1;
                            cx.notify();
                        }))
                    })),
            )
            .into_any_element()
    }

    fn selection(
        &self,
        location: &Location,
        manifest: &Manifest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let detail = v_flex()
            .id("literature-detail")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap_3()
            .p_4()
            .flex_1()
            .min_w_0()
            .min_h_0();
        let Some(index) = self.selected else {
            return detail
                .child(self.status("literature-select", "literature-select", cx))
                .into_any_element();
        };
        let entry = &manifest.entries[index];
        let detail = detail
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(entry.id.clone()),
            )
            .child(div().text_xl().font_semibold().child(entry.title.clone()))
            .children(manifest.evidence.iter().position(|node| node.entry == Some(index)).map(|node| {
                self.button("literature-trace-entry", "literature-evidence-trace")
                    .on_click(cx.listener(move |this, _, _, cx| this.trace(node, cx)))
            }))
            .children(entry.class.map(|class| {
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(self.field("literature-class", self.locale.text(class.key()), cx))
                    .child(self.field(
                        "literature-review",
                        self.locale.text(review_key(entry.review)),
                        cx,
                    ))
            }));
        let loaded = match &self.detail {
            Load::Loading => {
                return detail
                    .child(self.status("literature-detail-loading", "literature-loading", cx))
                    .into_any_element()
            }
            Load::Unavailable => {
                return detail
                    .child(self.status(
                        "literature-detail-unavailable",
                        "literature-unavailable",
                        cx,
                    ))
                    .into_any_element()
            }
            Load::Ready(loaded) => loaded,
        };
        detail
            .child(self.reading_button(cx))
            .children(
                self.reference_task
                    .as_ref()
                    .map(|_| self.status("literature-opening", "literature-loading", cx)),
            )
            .children(self.reference_failed.then(|| {
                self.status(
                    "literature-reference-unavailable",
                    "literature-reference-unavailable",
                    cx,
                )
            }))
            .children(loaded.groups.as_ref().map(|groups| {
                v_flex()
                    .gap_3()
                    .child(self.link(
                        location,
                        loaded.card.as_deref(),
                        Target::Claim,
                        "literature-claim-card".into(),
                        "literature-open-claim",
                        cx,
                    ))
                    .children(self.body.as_ref().map(|body| {
                        div().id("literature-claim-body").child(
                            Editor::new(body)
                                .readonly(true)
                                .h(px(164.))
                                .aria_label(self.locale.text("literature-claim-body")),
                        )
                    }))
                    .children(self.body.as_ref().map(|_| self.passage_controls(cx)))
                    .children(
                        (!loaded.conditions.is_empty())
                            .then(|| self.field("literature-conditions", &loaded.conditions, cx)),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .flex_wrap()
                            .gap_2()
                            .child(self.evidence(
                                location,
                                &groups.supports,
                                "literature-supports",
                                0,
                                cx,
                            ))
                            .child(self.evidence(
                                location,
                                &groups.against,
                                "literature-against",
                                1,
                                cx,
                            )),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .flex_wrap()
                            .gap_2()
                            .child(self.evidence(location, &groups.null, "literature-null", 2, cx))
                            .child(self.evidence(
                                location,
                                &groups.context,
                                "literature-context",
                                3,
                                cx,
                            )),
                    )
            }))
            .children(
                loaded
                    .source_info
                    .as_ref()
                    .map(|source| self.source(location, source, "literature-detail", cx)),
            )
            .children(
                loaded
                    .record
                    .as_ref()
                    .map(|record| self.record(location, record, "literature-detail", cx)),
            )
            .children((!loaded.searches.is_empty()).then(|| {
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_semibold()
                            .child(self.locale.text("literature-search-log")),
                    )
                    .children(loaded.searches.iter().map(|search| {
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(div().child(search.id.clone()))
                            .child(self.field("literature-date", &search.date, cx))
                            .child(self.field("literature-hits", &search.hits, cx))
                            .child(self.field("literature-screened", &search.screened, cx))
                    }))
            }))
            .into_any_element()
    }
}

impl gpui_kit::Render for Literature {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = self.width >= px(690.);
        let previous = self.width;
        let weak = cx.weak_entity();
        let measure = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if bounds.size.width != previous {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.width = bounds.size.width;
                            cx.notify();
                        });
                    });
                }
            },
        )
        .absolute()
        .size_full();
        let title = self
            .title()
            .unwrap_or_else(|| self.locale.text("literature-title"));
        let header = h_flex()
            .gap_2()
            .justify_between()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(title.to_owned()),
            )
            .child(h_flex().gap_1()
                .children(self.recipe_toggle(cx))
                .children((!self.recipes.busy()).then(|| {
                    self.button("literature-refresh", "fuzukue-client-refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
                })));
        v_flex()
            .id("literature-tab")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .child(measure)
            .child(
                v_flex()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(header)
                    .children((!self.recipes.visible && matches!(self.manifest, Load::Ready(_))).then(|| {
                        Input::new(&self.input)
                            .id("literature-search")
                            .aria_label(self.locale.text("literature-search"))
                    }))
                    .children(match &self.manifest {
                        Load::Ready(_) if self.recipes.visible => None,
                        Load::Ready((_, index)) => Some(v_flex()
                            .child(self.filters(index, cx))
                            .children((!index.evidence.is_empty()).then(|| self.evidence_toggle(cx)))
                            .children((!index.maps.is_empty() || !index.routes.is_empty() || !index.facets.is_empty()
                                || self.selected.is_some()).then(|| self.navigation_controls(index, cx)))
                            .into_any_element()),
                        Load::Unavailable => Some(self.status(
                            "literature-unavailable",
                            "literature-unavailable",
                            cx,
                        )),
                        Load::Loading => {
                            Some(self.status("literature-loading", "literature-loading", cx))
                        }
                    }),
            )
            .children(match &self.manifest {
                Load::Ready((location, index)) => Some(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .when(!wide, |layout| layout.flex_col())
                        .when(self.recipes.visible, |layout| {
                            layout.child(self.recipe_panel(index, cx))
                        })
                        .when(!self.recipes.visible && self.evidence.visible, |layout| {
                            layout.child(self.evidence_panel(location, index, cx))
                        })
                        .when(!self.recipes.visible && !self.evidence.visible, |layout| {
                            layout.child(self.rows(index, wide, cx))
                                .child(self.navigation_panel(index, cx)
                                    .unwrap_or_else(|| self.selection(location, index, cx)))
                        }),
                ),
                _ => None,
            })
    }
}
