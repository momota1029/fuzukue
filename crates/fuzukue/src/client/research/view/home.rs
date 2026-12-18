use super::*;
use crate::{document_browser::DocumentBrowser, files_tab::Pane};
use unicode_segmentation::UnicodeSegmentation as _;

const FILE: &[u8] = include_bytes!("../../../../assets/icons/file-text.svg");
const CHAT: &[u8] = include_bytes!("../../../../assets/icons/message-square.svg");
const CHECK: &[u8] = include_bytes!("../../../../assets/icons/check.svg");
const MEMO: &[u8] = include_bytes!("../../../../assets/icons/file-pen-line.svg");
const FOLDER: &[u8] = include_bytes!("../../../../assets/icons/folder.svg");
const PIN: &[u8] = include_bytes!("../../../../assets/icons/pin.svg");
const REMOVE: &[u8] = include_bytes!("../../../../assets/icons/minus.svg");
const DISMISS: &[u8] = include_bytes!("../../../../assets/icons/x.svg");
const BOOK: &[u8] = include_bytes!("../../../../assets/icons/book-open.svg");

struct Row {
    item: Resource,
    title: String,
    kind: String,
    parents: Vec<String>,
    context_depth: usize,
    status: Option<&'static str>,
    location: Option<String>,
    icon: &'static [u8],
}

// Saved metadata only. Never load a preview to fill a label, and suppress
// the old hint as soon as an open editor sees a different edition.
fn last_location(
    client: &Client,
    entry: &recent::Entry,
    narrow: bool,
    cx: &Context<Client>,
) -> Option<String> {
    use recent::Spot;
    let place = entry.place.as_ref()?;
    if client.research.pins.unavailable.as_ref() == Some(&entry.resource) {
        return None;
    }
    if let Some(tab) = entry.resource.tab(client) {
        if tab.has_unsaved_changes(cx)
            || tab.is_saving(cx)
            || tab.viewer.as_ref()?.read(cx).desk_revision()? != place.version
        {
            return None;
        }
    }
    let (key, number) = match &place.spot {
        Spot::Text { line: Some(n), .. } => (
            if narrow {
                "desk-line-short"
            } else {
                "desk-last-line"
            },
            *n,
        ),
        Spot::Pdf { anchor }
        | Spot::Reader {
            anchor: Some(anchor),
            ..
        } => (
            if narrow {
                "desk-page-short"
            } else {
                "desk-last-page"
            },
            anchor.position().page + 1,
        ),
        _ => return None,
    };
    let mut args = fuzukue_i18n::FluentArgs::new();
    args.set("number", number);
    Some(client.locale.format(key, &args))
}

// Use the editor's filename-only classification. Building a row must not read the file.
fn file_kind(title: &str) -> Option<String> {
    match fuzukue_view::source_language(title) {
        "rust" => Some("Rust".into()),
        "lean" => Some("Lean".into()),
        "yulang" => Some("Yulang".into()),
        "tex" => Some("TeX".into()),
        "markdown" => Some("Markdown".into()),
        _ => title
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .filter(|ext| !ext.is_empty() && ext.len() <= 6)
            .map(str::to_uppercase),
    }
}

impl Row {
    fn new(client: &Client, item: Resource, cx: &Context<Client>) -> Self {
        let l = client.locale;
        let tab = item.tab(client);
        let status = tab.map(|tab| {
            if tab.has_unsaved_changes(cx) {
                "editor-unsaved"
            } else {
                "desk-opened"
            }
        });
        let mut parents = Vec::new();
        let mut context_depth = 0;
        let (title, kind, icon) = match &item {
            Resource::Memo { .. } => {
                let name = tab
                    .map(|t| client.tab_label(t, cx))
                    .unwrap_or_else(|| l.text("desk-memo").into());
                (name, l.text("desk-memo").to_owned(), MEMO)
            }
            Resource::Folder { root, path } => {
                let mut parts = crate::files_tab::breadcrumbs(path);
                let title = parts.pop().map_or_else(|| root.name.clone(), |(n, _)| n);
                parents.extend(parts.into_iter().rev().map(|(name, _)| name));
                (title, l.text("desk-folder").to_owned(), FOLDER)
            }
            Resource::File { file } => {
                let loc = &file.locator;
                let mut parts = crate::files_tab::breadcrumbs(&loc.relative_path);
                let title = parts
                    .pop()
                    .map_or_else(|| loc.relative_path.clone(), |(n, _)| n);
                // Anchor the short path at the closest pinned project folder, if any.
                // Scope and host spelling rules are identical to pin deduplication.
                parts.reverse();
                context_depth = parts
                    .iter()
                    .position(|(_, path)| {
                        client
                            .research
                            .pins
                            .items
                            .iter()
                            .any(|p| p.is_folder_at(loc, path))
                    })
                    .unwrap_or(0)
                    + 1;
                parents.extend(parts.into_iter().map(|(name, _)| name));
                let kind = file_kind(&title).unwrap_or_else(|| l.text("desk-file").into());
                (title, kind, FILE)
            }
        };
        Self {
            item,
            title,
            kind,
            parents,
            context_depth,
            status,
            location: None,
            icon,
        }
    }

    // Prefer the distinguishing ancestor over a shared project name. For
    // instance, two crates inside one pinned repo can both have src/lib.rs.
    fn context(&self, rows: &[Self]) -> String {
        let shared = rows
            .iter()
            .filter(|other| {
                self.title.eq_ignore_ascii_case(&other.title)
                    && self.kind == other.kind
                    && self.parents != other.parents
            })
            .map(|other| {
                self.parents
                    .iter()
                    .zip(&other.parents)
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max();
        let depth = match shared {
            None => self.context_depth,
            Some(0) => self.context_depth.max(1),
            Some(n) => n + 1,
        };
        let context = match &self.parents[..depth.min(self.parents.len())] {
            [] => String::new(),
            [parent] => parent.clone(),
            [parent, project] => format!("{project} / {parent}"),
            [parent, .., project] => format!("{project} / … / {parent}"),
        };
        // Preserve both ends on narrow desks, especially a shared project
        // prefix followed by different test or specification subfolders.
        let mut clusters = context.grapheme_indices(true);
        if let (Some((left, _)), Some((right, _))) = (clusters.nth(9), clusters.nth_back(8)) {
            format!("{}…{}", &context[..left], &context[right..])
        } else {
            context
        }
    }

    // Number remaining collisions across work and pins without exposing host
    // or root IDs. A label is never used to identify the item being opened.
    fn hints(rows: &[Self], narrow: bool) -> Vec<String> {
        let contexts: Vec<_> = rows.iter().map(|row| row.context(rows)).collect();
        rows.iter()
            .enumerate()
            .map(|(i, row)| {
                let mut hint = row.kind.clone();
                let mut ordinal = 1;
                let mut same_name = false;
                let mut same_context = false;
                for (j, other) in rows.iter().enumerate() {
                    if i != j
                        && row.title.eq_ignore_ascii_case(&other.title)
                        && row.kind == other.kind
                    {
                        same_name = true;
                        if contexts[i] == contexts[j] {
                            same_context = true;
                            ordinal += usize::from(j < i);
                        }
                    }
                }
                if same_context {
                    hint.push_str(&format!(" #{ordinal}"));
                } else if narrow
                    && !contexts[i].is_empty()
                    && matches!(row.item, Resource::File { .. })
                {
                    // Preserve the distinguishing folder for collisions. Otherwise
                    // keep the immediate parent and leave space for the location.
                    if same_name {
                        return contexts[i].clone();
                    }
                    let parent = if row.context_depth > 1 {
                        &row.parents[0]
                    } else {
                        &contexts[i]
                    };
                    if hint.graphemes(true).count() + parent.graphemes(true).count() > 15 {
                        return contexts[i].clone();
                    }
                    return format!("{hint}  ·  {parent}");
                }
                if !contexts[i].is_empty() {
                    hint.push_str("  ·  ");
                    hint.push_str(&contexts[i]);
                }
                hint
            })
            .collect()
    }
}

impl Client {
    // Give the tab switcher the same short, distinguishing parent folders
    // as the desk, even if the two files have identical basenames.
    pub(crate) fn open_tab_hints(
        &self,
        cx: &Context<Self>,
    ) -> std::collections::HashMap<usize, String> {
        let (indices, rows): (Vec<_>, Vec<_>) = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| Some((index, Row::new(self, Resource::from_tab(tab)?, cx))))
            .unzip();
        indices.into_iter().zip(Row::hints(&rows, true)).collect()
    }

    pub(super) fn research_home(&self, width: gpui_kit::Pixels, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let pins = &self.research.pins;
        let narrow = width < px(520.);
        // Leave each column space for a filename, location and two touch targets.
        let paired = width >= px(864.) && pins.layout.groups.len() >= 2;
        let history = &self.research.history;
        // One label namespace across all four sections. Pins win, then live
        // tabs (including restored tabs with no recorded user activity).
        let mut rows: Vec<Row> = Vec::new();
        for item in self.tabs.iter().filter_map(Resource::from_tab) {
            if !pins.items.iter().any(|p| p.same(&item)) && !rows.iter().any(|r| r.item.same(&item))
            {
                rows.push(Row::new(self, item, cx));
            }
        }
        let work = rows.len();
        let mut sections = vec![("work", "desk-work", 0..work)];
        for (writing, group, title) in [
            (true, "writing", "desk-writing"),
            (false, "reading", "desk-reading"),
        ] {
            let start = rows.len();
            for entry in history.items.iter().filter(|e| e.writing == writing) {
                let item = &entry.resource;
                if !pins.items.iter().any(|p| p.same(item))
                    && !rows.iter().any(|r| r.item.same(item))
                {
                    rows.push(Row::new(self, item.clone(), cx));
                }
            }
            if rows.len() > start {
                sections.push((group, title, start..rows.len()));
            }
        }
        let pinned_start = rows.len();
        rows.extend(
            pins.items
                .iter()
                .cloned()
                .map(|item| Row::new(self, item, cx)),
        );

        let mut hints = Row::hints(&rows, narrow);
        for (i, row) in rows.iter_mut().enumerate() {
            let Some(entry) = history
                .items
                .iter()
                .find(|entry| entry.resource == row.item)
            else {
                continue;
            };
            row.location = last_location(self, entry, narrow || (paired && i >= pinned_start), cx);
            let closed_memo = row.status.is_none() && matches!(row.item, Resource::Memo { .. });
            if (i >= pinned_start && !closed_memo) || (i < work && narrow && row.location.is_some())
            {
                continue;
            }
            if i < work {
                let activity = l.text(if entry.writing {
                    "desk-writing"
                } else {
                    "desk-reading"
                });
                hints[i].push_str(&format!("  ·  {activity}"));
                continue;
            }
            if let Some(time) = chrono::DateTime::from_timestamp(entry.visited, 0) {
                let stamp = time
                    .with_timezone(&chrono::Local)
                    .format("%m/%d %H:%M")
                    .to_string();
                // A closed memo's heading is part of its private body.
                if matches!(row.item, Resource::Memo { .. }) && hints[i] == row.kind {
                    hints[i] = stamp;
                } else if !narrow || matches!(row.item, Resource::Memo { .. }) {
                    hints[i].push_str(&format!("  ·  {stamp}"));
                }
            }
        }
        let muted = cx.theme().muted_foreground;
        let accent = ink(cx);
        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                touch_button("desk-questions")
                    .ghost()
                    .label(l.text("desk-questions"))
                    .on_click(cx.listener(|this, _, w, cx| this.show_questions(false, w, cx))),
            )
            .child(
                touch_button("desk-resume")
                    .ghost()
                    .label(l.text("research-resume"))
                    .on_click(cx.listener(|this, _, w, cx| this.show_questions(true, w, cx))),
            );
        let header = h_flex()
            .w_full()
            .justify_between()
            .gap_2()
            .flex_wrap()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Icon::default()
                            .data(BOOK)
                            .with_size(px(26.))
                            .text_color(accent),
                    )
                    .child(
                        div()
                            .id("desk-heading")
                            .text_2xl()
                            .font_semibold()
                            .child(l.text("research-title")),
                    ),
            )
            .child(actions);
        let mut panel = v_flex()
            .w_full()
            .max_w(px(if paired { 1104. } else { 816. }))
            .mx_auto()
            .flex_none()
            .px(px(if narrow { 16. } else { 32. }))
            .py(px(if narrow { 20. } else { 40. }))
            .gap_6()
            .child(header);
        let organized = !pins.layout.groups.is_empty() && self.research.notebook.editor.is_none();
        let pins_section = || {
            self.pinned_section(
                &rows[pinned_start..],
                &hints[pinned_start..],
                narrow,
                paired,
                cx,
            )
        };
        if organized {
            panel = panel.child(pins_section());
        }
        panel = panel.child(self.home_overview(narrow, cx));
        if pins.disk_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(l.text("desk-disk")),
            );
        }
        if history.disk_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(l.text("desk-history-error")),
            );
        }
        let clear_at = sections
            .iter()
            .find(|(g, _, _)| matches!(*g, "reading" | "writing"))
            .map_or("pin", |s| s.0);
        let clear_button = || {
            touch_button("desk-clear-history")
                .ghost()
                .text_color(muted)
                .label(l.text("desk-clear-history"))
                .tooltip(l.text("desk-clear-hint"))
                .on_click(cx.listener(|this, _, _, cx| this.forget_recent(None, cx)))
        };
        for (group, title, range) in sections {
            let mut heading = h_flex()
                .w_full()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .id(title)
                        .font_semibold()
                        .text_lg()
                        .child(l.text(title)),
                );
            if group == "work" {
                heading = heading.child(
                    touch_button("desk-files")
                        .ghost()
                        .text_color(accent)
                        .icon(Icon::default().data(FOLDER))
                        .label(l.text("fuzukue-client-files"))
                        .on_click(cx.listener(|this, _, w, cx| this.open_files(Pane::Main, w, cx))),
                );
            }
            let clear = group == clear_at && !history.items.is_empty();
            if clear {
                heading = heading.child(clear_button());
            }
            let mut list = v_flex()
                .w_full()
                .border_1()
                .rounded_lg()
                .border_color(cx.theme().border)
                .bg(accent.opacity(if cx.theme().is_dark() { 0.035 } else { 0.022 }));
            if range.is_empty() {
                let key = "desk-empty-work";
                list = list
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .whitespace_normal()
                            .line_height(relative(1.55))
                            .text_sm()
                            .text_color(muted)
                            .child(l.text(key)),
                    )
                    .map(|list| {
                        list.child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    touch_button("desk-open-file")
                                        .primary()
                                        .label(l.text("fuzukue-client-open-file"))
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.pick_document_path(w, cx)
                                        })),
                                )
                                .child(
                                    touch_button("desk-memo")
                                        .ghost()
                                        .label(l.text("fuzukue-client-new-memo"))
                                        .disabled(!self.tabs_available())
                                        .on_click(
                                            cx.listener(|this, _, w, cx| this.create_memo(w, cx)),
                                        ),
                                ),
                        )
                    });
            }
            for (index, i) in range.enumerate() {
                list = list.child(self.desk_row(&rows[i], &hints[i], index, group, cx));
            }
            panel = panel.child(v_flex().w_full().gap_2().child(heading).child(list));
        }
        if !organized {
            panel = panel.child(pins_section());
        }
        if clear_at == "pin" && !history.items.is_empty() {
            panel = panel.child(h_flex().child(clear_button()));
        }
        let scroll = self.research.home_scroll.clone();
        v_flex()
            .size_full()
            .min_h_0()
            .id("desk-home")
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .vertical_scrollbar(&scroll)
            .on_drag_move::<Drag>(move |event, w, _| {
                let y = event.event.position.y;
                let area = event.bounds;
                if !area.contains(&event.event.position) {
                    return;
                }
                let dy = if y < area.top() + px(44.) {
                    px(18.)
                } else if y > area.bottom() - px(44.) {
                    px(-18.)
                } else {
                    return;
                };
                let mut offset = scroll.offset();
                offset.y = (offset.y + dy).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                w.refresh();
            })
            .on_drop(cx.listener(|this, drag: &Drag, w, cx| this.drop_on_desk(drag, w, cx)))
            .child(panel)
            .into_any_element()
    }

    fn pinned_section(
        &self,
        rows: &[Row],
        hints: &[String],
        narrow: bool,
        paired: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let accent = ink(cx);
        let muted = cx.theme().muted_foreground;
        let layout = &self.research.pins.layout;
        let add = touch_button("desk-add")
            .ghost()
            .text_color(accent)
            .icon(IconName::Plus)
            .accessibility_label(l.text("desk-add"))
            .tooltip(l.text("desk-add"))
            .when(!narrow, |b| b.label(l.text("desk-add")))
            .on_click(cx.listener(|this, _, w, cx| {
                let client = cx.weak_entity();
                DocumentBrowser::open_picker(
                    this.address,
                    this.locale,
                    "desk-add",
                    w,
                    cx,
                    Some(client.clone()),
                    move |file, w, cx| {
                        let _ = client.update(cx, |this, cx| {
                            this.set_desk_pin(Resource::File { file }, true, w, cx)
                        });
                    },
                );
            }));
        let heading = h_flex()
            .w_full()
            .justify_between()
            .gap_1()
            .flex_wrap()
            .child(
                div()
                    .id("desk-resources")
                    .font_semibold()
                    .text_lg()
                    .child(l.text("desk-resources")),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        touch_button("desk-new-group")
                            .ghost()
                            .text_color(accent)
                            .label(l.text("desk-new-group"))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.name_group(None, String::new(), w, cx)
                            })),
                    )
                    .child(add),
            );
        let mut section = v_flex()
            .w_full()
            .gap_2()
            .child(self.drop_slot(heading, "", None, cx));
        let switch = !paired && layout.groups.len() > 1;
        let focus = self
            .research
            .compact_group
            .as_deref()
            .filter(|id| switch && layout.groups.iter().any(|group| group.id == *id));
        if switch {
            section = section.child(self.group_switcher(focus, cx));
        }
        let mut resource_index = 0;
        let mut pin = 0;
        let chats = self.desk_chats();
        let mut left: Option<AnyElement> = None;
        for (i, (group, cards)) in layout.sections().enumerate() {
            // Keep the same card and document indices as in the full layout.
            if !group.is_empty() && focus.is_some_and(|selected| selected != group) {
                pin += cards.len();
                resource_index += cards
                    .iter()
                    .filter(|card| matches!(card, Card::Resource { .. }))
                    .count();
                continue;
            }
            let mut list = v_flex()
                .w_full()
                .border_1()
                .rounded_lg()
                .border_color(cx.theme().border)
                .bg(accent.opacity(if cx.theme().is_dark() { 0.035 } else { 0.022 }));
            if !group.is_empty() {
                list = list.child(self.group_header(i, cx));
            } else if !layout.groups.is_empty() {
                list = list.child(
                    self.drop_slot(
                        h_flex()
                            .id("desk-loose-header")
                            .w_full()
                            .px_2()
                            .min_h(px(44.))
                            .text_sm()
                            .text_color(muted)
                            .child(l.text("desk-loose")),
                        group,
                        None,
                        cx,
                    ),
                );
            }
            if cards.is_empty() && layout.groups.is_empty() {
                list = list.child(
                    div()
                        .p_4()
                        .whitespace_normal()
                        .line_height(relative(1.55))
                        .text_sm()
                        .text_color(muted)
                        .child(l.text("desk-empty-pins")),
                );
            }
            for (j, card) in cards.iter().enumerate() {
                let content = if matches!(card, Card::Resource { .. }) {
                    let index = resource_index;
                    resource_index += 1;
                    self.desk_row(&rows[index], &hints[index], index, "pin", cx)
                } else {
                    self.link_pin(card, &chats, pin, narrow || paired, cx)
                };
                let row = div()
                    .w_full()
                    .id(format!("desk-slot-{pin}"))
                    .when(j > 0 || !layout.groups.is_empty(), |s| {
                        s.border_t_1().border_color(cx.theme().border)
                    })
                    .child(content);
                list = list.child(self.drop_slot(row, group, Some(card), cx));
                pin += 1;
            }
            let block = self.drop_slot(list, group, None, cx);
            if let Some(first) = left.take() {
                section = section.child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap_3()
                        .child(div().flex_1().min_w_0().child(first))
                        .child(div().flex_1().min_w_0().child(block)),
                );
            } else if paired && i + 1 < layout.groups.len() {
                left = Some(block);
            } else {
                section = section.child(block);
            }
        }
        section
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .line_height(relative(1.55))
                    .child(l.text("desk-local")),
            )
            .into_any_element()
    }

    fn link_pin(
        &self,
        card: &Card,
        chats: &std::collections::BTreeMap<String, String>,
        index: usize,
        narrow: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let desk = &self.research;
        let mut available = true;
        let (title, detail, icon) = match card {
            Card::Resource { .. } => unreachable!(),
            Card::Note { id } => {
                let note = desk.notebook.data.notes.iter().find(|n| n.id == *id);
                available = note.is_some() && desk.notebook.editor.is_none();
                (
                    note.map(|n| n.text.clone())
                        .unwrap_or_else(|| l.text("editor-comment-unavailable").into()),
                    l.text("desk-local-note").to_owned(),
                    MEMO,
                )
            }
            Card::Question { thread, id } | Card::Result { thread, id, .. } => {
                let row = desk
                    .overview
                    .rows
                    .iter()
                    .find(|r| &r.thread_id == thread && &r.question_id == id);
                let chat = chats
                    .get(thread)
                    .map(String::as_str)
                    .unwrap_or(l.text("desk-untitled"));
                let chat = overview::compact_label(chat, if narrow { 16 } else { 52 });
                let draft = desk
                    .boards
                    .get(thread)
                    .and_then(|b| b.local.draft.as_ref())
                    .filter(|d| &d.id == id);
                let text = row
                    .map(|r| r.text.clone())
                    .or_else(|| draft.map(|d| d.text.clone()))
                    .unwrap_or_else(|| l.text("editor-comment-unavailable").into());
                if let Card::Result { cursor, result, .. } = card {
                    // The latest summary may belong to a different worker. Label the
                    // exact link by its source and distinguish siblings on one post.
                    let mut siblings = desk
                        .pins
                        .layout
                        .sections()
                        .flat_map(|(_, cards)| cards)
                        .filter_map(|c| match c {
                            Card::Result {
                                thread: chat,
                                cursor: at,
                                result,
                                ..
                            } if chat == thread && at == cursor => Some(result),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    let mut handoff = format!("#{cursor}");
                    if siblings.len() > 1 {
                        siblings.sort();
                        let n = siblings.partition_point(|r| *r < result) + 1;
                        handoff.push_str(&format!(" · {n}/{}", siblings.len()));
                    }
                    (
                        text,
                        format!("{} {handoff}  ·  {chat}", l.text("research-short-result")),
                        CHECK,
                    )
                } else {
                    let status = l.text(match row {
                        None if draft.is_some() => "research-resume-draft",
                        None => "desk-questions",
                        Some(_) if desk.overview.status() != Connection::Ready => {
                            "research-previous"
                        }
                        Some(row) if row.activity.running > 0 => "desk-running",
                        Some(row) if row.activity.waiting > 0 => "desk-waiting",
                        Some(row) if row.activity.latest == 0 => "research-saved",
                        Some(row) => State::worker(&row.activity.status).label(),
                    });
                    let title = if row.is_some_and(|r| r.unseen) {
                        format!("•  {text}")
                    } else {
                        text
                    };
                    (title, format!("{status}  ·  {chat}"), CHAT)
                }
            }
        };
        let label = match card {
            Card::Result { result, .. } => format!("{title} · {detail} · {result}"),
            _ => format!("{title} · {detail}"),
        };
        let open = card.clone();
        let remove = card.clone();
        h_flex()
            .id(format!("desk-link-row-{index}"))
            .w_full()
            .min_w_0()
            .px_2()
            .py_1()
            .gap_1()
            .on_drag(Drag::new(self, card.clone(), title.clone()), Drag::preview)
            .child(
                touch_button(format!("desk-link-{index}"))
                    .ghost()
                    .h(px(58.))
                    .flex_1()
                    .min_w_0()
                    .justify_start()
                    .disabled(!available || !self.tabs_available())
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .child(
                                Icon::default()
                                    .data(icon)
                                    .with_size(px(20.))
                                    .text_color(ink(cx))
                                    .flex_none(),
                            )
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .text_left()
                                    .line_height(px(if narrow { 18. } else { 21. }))
                                    .child(
                                        div()
                                            .font_semibold()
                                            .when(narrow, |s| {
                                                s.text_sm()
                                                    .whitespace_normal()
                                                    .line_clamp(2)
                                                    .text_ellipsis()
                                            })
                                            .when(!narrow, |s| s.truncate())
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(detail),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if w.has_marked_text(cx) {
                            return;
                        }
                        match &open {
                            Card::Note { id } => {
                                this.edit_note(Some(id), w, cx);
                            }
                            Card::Question { thread, id } => {
                                this.open_linked_question(thread, id, w, cx)
                            }
                            Card::Result {
                                thread,
                                id,
                                cursor,
                                result,
                            } => {
                                this.research.thread = Some(thread.clone());
                                this.remember_question(thread, id, None, None);
                                this.open_research_link(
                                    thread,
                                    *cursor,
                                    Some(result.clone()),
                                    w,
                                    cx,
                                );
                            }
                            Card::Resource { .. } => unreachable!(),
                        }
                    })),
            )
            .child(self.move_menu(format!("desk-move-link-{index}"), &label, card.clone(), cx))
            .child(
                touch_button(format!("desk-unpin-{index}"))
                    .ghost()
                    .flex_none()
                    .icon(Icon::default().data(REMOVE))
                    .tooltip(l.text("desk-remove"))
                    .accessibility_label(format!("{} · {label}", l.text("desk-remove")))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.edit_desk(Change::Remove(remove.clone()), w, cx);
                    })),
            )
            .into_any_element()
    }

    fn desk_row(
        &self,
        row: &Row,
        hint: &str,
        index: usize,
        group: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let accent = ink(cx);
        let pins = &self.research.pins;
        let item = row.item.clone();
        let open = item.clone();
        let missing = pins.unavailable.as_ref() == Some(&item);
        let status = if pins.opening.as_ref() == Some(&item) {
            Some("desk-opening")
        } else {
            row.status
        };
        let mut label = format!("{} · {hint}", row.title);
        // Truncate the folder context before the line or page number.
        let mut detail = h_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(hint.to_owned()));
        if let Some(location) = &row.location {
            label.push_str(&format!(" · {location}"));
            detail = detail.child(div().flex_none().child(format!("· {location}")));
        }
        // Keep the failure in the clicked row, even at the bottom of a long list.
        let detail = if missing {
            label.push_str(&format!(" · {}", l.text("desk-missing")));
            div()
                .id("desk-missing")
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(l.text("desk-missing"))
                .into_any_element()
        } else {
            detail.into_any_element()
        };
        let mut heading = h_flex().w_full().min_w_0().gap_2().child(
            div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(row.title.clone()),
        );
        if let Some(key) = status {
            let text = l.text(key);
            label.push_str(&format!(" · {text}"));
            heading = heading.child(div().flex_none().text_xs().text_color(accent).child(text));
        }
        let pinned = group == "pin";
        let recent = matches!(group, "writing" | "reading");
        let (action, icon) = if pinned {
            ("desk-remove", REMOVE)
        } else {
            ("desk-add", PIN)
        };
        let action_id = if recent {
            format!("{action}-{group}-{index}")
        } else {
            format!("{action}-{index}")
        };
        let dismiss = item.clone();
        let card = Card::from(item.clone());
        let line = h_flex()
            .id(format!("desk-row-{group}-{index}"))
            .on_drag(
                Drag::new(self, card.clone(), row.title.clone()),
                Drag::preview,
            )
            .w_full()
            .min_w_0()
            .px_2()
            .gap_1()
            .py_1()
            .child(
                touch_button(format!("desk-open-{group}-{index}"))
                    .ghost()
                    .h(px(58.))
                    .flex_1()
                    .min_w_0()
                    .justify_start()
                    .disabled(!self.tabs_available())
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .child(
                                Icon::default()
                                    .data(row.icon)
                                    .with_size(px(20.))
                                    .text_color(accent)
                                    .flex_none(),
                            )
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .text_left()
                                    .line_height(px(21.))
                                    .child(heading)
                                    .child(detail),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.open_resource(open.clone(), w, cx)),
                    ),
            )
            .when(pinned || !pins.layout.groups.is_empty(), |line| {
                line.child(self.move_menu(format!("desk-move-{group}-{index}"), &label, card, cx))
            })
            .child(
                touch_button(action_id)
                    .ghost()
                    .flex_none()
                    .icon(Icon::default().data(icon))
                    .tooltip(l.text(action))
                    .accessibility_label(format!("{} · {label}", l.text(action)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.set_desk_pin(item.clone(), !pinned, w, cx)
                    })),
            )
            .when(recent, |line| {
                line.child(
                    touch_button(format!("desk-dismiss-{group}-{index}"))
                        .ghost()
                        .flex_none()
                        .icon(Icon::default().data(DISMISS))
                        .tooltip(l.text("desk-dismiss"))
                        .accessibility_label(format!("{} · {label}", l.text("desk-dismiss")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.forget_recent(Some(&dismiss), cx)
                        })),
                )
            });
        v_flex()
            .w_full()
            .when(!pinned && index > 0, |r| {
                r.border_t_1().border_color(cx.theme().border)
            })
            .child(line)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_content::DocumentFile;
    use fuzukue_server_protocol::DocumentLocator;

    fn file(path: &str, context_depth: usize) -> Row {
        let mut parts = crate::files_tab::breadcrumbs(path);
        let title = parts.pop().unwrap().0;
        Row {
            item: Resource::File {
                file: DocumentFile {
                    id: "example".into(),
                    locator: DocumentLocator {
                        toryo_id: "hidden-host".into(),
                        root_id: "hidden-root".into(),
                        relative_path: path.into(),
                    },
                },
            },
            kind: file_kind(&title).unwrap(),
            title,
            parents: parts.into_iter().rev().map(|(part, _)| part).collect(),
            context_depth,
            status: None,
            location: None,
            icon: FILE,
        }
    }

    #[test]
    fn source_and_paper_labels_use_the_editor_language_and_short_context() {
        let rows = [
            file("project/src/lookup.rs", 2),
            file("project/proofs/Lookup.lean", 2),
            file("project/spec/Scope.md", 2),
            file("project/tests/Notes.md", 2),
            file("notebook/Notes.md", 1),
            file("paper/Means.tex", 1),
            file("paper/Means.PDF", 1),
        ];
        assert_eq!(
            Row::hints(&rows, false),
            [
                "Rust  ·  project / src",
                "Lean  ·  project / proofs",
                "Markdown  ·  project / spec",
                "Markdown  ·  project / tests",
                "Markdown  ·  notebook",
                "TeX  ·  paper",
                "PDF  ·  paper",
            ]
        );
    }

    #[test]
    fn narrow_rows_leave_room_for_the_folder_and_last_line() {
        let rows = [
            file("project/proofs/Example.lean", 2),
            file("project/spec/Guide.md", 2),
            file("project/tests/cases.rs", 2),
            file("reading notes/Ideas.md", 1),
        ];
        assert_eq!(
            Row::hints(&rows, true),
            [
                "Lean  ·  proofs",
                "Markdown  ·  spec",
                "Rust  ·  tests",
                "reading notes"
            ]
        );
    }

    #[test]
    fn a_long_project_name_keeps_the_distinguishing_end() {
        let rows = [
            file("example-compiler-workspace/spec/Notes.md", 2),
            file("example-compiler-workspace/tests/Notes.md", 2),
        ];
        let hints = Row::hints(&rows, false);
        assert!(hints[0].ends_with(" / spec"));
        assert!(hints[1].ends_with(" / tests"));
        assert!(hints.iter().all(|h| h.contains('…')));
    }

    #[test]
    fn narrow_rows_keep_the_distinguishing_folder_when_chapters_change_order() {
        let mut rows = [
            file("book/Part 01/Drafts/Chapter.md", 3),
            file("book/Part 02/Drafts/Chapter.md", 3),
        ];
        assert_eq!(
            Row::hints(&rows, false),
            [
                "Markdown  ·  Part 01 / Drafts",
                "Markdown  ·  Part 02 / Drafts"
            ]
        );
        assert_eq!(
            Row::hints(&rows, true),
            ["Part 01 / Drafts", "Part 02 / Drafts"]
        );
        rows.reverse();
        assert_eq!(
            Row::hints(&rows, true),
            ["Part 02 / Drafts", "Part 01 / Drafts"]
        );
    }

    #[test]
    fn nested_siblings_take_precedence_over_a_shared_project() {
        let rows = [
            file("repo/alpha/crate/src/lib.rs", 4),
            file("repo/beta/crate/src/lib.rs", 4),
        ];
        assert_eq!(
            Row::hints(&rows, false),
            ["Rust  ·  alpha / … / src", "Rust  ·  beta / … / src",]
        );
        let rows = [file("src/lib.rs", 1), file("src/lib.rs", 1)];
        for narrow in [false, true] {
            assert_eq!(
                Row::hints(&rows, narrow),
                ["Rust #1  ·  src", "Rust #2  ·  src"]
            );
        }
    }
}
